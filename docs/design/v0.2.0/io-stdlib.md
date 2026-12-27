# v0.2.0 标准库、模块和基础 I/O

**已批准并实现**　[最小模块与命名](../../decisions/0012-minimal-modules.md) 已确定。本页规定接口、上限、平台行为和验收口径。末尾保留前版的实验依据。

## 模块解析与可见性

- 一份 `.lite` 文件对应一个模块。文件开头写导入，无需另外声明模块名。`import std.io;` 只在当前文件引入 `io`，`import scanner;` 解析入口文件同目录的 `scanner.lite`。被导入的用户模块也只能引用该目录中的同级文件和随附标准库。
- 导入路径的每一段匹配 `[a-z][a-z0-9_]*`，即使在 Windows 也核对实际文件名大小写。`std` 保留给内嵌标准库，不搜索当前工作目录、环境变量或网络。不接受绝对路径、目录跳转、通配符、别名与重导出。
- 导入不向其他文件传递名称。按规范路径只加载一次。重复导入、同名限定符、限定符被同一文件内声明遮蔽和循环导入均报错。循环诊断列出路径及每次导入的位置。
- 顶层声明默认私有，用 `pub` 公开函数、类型与枚举。公开类型的构造、字段、成员方法及枚举分支按所声明的权限可见，不单独加入成员级访问修饰符。公开签名含参数、返回、字段、载荷和 `throws` 类型，递归检查其可见性。
- 函数、方法、具名类型及分支按 PascalCase 书写。命名风格不决定可见性。保留内置 `print` 和基础类型拼写。只有根程序定义 `int Main()`。导入没有运行时初始化行为。

[完整双文件程序](README.md)的入口导入 `std.io` 和 `scanner`，扫描器导入 `std.ascii`。移除 `CountLeadingDigits` 的 `pub` 应在入口报私有访问并指向声明。在入口直接调用 `ascii.IsDigit` 应提示缺少导入。两个文件使用相同的私有函数名应各自解析。

## 标准库清单

### std.ascii

纯 LiteLang 实现。四个公开函数统一为 `pub bool F(byte b)`，无 I/O、无堆分配、无 GC。比较使用单字节字面量。

| 函数 | 返回真的字节 |
| --- | --- |
| `IsDigit` | `0` 到 `9` |
| `IsHexDigit` | 十进制数字、`A` 到 `F`、`a` 到 `f` |
| `IsLetter` | `A` 到 `Z`、`a` 到 `z` |
| `IsWhitespace` | 空格、水平制表、LF、换页和 CR，按现有 Rust 词法器排除垂直制表 |

下划线能否开始标识符、哪些单词是关键字，均由语言前端决定。测试覆盖全部 256 个字节。

### std.io

以下为公开声明摘要，省略函数体。类型位于 `std.io` 中。调用方使用 `io.InputError`、`io.ByteRange` 等限定名。所有函数同步执行，`string` 入参只读借用，函数返回后不保留文本。

```csharp
pub type ByteRange {
    int Start;
    int End;
}

pub enum InputError {
    InvalidUtf8(ByteRange),
    IoError(int),
    TooLarge(int)
}

pub enum OutputError {
    Stdout(int),
    Stderr(int)
}

pub string ReadStdinUtf8() throws InputError
pub void Write(string text) throws OutputError
pub void WriteLine(string text) throws OutputError
pub void FlushStdout() throws OutputError
pub void WriteErrorLine(string text) throws OutputError
```

| 调用 | 成功保证 | 失败约定 |
| --- | --- | --- |
| `io.ReadStdinUtf8()` | 从当前位置读取重定向文件或管道到 EOF，返回拥有存储的 UTF-8 字符串。空输入返回空串 | 读取失败、超限或编码错误均不交付部分字符串 |
| `io.Write(text)` | 将文本全部写入 stdout 或其缓冲区，不加换行 | `OutputError.Stdout(code)`，可能已写出前缀 |
| `io.WriteLine(text)` | 等价于先写文本再写一个 LF，不承诺原子性 | 任一写入失败即返回同一输出错误 |
| `io.FlushStdout()` | 检查所有先前缓冲输出的刷新结果 | `OutputError.Stdout(code)`，不保证下游业务已经消费数据 |
| `io.WriteErrorLine(text)` | 向 stderr 加一行并刷新 | `OutputError.Stderr(code)`，不通过同一接口再次报告失败 |

**输入边界**　执行一次全量读取时，最多接收 64 MiB（67,108,864 个原始字节，含 BOM）。恰好达到上限需确认下一次读取为 EOF，多一个字节即停止并返回 `TooLarge(67108864)`。检查顺序为读取期间的 I/O 故障或超限，完整读取后再校验 UTF-8。此上限只针对该函数。重定向输入走二进制路径，保留 BOM、CRLF、内嵌零字节和 `0x1A`。首版不提供交互式行编辑，连接真实控制台时返回 `IoError(-1)` 并提示重定向输入。

**编码和故障**　`ByteRange` 从零开始、左闭右开。非法序列沿用 v0.1.0 的首个非法 UTF-8 区间，末尾截断从不完整序列起点覆盖到 EOF。I/O 的 `code` 保留平台可表示的正错误号，无可用错误号时用 0。稳定分类取决于分支名。字节范围与操作系统错误分开表示。

**输出与刷新**　重定向时逐字节写 UTF-8，无额外 BOM，LF 不翻译为 CRLF。控制台沿用 Windows 宽字符路径，不改全局代码页。短写只补写尚未提交的后缀，零进展或写错立即返回。驱动成功返回前必须检查刷新。失败后不重发整个事件。原有 `print(string)` 保持无需 `import` 和 `?` 的调用形式，仍输出一行。在正常退出前补查延迟写入错误，失败时不能报告成功。词法协议统一用显式 IO 接口。

### 谁负责实现

`std/io.lite` 中的 `WriteLine` 可以直接复用低层写入，避免拼接临时字符串。

```csharp
pub void WriteLine(string text) throws OutputError {
    Write(text)?;
    Write("\n")?;
}
```

C 运行库负责标准句柄、二进制读取、输入上限、UTF-8 校验、短写及刷新，向受信任的标准库返回状态和数据。标准库定义公开类型、翻译失败、组合操作。Rust 种子通过私有绑定表连接二者。普通模块不能声明、导入或替换私有入口。入口不依赖编译器的 `Diagnostic` 类型。词法事件的 JSON 转义与错误编号完全留在 `selfhost/`。

## 自举驱动如何处理失败

`RunLexer`、`ScanAndEmit`、`EmitSourceError` 都在 `selfhost/lexer.lite` 中。完整扫描接口与事件由[词法协议](lexer.md)定义。下面的片段和[版本首页](README.md)共用 `RunError`，省略编解码函数体。

```csharp
int Main() {
    return match (RunLexer()) {
        Ok => 0,
        Err(error) => match (error) {
            RunError.Input(reason) => match (reason) {
                io.InputError.InvalidUtf8(at) => EmitSourceError("E0000", at.Start, at.End),
                io.InputError.IoError(code)   => ToolFailure($"stdin {code}"),
                io.InputError.TooLarge(limit) => ToolFailure($"input limit {limit}")
            },
            RunError.Lexical(diag) => EmitSourceError(
                diag.Code, diag.Location.Start, diag.Location.End),
            RunError.Output(err) => OutputFailure(err)
        }
    };
}
```

- `RunLexer` 正常完成，stdout 已有唯一 `Eof` 且刷新成功，返回 0。
- `EmitSourceError` 输出一条错误事件，再刷新 stdout。成功后返回 1。任一步失败均转到 `OutputFailure`，退出码 2 优先。词法错误保留此前完成的事件，编码错误发生在扫描开始前。
- `OutputFailure` 显式匹配 `io.OutputError.Stdout` 和 `io.OutputError.Stderr`。stdout 失败时 `ToolFailure` 尝试一次 `io.WriteErrorLine`，显式处理 `Ok`、`Err(_)`，都返回 2。stderr 已失败时直接返回 2。工具故障不向失效的 stdout 写诊断。

## 为什么选这些边界

例子使用带 UTF-8 BOM 的 `// 中\r\nx=42`。本机用 .NET 11 读取原始流、Rust 1.100.1 读取 UTF-8 文本，两边输入都是 15 字节。`x` 的原始字节偏移是 11，.NET UTF-16 下标是 7，Rust 逐行拆开再用 LF 拼接后字节偏移变为 10。词法器的期望区间是 `[11,12)`。这些结果来自实现前的约定验证。新版读取接口的实测见[验收记录](../../experiments/v0.2.0-windows-x64.md)。

### 为什么要检查刷新

本机用 v0.1.0 和 `--no-gc` 编译只调用一次 `print` 然后返回 0 的程序。向正常管道重定向时，两种长度均按预期到达。预先关闭管道读端后，每种长度各测三次。

| 输出长度（含 LF） | 三次结果 |
| --- | --- |
| 2 字节 | 进程均返回 0，stderr 为空 |
| 16,385 字节 | 进程均返回 1，stderr 报告 `stdout write failed` |

另用临时 C 程序链接现有 `runtime/core.c`，在 `lite_print` 后显式检查 `fflush(stdout)`。同样的 2 字节写入在关闭读端后，三次都在刷新时发现失败。退出码 2 由这个实验程序设置。建议把短写、刷新失败和数据已被下游消费区分开，刷新成功也不保证下游业务已处理完数据。

[回到版本首页](README.md) · [错误传播](errors.md) · [验收矩阵](acceptance.md)
