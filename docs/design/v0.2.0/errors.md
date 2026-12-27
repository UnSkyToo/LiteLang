# 错误处理 · 显式声明与检查失败路径

**状态**　[决策 0007](../../decisions/0007-typed-throws.md) 将 `throws E` 纳入 v0.2.0。[决策 0008](../../decisions/0008-single-error-type.md) 确定每个可失败函数只声明一种错误类型，多个来源用封闭枚举组合。[决策 0009](../../decisions/0009-explicit-error-mapping.md) 确定跨类型传播使用 `?(错误类型.分支)`。以下为[正式版规则](README.md)采用的规则，已在 v0.2.0 实现。

## 一次调用有两条出口

`T F(...) throws E` 成功时返回 `T`，失败时返回 `E`。调用者必须就地处理或显式传播失败。`return` 和 `throw` 分别选择成功与失败出口。若成功类型为 `void`，用 `return;` 正常结束。

以下例子在构造 `char` 时校验 Unicode 标量。`InvalidEscape(at)` 构造含 `E0004` 和原始转义区间的不可变 `Diagnostic`。[字符设计](byte-char.md)统一使用 `AppendChar` 写入已验证的值。

```csharp
void AppendEscape(mut StringBuilder builder, int value, Span at) throws Diagnostic {
    match (char.FromInt(value)) {
        Ok(ch) => { builder.AppendChar(ch); }
        Err(_) => { throw InvalidEscape(at); }
    }
}

string DecodeScalar(int value, Span at) throws Diagnostic {
    var builder = StringBuilder();
    AppendEscape(mut builder, value, at)?;
    return string.From(move builder);
}
```

`AppendEscape` 只借用构建器。成功时 `DecodeScalar` 把构建器移交给字符串。失败时 `DecodeScalar` 清理自己拥有的构建器并返回同一个诊断。两个函数的成功类型分别是 `void` 和 `string`，只有错误类型必须一致。

## 调用方的选择

| 写法 | 含义 |
| --- | --- |
| `let x = F()?;` | 成功取得 `T`，失败退出当前函数。当前函数也须声明 `throws E` |
| `let x = F()?(OuterError.Input);` | 成功仍取得 `T`，失败时以 `OuterError.Input(e)` 退出当前函数。该分支必须接收 `E` |
| `Save()?;` | `Save` 的成功类型为 `void` 时继续执行，失败时按相同规则传播 |
| `return F()?;` | 两种出口分别返回给调用者，成功类型也要与函数返回类型相符 |
| `match (F()) { Ok(x) => ..., Err(e) => ... }` | 就地处理成功与失败，两个分支都必须写。成功类型是 `void` 时写 `Ok` |
| `match (Next(source, mut cursor)?) { ... }` | 先传播失败，再对成功得到的 `LexStep` 做普通枚举匹配 |

`Ok` 和 `Err` 仅在直接匹配可失败调用时作为结果模式使用，没有可供用户声明的隐式泛型变量。对普通枚举匹配仍按声明中的名称解构。两种匹配都遵守[禁止兜底](../../decisions/0004-explicit-enum-matches.md)的规则。

## 组合多个来源的错误

[词法器驱动](io-stdlib.md) 需要组合输入、扫描和输出三类错误。以下简化示例只讨论前两类，假设当前文件提供不做 I/O 的 `Scan(source) throws Diagnostic`，输入来自 `std.io`。

```csharp
import std.io;

enum CompileError {
    Input(io.InputError),
    Lexical(Diagnostic)
}

void ScanInput() throws CompileError {
    let source = io.ReadStdinUtf8()?(CompileError.Input);
    Scan(source)?(CompileError.Lexical);
}
```

读取失败时保留原始 `io.InputError`，跳过扫描。读取成功而扫描失败时保留 `Diagnostic` 中的编号和源码区间。两步都成功时不构造错误值。

映射目标必须用括号括起。v0.2.0 支持当前函数错误枚举的一个具名分支，载荷类型须与被调用函数的错误类型一致。以 `?(CompileError.Input)` 为例，失败时才构造 `CompileError.Input(error)`。自定义转换函数留待后续评估。

### 与手写匹配对照

把读取步骤抽成 `ReadSource`，展开两处映射，可得到等价的控制流。此处沿用上面的导入和 `CompileError` 声明，两版 `ScanInput` 分别编译。

```csharp
string ReadSource() throws CompileError {
    match (io.ReadStdinUtf8()) {
        Ok(source) => { return source; }
        Err(error) => { throw CompileError.Input(error); }
    }
}

void ScanInput() throws CompileError {
    let source = ReadSource()?;
    match (Scan(source)) {
        Ok        => { return; }
        Err(diag) => { throw CompileError.Lexical(diag); }
    }
}
```

两个函数都声明 `throws CompileError`，所以 `ReadSource()?` 可以直接传播。只有最终决定如何报告错误的地方需要拆开载荷。下面的入口假设报告通道正常，完整的输出故障处理见[驱动方案](README.md)。

```csharp
int ReportFailure(CompileError error) {
    return match (error) {
        CompileError.Input(reason) => match (reason) {
            io.InputError.InvalidUtf8(span) => ReportEncodingError(span),
            io.InputError.IoError(code)     => ReportIoError(code),
            io.InputError.TooLarge(limit)   => ReportTooLarge(limit)
        },
        CompileError.Lexical(diag) => ReportDiagnostic(diag)
    };
}

int Main() {
    return match (ScanInput()) {
        Ok         => 0,
        Err(error) => ReportFailure(error)
    };
}
```

如果 `io.InputError` 新增分支，上例中需要更新的是 `ReportFailure` 对 `reason` 的匹配。`ReadSource` 仍能完整包装原值，`ScanInput` 也能继续传播。若 `CompileError` 增加一个来源，则需要更新外层匹配。两处都禁止兜底。

### 两个来源共用一种底层错误

以下为接口设计用例。假设 `ReadFile` 返回 `string` 并声明 `throws FileError`，不要求 v0.2.0 新增文件系统 API。

```csharp
enum LoadError {
    Config(FileError),
    Source(FileError)
}

type Inputs {
    string Config;
    string Source;
}

Inputs Load(string configPath, string sourcePath) throws LoadError {
    let config = ReadFile(configPath)?(LoadError.Config);
    let source = ReadFile(sourcePath)?(LoadError.Source);
    return Inputs(config, source);
}
```

测试时用可控的读取函数让第一次或第二次调用分别返回相同的错误。配置失败时只调用一次，结果是 `LoadError.Config`。源码失败时调用两次，结果是 `LoadError.Source`。若两个分支名写反，类型仍然匹配，测试必须能发现来源颠倒。

## 与其他机制的关系

- **类型**　函数和方法至多声明一种错误类型。建议首版允许不可变的具名值或封闭枚举，跨类型时显式选择转换方式。保留 `int Main()` 作为最终处理边界。`Shared<T>?` 的问号出现在类型位置，传播符出现在可失败调用之后。
- **控制流**　`yield` 结束最近的[块表达式](blocks.md)。`throw` 和 `?` 失败时直接退出当前函数，跳过后续语句。调用产生的副作用不会回滚，已经移交的值也不会自动归还。
- **资源**　成功与失败都先保存结果，再清理沿途作用域，检查每条路径的移动状态。只有实际执行的分支产生副作用。运行时故障仍单独处理，`throws` 不捕获越界或溢出导致的终止。
- **原生实现**　Rust 种子为每个具体签名生成成功或失败的标记及对应数据，调用后按标记分支，复用现有返回与清理逻辑。只读取、复制或释放有效分支。错误机制本身无需追踪式 GC，构造动态消息仍可能分配。
- **范围**　不要求 `try/catch`、隐式栈展开、泛型 `Result<T, E>` 或 `Option<T>`。是否要求成功值也必须使用，留给一般性的 `@mustuse` 讨论。

## AI 工具和反例

`api --json` 建议为函数和方法提供 `throws` 字段，值为错误类型名，无声明时为 `null`。`check --json` 应保留出错位置、相关声明、实际和预期错误类型。遗漏映射时可以列出载荷匹配的分支及其声明位置，即使只有一个候选也不自动选择。

| 反例 | 预期诊断 |
| --- | --- |
| `throws io.InputError, Diagnostic` 或 `throws io.InputError throws Diagnostic` | 定位第二项并关联第一项，建议把需公开的失败组合成具名枚举 |
| `Next(source, mut cursor);` 或 `let _ = Next(source, mut cursor);` | 错误出口未处理，关联 `Next` 的声明。赋给普通变量同样不能绕过检查 |
| 在 `int Main()` 中写 `io.ReadStdinUtf8()?` | 当前函数没有错误出口，建议就地匹配 |
| 在 `throws CompileError` 中直接写 `io.ReadStdinUtf8()?` | 实际错误类型是 `io.InputError`，即使只有 `CompileError.Input` 匹配也须明确指定 |
| 映射目标缺少括号，或写成 `io.ReadStdinUtf8()?()` | 指出映射目标的位置，提示使用 `?(错误类型.分支)` |
| `io.ReadStdinUtf8()?(CompileError.Lexical)` | 分支需要 `Diagnostic`，实际得到 `io.InputError`，关联分支声明 |
| 在 `throws CompileError` 中写 `ReadFile(path)?(LoadError.Source)` | 载荷匹配，但目标枚举与当前函数声明不符 |
| 对不声明失败的普通调用使用 `?`，或在普通函数中写 `throw` | 指出操作与签名不符 |
| 匹配可失败调用时漏掉 `Err`，或在成功后漏掉 `LexStep.End` | 分别指出调用结果或成功枚举缺失的分支 |

## 命令行验收

下表假设报告通道可以正常写入。[标准库接口](io-stdlib.md) 规定超出输入上限、标准输出写入或刷新失败时的处理，以及如何在保持 `Next` 独立于 I/O 的前提下组合三类错误。

| 场景 | 结果与退出码 |
| --- | --- |
| 空输入或最后一个词已读完 | `LexStep.End(span)`，输出一次 `Eof`，退出 0 |
| 源码含非法 UTF-8 | `io.InputError.InvalidUtf8(span)`，扫描前报告 `E0000`，退出 1 |
| 扫描时遇到非法转义 | `throws Diagnostic` 传播 `E0004` 和原始字节区间。保留已输出的完整事件，不再输出 `Eof`，退出 1 |
| 输入超限 | `io.InputError.TooLarge(67108864)`，保留字节上限，按工具故障退出 2 |
| 无法读取 | `io.InputError.IoError(code)`，保留系统原因，按工具故障退出 2，不虚构源码区间 |

沿用[现有 CLI 约定](../v0.1.0/compiler.md)。空输入可正常结束词法扫描，完整编译器仍会检查入口。另用 `--no-gc` 和测试探针验证失败路径的清理、动态字符串跨函数返回和无 GC 链接。

## 用同一份输入检验取舍

本机将[词法基线中的非法 UTF-8 样例](lexer.md)分别交给 .NET 11、Rust 1.100.1 和 LiteLang v0.1.0。坏字节 `FF` 位于注释内。以下行为只针对这些接口和当前版本。

| 接口 | 观察结果 |
| --- | --- |
| .NET [默认 UTF-8 解码与严格模式](https://learn.microsoft.com/en-us/dotnet/api/system.text.utf8encoding.-ctor) | `Encoding.UTF8.GetString` 生成替换字符 U+FFFD。启用严格模式后抛出 `DecoderFallbackException`，位置为 `[16,17)` |
| Rust [UTF-8 校验](https://doc.rust-lang.org/std/str/struct.Utf8Error.html) | 返回错误，区间为 `[16,17)`。直接丢弃另一次调用的 [Result](https://doc.rust-lang.org/std/result/) 默认产生警告，编译成功 |
| LiteLang v0.1.0 的 `check --no-gc --json` | 同一输入返回 `E0000`、`[16,17)`、退出码 1。读取不存在的文件返回 `E9001`、空位置、退出码 2 |

**AI 维护实验**　在入口模块中把 `scanner.Next(source, mut cursor)?(RunError.Lexical)` 改为 `scanner.Next(source, mut cursor)`，保留成功路径的两个匹配分支。只提供 `scanner` 接口摘要、调用点和诊断。检查器应指出错误出口未处理，并关联 `scanner.lite` 中的 `Next` 声明。修复后用正常输入、空输入、非法转义、损坏的 UTF-8 和模拟 I/O 失败分别验收。比较事件顺序、诊断、退出码及资源释放。特别检查没有重复取词、没有把失败改成 `Eof`，同一错误只报告一次。

[返回 v0.2.0 规划](README.md)
