# 构建驱动前置实验 · 二进制、子进程与发布失败

**Windows x64，v0.5.0@2bbf492，已复测。** 所有输入和构建产物放在独立临时目录中。未改编译器、标准库和正式发布包。[驱动标准库](../design/v0.6.0/driver-library.md)中的写入、临时目录和进程接口尚未实现。

## 一、读取真实目标文件

用种子 `lite build main.lite --no-gc --test-runtime --json` 构建以下程序。两端检查器以 `main.lite --no-gc` 读取相同文件。逐行比较除汇总以外的全部事件字段及重复次数，保留记录中的序号。原版、整份 Slice 版和上限为 1 的版本分别为 364、377、364 条一致明细。运行时只为探针子进程设置 `LITE_TEST_LIST=1` 和 `LITE_TEST_COPIES=1`。

```csharp
import std.fs;
import std.path;

int Machine(ListView<byte> data) {
    if (data.Count < 2) { return -1; }
    return data[0] + 256 * data[1];
}

int Inspect(path.Path file) {
    match (fs.ReadBytes(file, 2097152)) {
        Ok(data) => {
            let machine = Machine(data[..]);
            print($"{data.Count} {machine}");
        }
        Err(_) => { return 2; }
    }
    return match (fs.ReadUtf8(file, 2097152)) {
        Ok(text) => text.ByteLength,
        Err(_) => 1
    };
}

int Main(List<string> args) {
    return match (path.Parse(args[0])) {
        Ok(file) => Inspect(file),
        Err(_) => 3
    };
}
```

该程序先读字节，再独立尝试文本读取。退出码 1 是本例对第二步失败的自定义结果。`Machine` 只解释起始两个字节，不执行完整的目标文件验证。

| 输入 | 标准输出 | 退出码 | 列表复制元素数 |
| --- | --- | ---: | ---: |
| `selfhost/.lite/checker/program.obj` | `1208574 34404` | 1 | 1,208,574 |
| `00 FF 80 41 00` | `5 65280` | 1 | 5 |
| 空文件 | `0 -1` | 0 | 0 |
| `EF BB BF 41 00 0D 0A 1A` | `8 48111` | 8 | 8 |

该目标文件开头为 `64 86`，按小端得到 `0x8664`，对应 [AMD64 COFF](https://learn.microsoft.com/en-us/windows/win32/debug/pe-format)。将 `let machine = Machine(data[..]);` 换为先 `let copied = data.Slice(0, data.Count);` 再 `let machine = Machine(copied[..]);`。目标文件仍打印同样结果，列表元素复制计数变为 2,417,148。将原版的两个读取上限改为 1 后，程序在读取目标文件的第一步返回 2，没有交付一个字节的前缀。所有运行的退出存活块均为 0。

当前 `runtime/fs.c` 的 `lite_fs_read_bytes` 先把整份文件读入临时缓冲，再调用 `lite_list_copy`。只读视图避免第二次复制，无法消除现有读取内部的第一次复制。元素复制计数不包含全部系统调用、分配器或文本复制开销。`ReadPrefix` 的代价仍待实测。

## 二、参数和双流输出

将以下程序保存为 `worker.lite`。两端检查器对照得到 126 条一致明细。用 `lite build worker.lite --no-gc --json` 构建运行版，避免测试探针向 stderr 追加统计。

```csharp
import std.io;

void Emit() throws io.OutputError {
    var i = 0;
    while (i < 4096) {
        io.WriteLine("0123456789abcdef")?;
        io.WriteErrorLine("fedcba9876543210")?;
        i += 1;
    }
}

int Main(List<string> args) {
    foreach (let arg in args) {
        print($"{arg.ByteLength} {arg}");
    }
    return match (Emit()) {
        Ok => 7,
        Err(_) => 9
    };
}
```

在含中文和空格的工作目录中，使用 .NET 11.0.1 的 C# `ProcessStartInfo.ArgumentList` 配合 `UseShellExecute=false` 和 Rust 1.100.1 的 `Command::args`，分别以绝对路径启动同一程序。两者关闭输入，分别取得 stdout 和 stderr 的原始字节。传入的八个独立字符串用 JSON 数组表示如下。

```json
["", "A B", "x\"y", "C:\\A B\\", "Q&R", "%TEMP%", "中😀", "--flag"]
```

| 驱动 | 子程序退出码 | stdout 读取 / 保留字节 | stderr 读取 / 保留字节 |
| --- | ---: | ---: | ---: |
| C#，并行读取两个 BaseStream | 7 | 69,691 / 69,691 | 69,632 / 69,632 |
| Rust，`Command::output` | 7 | 69,691 / 69,691 | 69,632 / 69,632 |
| C#，并行排空且限制每路保留量 | 7 | 69,691 / 4,096 | 69,632 / 4,096 |

全量结果逐字节相同。stdout 前 59 字节包含八行参数回显，空串、空格、引号、尾反斜杠、特殊字符、非 BMP 字符和开头的短横线全部保留。`%TEMP%` 是原样字符串。限量版每路在保留满 4 KiB 后继续读取到 EOF，两个前缀与全量输出相同。这里只验证每路内部的次序，不声称能还原两条管道的全局顺序。

另给两个驱动分别注入专用测试变量，C# `Environment.GetEnvironmentVariable` 和 Rust `env::var_os` 均区分缺失、空字符串和 `工具 A`。未读取或展示真实配置值。没有在本机运行 Go 版本，未测试进程树超时、无限输出、特定工具的自定义命令行解析或实际的新标准库 API。

## 三、构建失败之后，旧程序还在吗

用 `lite build main.lite --no-gc --json` 生成仅返回 41 的程序。每次复制该旧 exe 到新的临时案例目录，将源码改为仅返回 42。对照进程状态、磁盘文件、哈希与重新启动该受控样例的返回码。真实构建驱动不应自动执行失败构建留下的文件。

| 条件 | 构建退出码 | 目标程序返回值 | 观察 |
| --- | ---: | ---: | --- |
| 成功 | 0 | 42 | 新 exe、实例清单都存在 |
| 仅对该子进程指定不存在的 `LITE_LLC` | 2 | 41 | 未得到新目标文件，旧 exe 摘要不变 |
| 预先创建同名目录 `.lite/main/instances.json` | 2 | 42 | 实例清单写入报 E9001，目标 exe 已被替换 |
| 在独立暂存目录重复清单故障，失败后不发布 | 2 | 41 | 暂存 exe 返回 42，外部旧程序保持原样 |

`src/native.rs` 在成功链接后改名发布程序，`src/cli.rs` 的 `build` 随后写实例清单。这里复现的是单文件构建中的确定性故障，最后一行由实验驱动隔离，并非现行 CLI 已实现整组提交。未测断电、并发写入或跨卷移动。此发现不改变 v0.5.0 的历史报告。

[构建驱动需要的标准库](../design/v0.6.0/driver-library.md) · [后端与自举](../design/v0.6.0/backend.md) · [文档索引](../README.md)
