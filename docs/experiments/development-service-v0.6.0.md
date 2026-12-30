# 编辑会话、坐标、标准流与调试产物对照

**Windows x64，v0.6.0@5593cf4 实测。** 正式开发包 SHA-256 为 `f0fc2e008a704a830c91d7ff44cb5e1b344743d8218255e95b2f6fb86a33287c`。在独立临时目录用随包工具、LLD、本机 MSVC 14.52.37025 与 Windows SDK 10.0.26100.0 链接库测试。未修改正式包、自举源码或运行库。[统一开发服务](../design/v0.7.0/development-service.md)已选定方向，新增服务尚未实施。现有查询由 lite.exe 提供，构建对照 lite.exe 与 native.exe。

## 1. 一段代码的三种编辑器位置

[会话重放样例](development-session-v0.6.0.json)的 source.text 为精确输入。文件名 main.lite，UTF-8 无 BOM，四行都以 CRLF 结束，共 95 字节。下方围栏为方便阅读使用 LF，不能直接以围栏中的 LF 计算原始偏移。

```lite
int Bump(int x) { return x + 1; }
int Main() {
    let tag = "中🚀"; return Bump(41);
}
```

| 位置单位 | Bump 调用名 | 说明 |
| --- | --- | --- |
| 整个文件的 UTF-8 字节 | [81,85) | 声明在 [4,8)，完整调用在 [81,89) |
| 行内 UTF-8 字节 | 行 2，[32,36) | 行列从 0 起 |
| 行内 UTF-16 单元 | 行 2，[28,32) | 表情符号占两个单元 |
| 行内 Unicode 标量 | 行 2，[27,31) | 标量数量不等于显示宽度 |

以下命令为临时工程中执行的只读操作。工具名简写，实际使用完整路径。最后一条使用前一条输出的 result.changeset 单独保存为 changes.json。没有执行 apply。

```powershell
lite.exe definition main.lite --offset 81 --json --json-version 2
lite.exe references main.lite --offset 81 --json --json-version 2
lite.exe check main.lite --json --json-version 2
lite.exe symbols main.lite --json --json-version 2
lite.exe type main.lite --span 81..89 --why --json --json-version 2
lite.exe rename main.lite --offset 81 --to Next --json --json-version 2
lite.exe impact main.lite --patch changes.json --json --json-version 2
```

- definition 定位 main.Bump。references 返回一处 call，声明单独列出。type 指向同一声明并给出 int。symbols 列出 Bump、x、Main 和 tag。角色信息可以用来构造语义高亮，不能由这四个符号推断完整文件的所有 token 已经分类。
- 预览只替换 [4,8) 和 [81,85) 为 Next。impact 在候选中检查通过，behavior_verified 为 false。原文件未被修改。另在试验输入中按倒序构造候选字节，重查声明和使用均绑定到 Next。
- 在调用处把 Bump 写成 Bunp 或 Bum，检查分别在 [81,85) 和 [81,84) 报 E0103。错误调用无法定位，继续以 `--offset 25` 查询仍能找到参数 x 的声明 [13,14)。查询进程退出 1，项目覆盖不完整，但这条局部绑定已解析。没有自动执行补全。
- 仅把实现的 1 改为 2，保留长度和修改时间。旧 changes.json 的 impact 退出 2，E9001，原因为 stale_reference。新改名计划身份变化。恢复原字节时，原查询的内容快照与改名计划 ID 均再次相同。由此只能说明内容可相等，无法识别编辑会话中的第几次请求。

### 外部版本重放

用样例中版本 7 的文本作为初始状态。逐条按当前行和 UTF-16 半开区间修改，版本 8、9 得到两个错误调用，10 恢复原文，11 修改函数体。每次将完整候选写到隔离目录，重新运行现有 check 和 definition。四步都与上述独立对照一致。late_results 为外部验证的投递条件，模拟 7 和 9 的回复在版本 10 到达时作废。没有运行真实的并发编辑器或模拟网络连接，不能据此声称已实现内存覆盖、取消或延迟保证。

## 2. 用 LiteLang 检查行列换算

以下独立程序和下一节标准流程序都以 main.lite 保存，使用 UTF-8、无 BOM、LF。编译后只运行 JSON output 指定的本轮产物。程序逐个输出整文件字节、行、行内字节、UTF-16 单元和标量数。CRLF 作为单个换行处理。

```powershell
lite.exe build main.lite --no-gc --profile dev --debug none --linker lld --no-cache --reproducible --json --json-version 2
native.exe build main.lite --no-gc --profile dev --debug none --linker lld --no-cache --reproducible --json --json-version 2
```

```lite
import std.io;

int Positions(string text) {
    var i = 0;
    var row = 0;
    var start = 0;
    var utf16 = 0;
    var scalars = 0;
    while (i < text.ByteLength) {
        print($"{i} {row} {i - start} {utf16} {scalars}");
        let lead = text.ByteAt(i);
        i += 1;
        if (lead == 13 || lead == 10) {
            if (lead == 13 && i < text.ByteLength && text.ByteAt(i) == 10) {
                i += 1;
            }
            row += 1;
            start = i;
            utf16 = 0;
            scalars = 0;
        } else {
            while (i < text.ByteLength && !text.IsBoundary(i)) { i += 1; }
            if (lead >= 240) { utf16 += 2; }
            else { utf16 += 1; }
            scalars += 1;
        }
    }
    print($"{i} {row} {i - start} {utf16} {scalars}");
    return 0;
}

int Main() {
    return match (io.ReadStdinUtf8()) {
        Ok(text) => Positions(text),
        Err(_) => 2
    };
}
```

输入依次为原始程序、LF 版、CR 版、将表情替换成 U+20000 的版本，以及 JSON 字符串表示的 `""`、`"\n\r\n\n\r"`、`"中🚀e\u0301\tX\r\n好\nA"`、`"A\u0000B"`、`"x\n🚀"`、`"\ufeffa\u00e9\u200d🚀"`、`"abc"`。11 份输入共 383 个位置，每个入口各自与按前缀编码长度计算的 Python 期望逐项相同。截断输入 F0 9F 两端都退出 2，无输出。原型枚举全部边界，不是增量行索引或性能基准。编辑器若剥离 BOM 或改变换行，应以实际收到的文档另建索引。

## 3. 一次性标准输入不能直接用于持续会话

```lite
import std.io;

int Main() {
    match (io.WriteLine("ready")) { Ok => {} Err(_) => { return 2; } }
    match (io.FlushStdout()) { Ok => {} Err(_) => { return 3; } }
    return match (io.ReadStdinUtf8()) {
        Ok(text) => { print($"{text.ByteLength}"); yield 0; },
        Err(_) => 4
    };
}
```

以管道输入输出运行，先等到 ready 与 LF。使用两段 UTF-8 文本，不含末尾换行，外加 ASCII 的 `Content-Length` 头和 CRLF 空行。这里只构造类似 LSP 的消息边界，probe 不是标准方法。

```text
{"jsonrpc":"2.0","id":1,"method":"probe","params":{"name":"中🚀"}}
{"jsonrpc":"2.0","id":2,"method":"probe"}
```

| 输入 | 写入的分段字节数 | 每段后保持输入打开观察 180 毫秒 | 关闭输入后读到 |
| --- | --- | --- | --- |
| 第一段完整消息 | 91 | 未收到第二行 | 91 |
| 拆开第一段的表情，再接第二段 | 86、5、63 | 三次均未收到第二行 | 154 |

两端共四次执行，均退出 0，stderr 为空。结合[现有标准流](../../std/io.lite)与 [read_all](../../runtime/io.c) 可见，ReadStdinUtf8 等到 EOF 后才提供完整字符串。每次观察的时长不构成响应延迟基准。需要保留这个接口，并另验证有界分段读取、短读、缓冲余量和主动刷新。

## 4. 构建身份与调试符号

使用第 1 节的原文与单字节修改版。两端分别执行以下命令。

```powershell
lite.exe build main.lite --no-gc --profile dev --debug lines --linker lld --no-cache --reproducible --json --json-version 2
native.exe build main.lite --no-gc --profile dev --debug lines --linker lld --no-cache --reproducible --json --json-version 2
```

| 入口 | 源码 | 程序退出 | PDB GUID，Age 均为 1 |
| --- | --- | ---: | --- |
| lite.exe | 加一 | 42 | `95b8ea7d-2d25-ac3e-4c4c-44205044422e` |
| native.exe | 加一 | 42 | `863315ad-8482-4061-4c4c-44205044422e` |
| lite.exe | 加二 | 43 | `6b664760-6cae-f64c-4c4c-44205044422e` |
| native.exe | 加二 | 43 | `384d1961-52ea-70a5-4c4c-44205044422e` |

四个 EXE 的 CodeView 标识分别与四份 PDB 的信息流交叉比较，16 对仅各自配套的 4 对相符。全部引用同名 program.pdb。每个 LLVM 文件的 DIFile 带有本版原始输入的 SHA-256，目标文件与 PDB 字节中也能找到对应摘要。这里只对后两者做字节出现检查，未完整解码源码行表。即使同一个文件名、相同行数和调用位置，使用旧产物也可能得到错误的运行结果。

此实验没有启动 DAP 会话，未验证真实断点、单步、栈帧、变量显示、跨线程调试或调试器对 LiteLang 类型的支持。先前的[批量查询实验](query-session-v0.6.0.md)另测了重复分析成本，其时间也不等同于编辑器响应时间。

本地记录位于 `dist/planning/v0.7.0/` 中的 `development-editor.json`、`development-positions.json`、`development-stream.json`、`development-symbols.json` 与 `development-replay.json`，未改动发布物。

[开发服务设计](../design/v0.7.0/development-service.md) · [文档索引](../README.md)
