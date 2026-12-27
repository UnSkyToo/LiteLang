# LiteLang v0.2.0 · 自举词法器

**已批准并实现**　基线为 `v0.1.0`（`dd3ec1d`）。本版用 LiteLang 编写了可独立运行并扫描自身源码的词法器，交付了支撑它的语言能力和标准库。详见[决策 0013](../../decisions/0013-lexer-release.md)与[实测记录](../../experiments/v0.2.0-windows-x64.md)。目标平台沿用 Windows x64。

**完成的标志**　从干净的源码目录运行 `lite build selfhost/lexer.lite --no-gc`，得到 `lexer.exe`。分别把 `lexer.lite` 和 `scanner.lite` 的原始字节送入该程序，输出的词法单元、错误区间和退出码与 Rust 参考实现及独立样例一致。下一阶段的解析器能直接导入 `scanner`。

这一版仍由 Rust 编译器生成原生程序。LiteLang 实现的扫描器是第一个迁移组件。完整编译器自举另按[长期路线](../self-hosting.md)验收。

## 交付速览

| 领域 | 本版交付 | 验收依据 |
| --- | --- | --- |
| 语言 | 带数据枚举、穷尽 `match` 语句与表达式、显式 `yield`、类型化 `throws`、字节和标量、受限 `StringView` | [语言与边界规则](language.md) |
| 模块与标准库 | 同目录模块，`import`、`pub` 和限定名。提供 `std.ascii`、`std.io`，保留 `print` | [公开签名、错误与刷新规则](io-stdlib.md) |
| 原生编译 | 复用 Rust、LLVM、C 运行库与 MSVC。检查、接口查询和构建共用同一份语义结果 | [工程改造与任务分工](implementation.md) |
| 自举实验 | 两个 `.lite` 文件、一个独立的 `lexer.exe`、Rust 对照程序和可重放的词法事件 | [扫描器契约与样例](lexer.md) |
| AI 协作 | 跨文件源码位置、权限和错误类型、漏分支列表、来源与 GC 路径。以受限上下文修改真实调用点 | [测试、盲测与发布清单](acceptance.md) |

### 已经达成的共识

- **项目方向**　[AI 优先](../../decisions/0001-ai-first.md)、[编译器驱动语言取舍](../../decisions/0003-compiler-first.md)。在 [v0.1.0 原生工具链](../../decisions/0002-native-v0.1.md) 上增量扩展。
- **控制流**　封闭枚举[禁止兜底](../../decisions/0004-explicit-enum-matches.md)。[匹配语句和表达式](../../decisions/0005-match-expressions.md)共用穷尽检查。[块表达式](../../decisions/0006-block-expressions.md)显式写 `yield`。
- **错误**　[`throws E`](../../decisions/0007-typed-throws.md) 声明[单一错误类型](../../decisions/0008-single-error-type.md)，同类型用 `?`，跨类型用[`?(错误类型.分支)`](../../decisions/0009-explicit-error-mapping.md)。
- **文本与组织**　[视图只借用](../../decisions/0010-borrowed-string-views.md)，[字节单向提升到整数，字符独立](../../decisions/0011-byte-promotion.md)。[最小模块](../../decisions/0012-minimal-modules.md)使用小写路径和 PascalCase 成员名。

### 已批准的实现边界

| 取舍 | 本版行为 | 理由与代价 |
| --- | --- | --- |
| 读入规模 | `io.ReadStdinUtf8()` 先支持管道和重定向文件，单次读至 EOF，最多 64 MiB。保留 BOM、CRLF、零字节 | 可以按原文随机访问与定位。需要保存整份输入，超限走 `TooLarge`。交互式输入暂缓 |
| 写入可靠性 | 标准输出承载协议，标准错误承载工具故障。检查最终刷新。原有 `print` 调用保持可用 | 可能在最后一次刷新才发现管道关闭，不能提前报告成功 |
| 动态字符 | `char.FromInt(value)` 验证标量，`builder.AppendChar(ch)` 负责编码。用 `byte.FromInt` 做受检缩窄 | 一个非法值只在构造边界处理一次，避免两套追加接口 |
| 视图范围 | 从稳定字符串借用，允许局部别名与只读转借。独立保存用 `ToOwned()` | 暂不开放从用户函数返回视图，减少首版生命周期推导复杂度 |
| 标准库分工 | 两个模块源码随工具链内嵌。可移植逻辑用 LiteLang 写，平台和原始内存能力通过少量私有 C 入口提供 | 检查和接口查询离线可用。标准库与编译器一起发布 |
| 兼容性 | 保留 v0.1.0 的四个程序、57 项测试、CLI 退出码与已有 JSON 字段。新增名字见[兼容性说明](language.md) | 与新保留字同名的旧标识符需要重命名，诊断指出冲突位置 |

### 标准 I/O 的五个入口

导入 `std.io` 后，`io.ReadStdinUtf8()` 返回 `string`，失败为 `io.InputError`。四个输出函数 `io.Write(text)`、`io.WriteLine(text)`、`io.FlushStdout()` 和 `io.WriteErrorLine(text)` 成功返回 `void`，失败为 `io.OutputError`。最后一个函数写标准错误并刷新。

词法器成功返回 0，stdout 以一个 `Eof` 结束。源码错误返回 1，最后一条事件为带编号和区间的 `Error`。输入过大、读写或刷新失败返回 2，故障信息走 stderr。若输出已损坏，即使此前发现源码错误也返回 2。完整签名和边界见 [std.io](io-stdlib.md)。

## 从代码看这一版

下例是一个独立的两文件验收程序，存放在测试目录，与 `selfhost/` 的真实扫描器分开。该程序位于 `tests/v02/duo/`，已通过原生验证。用 `lite build main.lite --no-gc` 构建，运行后应输出一行 `3`，即 `"123中"` 开头的数字个数。

```csharp
// scanner.lite
import std.ascii;

pub int CountLeadingDigits(string source) {
    var pos = 0;
    while (pos < source.ByteLength && ascii.IsDigit(source.ByteAt(pos))) {
        pos += 1;
    }
    return pos;
}
```

```csharp
// main.lite
import std.io;
import scanner;

void ShowCount(string source) throws io.OutputError {
    let count = scanner.CountLeadingDigits(source);
    io.WriteLine($"{count}")?;
    io.FlushStdout()?;
}

int Main() {
    return match (ShowCount("123中")) {
        Ok     => 0,
        Err(_) => 2
    };
}
```

真实入口把读取、扫描、输出三个来源映射到一个错误类型。下面是接口片段，完整的输入输出策略见[驱动设计](io-stdlib.md)。

```csharp
import std.io;
import scanner;

enum RunError {
    Input(io.InputError),
    Lexical(scanner.Diagnostic),
    Output(io.OutputError)
}

void RunLexer() throws RunError {
    let source = io.ReadStdinUtf8()?(RunError.Input);
    ScanAndEmit(source)?;
    io.FlushStdout()?(RunError.Output);
}
```

[`ScanAndEmit` 的控制流](lexer.md) 在循环中用 `scanner.Next(source, mut cursor)?(RunError.Lexical)` 取得普通词或文件结束。正常结束只发一个 `Eof`。词法错误回到入口报告一次，输出失败不能重发已写过的记录。

## 推进顺序

| 节点 | 交付物 | 通过条件 |
| --- | --- | --- |
| M0 基线与约定 | 固定原始输入、期望输出、模块标识、类型与运行库接口 | 旧版测试全绿，正反语料和接口样例可以独立核对 |
| M1 跨文件编译 | 导入、限定名、可见性、跨文件位置和依赖图 | 同名私有函数互不干扰，循环导入有完整路径，跨模块 GC 检查可复现 |
| M2 语言能力 | 两条并行工作线分别实现控制流与文本访问 | 读写权限、结果类型、视图逃逸、错误传播和资源清理均有正反原生用例 |
| M3 标准库 | 内嵌 `std.ascii` 与 `std.io`，完成 C 边界和命令行摘要 | 本页两文件程序通过。坏 UTF-8、输入超限和关闭的管道返回约定结果 |
| M4 自举组件 | LiteLang 扫描器、驱动程序、独立对照与 AI 修改实验 | 扫描自身两个模块和标准库，结果无未解释差异。只看接口也能修复真实反例 |
| M5 发布验收 | 干净构建、解压复测、无 GC 重链接、体积与运行数据 | [发布清单](acceptance.md)逐项有证据，列明仍未覆盖的环境和限制 |

## 范围与审批

本版保持单线程和现有 `Shared<T>` 边界。暂缓通用泛型与集合、跨函数返回视图、完整文件系统、异步、网络包管理、其他平台和完整解析器迁移。通用缓冲区继续保留[独立实验](../../experiments/queue-buffer.md)。

M0 到 M5 已按[工程分工](implementation.md)执行。验收记录包含测试命令、环境、差异与修复。发布验证只生成本地包。

[文档索引](../../README.md) · [上一版实测记录](../../experiments/v0.1.0-windows-x64.md)
