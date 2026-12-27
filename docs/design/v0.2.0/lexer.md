# 自举词法器与事件协议

**已实现**　两套实现分别为测试程序 `src/bin/lexer-reference.rs` 和原生词法器 `selfhost/lexer.lite`。见[逐项验收](../../experiments/v0.2.0-windows-x64.md)。

## 两个模块与一个对照程序

| 组件 | 输入与出口 | 约束 |
| --- | --- | --- |
| `selfhost/scanner.lite` | 导入 `std.ascii`，接收一份合法 UTF-8 原文和显式游标，返回词、结束或诊断 | 不读写标准流，不启动别的程序，不依赖 Rust 或追踪式 GC |
| `selfhost/lexer.lite` | 导入 `scanner` 和 `std.io`，读一份源码，驱动模式切换，编码并写出事件 | 仅驱动持有整份输入。普通词只保留位置，逐条输出，无需通用列表 |
| Rust 参考程序 | 复用 `src/parser/lexer.rs` 的扫描和字符串解码，直接调用词法接口 | 测试专用，独立决定模式切换。不能要求源码先通过语法分析。两条路径不得互相转发结果 |

构建命令为 `lite build selfhost/lexer.lite --no-gc`，生成 `selfhost/lexer.exe`。测试驱动以二进制管道写入原始字节并关闭 stdin，同时排空 stdout 与 stderr。分别送入入口、扫描器、两个标准库模块、四个已发布示例和独立反例。每次输入一个文件，不展开其中的导入。

## scanner 的公开契约

以下省略实现体。`Span` 为本次输入内的原始 UTF-8 字节范围，左闭右开。编译器处理多文件时还需要文件标识，事件流一次只对应一份文件。

```csharp
import std.ascii;

pub type Span { int Start; int End; }
pub mutable type Cursor { mut int Position; }
pub type Diagnostic { string Code; Span Location; string Message; }

pub enum TokenKind {
    Word, Digits, Symbol, ByteLiteral(byte), CharLiteral(char),
    StringStart, InterpolatedStart
}

pub type Token { TokenKind Kind; Span Location; }
pub enum LexStep { Found(Token), End(Span) }
pub enum PartEnd { Quote, Hole }
pub type StringPart {
    Span Location;
    string Value;
    Span Delimiter;
    PartEnd End;
}

pub LexStep Next(string source, mut Cursor cursor) throws Diagnostic
pub StringPart NextStringPart(string source, mut Cursor cursor, Token opening) throws Diagnostic
```

`Cursor(0)` 从头开始。普通词由 `Next` 返回，遇到引号后驱动改调 `NextStringPart`，传入对应的起始词。返回正文区间、解码文本、终止符区间和终止原因。光标停在终止符之后。所有成功且未结束的步骤必须前进，失败即停止本轮，禁止重试同一位置。

### 入口如何调用扫描器

下例接在[入口片段](README.md)之后，沿用其中的导入和 `RunError`。辅助函数 `EmitTokenAndParts` 同样声明 `throws RunError`，先输出当前词，只有字符串起始词才继续读正文与插值。它将 `NextStringPart` 的错误映射为 `RunError.Lexical`，把写入错误映射为 `RunError.Output`。

```csharp
void ScanAndEmit(string source) throws RunError {
    var cursor = scanner.Cursor(0);
    while (true) {
        match (scanner.Next(source, mut cursor)?(RunError.Lexical)) {
            scanner.LexStep.Found(token) => {
                EmitTokenAndParts(source, mut cursor, token)?;
            }
            scanner.LexStep.End(span) => {
                io.WriteLine(EncodeEof(span))?(RunError.Output);
                return;
            }
        }
    }
}
```

正常退出后由 `RunLexer` 统一刷新。编码与词法错误的末条记录由 [Main](io-stdlib.md) 负责写入和刷新。测试驱动独立检查事件内容和退出状态。

## 事件协议 v1

stdout 每行一个 JSON 对象，UTF-8 编码，行尾 LF。所有记录都有 `kind`、`start`、`end`。下面列出唯一的附加字段。比较解析后的字段及事件顺序，不依赖字段排列和等价的 JSON 转义拼写。控制字符按 JSON 转义，包含零字节和换行的正文也只占一行。

| 事件 | 产生条件 | 附加字段 |
| --- | --- | --- |
| `Word`、`Digits`、`Symbol` | ASCII 标识符或关键字、连续十进制数字、标点或运算符 | 无，按原始区间取词 |
| `ByteLiteral`、`CharLiteral` | 整个字面量，含前缀及引号 | `value` 为解码后的无符号字节或标量整数 |
| `StringStart`、`InterpolatedStart` | 普通双引号或 `$"`，跨度分别为 1 或 2 | 无 |
| `Text` | 两个分隔符间非空的原始正文，一段一个事件 | `value` 为完成转义和花括号还原的字符串 |
| `HoleStart`、`HoleEnd`、`StringEnd` | 插值洞的单个左右花括号或字符串结束引号 | 无 |
| `Eof` | 仅当回到最外层且输入正常结束，区间为 `[N,N)` | 无 |
| `Error` | 首个源码错误，指向原始错误区间 | `code` 为稳定编号，随后结束，不发 `Eof` |

普通模式跳过位置 0 的 UTF-8 BOM、ASCII 空白和 `//` 到行末的注释。标识符沿用 v0.1.0。双字符符号按最长匹配处理，保留 `== != <= >= += -= && ||`，新增 `=>`。`?` 与随后的 `(` 分开。`b'` 优先于单词扫描。关键字分类、数值越界、表达式是否合法由后续阶段负责。

普通字符串中的花括号是文本。插值字符串中 `{{`、`}}` 解成正文，单个 `{` 开启插值洞。在洞中统计代码花括号深度，仅深度为零时的右花括号结束插值洞。注释、单引号字面量及嵌套字符串内的括号不参与计数。结束后立即恢复正文模式，保留空白。最多 64 层字符串嵌套，进入第 65 层时报告 `E0006`。用有界递归实现，最大深度也须通过原生栈测试。

## 三个独立的期望输出

输入 `x=42` 共 4 字节，无换行。这是合法的词法输入，完整编译器可以在后续阶段拒绝它。

```jsonl
{"kind":"Word","start":0,"end":1}
{"kind":"Symbol","start":1,"end":2}
{"kind":"Digits","start":2,"end":4}
{"kind":"Eof","start":4,"end":4}
```

输入 `$"中{x}!"` 共 10 字节，无换行。正文和分隔符的区间不能重叠。

```jsonl
{"kind":"InterpolatedStart","start":0,"end":2}
{"kind":"Text","start":2,"end":5,"value":"中"}
{"kind":"HoleStart","start":5,"end":6}
{"kind":"Word","start":6,"end":7}
{"kind":"HoleEnd","start":7,"end":8}
{"kind":"Text","start":8,"end":9,"value":"!"}
{"kind":"StringEnd","start":9,"end":10}
{"kind":"Eof","start":10,"end":10}
```

输入 `x "a\q"` 共 7 字节，无换行。无效转义发生在尚未完成的正文内，因此不提交这段正文。

```jsonl
{"kind":"Word","start":0,"end":1}
{"kind":"StringStart","start":2,"end":3}
{"kind":"Error","code":"E0004","start":4,"end":6}
```

**错误优先级**　整份读取时先处理 I/O 或容量故障，再做 UTF-8 校验。非法编码只输出一条 `E0000`。合法输入扫描到第一个错误即停止。未知标量用 `E0001` 覆盖完整标量，字符串未闭合用 `E0002` 指向起始符，未配对的插值括号用 `E0003` 指向相关括号，非法转义用 `E0004` 指向原始转义。单引号内逐个检查单位，非法转义或不可直接书写的字节优先定位到该单位。到闭引号、换行前或 EOF 才判定空、多标量或未闭合，见[诊断表](implementation.md)。最终的输出失败优先按工具故障返回 2，遵守[I/O 约定](io-stdlib.md)。

## v0.1.0 实测基线

下面是用 v0.1.0 执行 `lite check sample.lite --no-gc --json` 实测的输入。`source` 是 JSON 转义后的源码，`hex` 用于非法字节。`error` 为错误编号及起止字节。这组历史结果只说明旧编译器的行为，新版双词法器对照另有记录。

```json
[
  {"source":"\uFEFF// 中\r\nint Main() { return 42; }","exit":0},
  {"source":"int Main() { print($\"{{{$\"值{3}\"}}}\"); return 0; }","exit":0},
  {"source":"int Main() { let 💡 = 1; return 0; }","exit":1,"error":["E0001",17,21]},
  {"source":"int Main() { print(\"中","exit":1,"error":["E0002",19,20]},
  {"source":"int Main() { print($\"x}\"); return 0; }","exit":1,"error":["E0003",22,23]},
  {"source":"int Main() { print(\"中\\q\"); return 0; }","exit":1,"error":["E0004",23,25]},
  {"hex":"696e74204d61696e2829207b202f2f20ff0a2072657475726e20303b207d","exit":1,"error":["E0000",16,17]}
]
```

第一条输入长 36 字节，`int` 的区间应为 `[11,14)`，`42` 为 `[31,33)`。第二条包含嵌套插值和转义花括号。另加空文件、尾部注释、空字符串、转义标量、过深嵌套与大输入，不允许卡在同一偏移或生成越界区间。

## 双实现对照

先固定人工样例，再比较两套实现。生成输入还应覆盖空文件、注释末尾、连续操作符、转义引号、字符串内的 `//`、嵌套插值、空片段、合法区间边界与字面量。故意加入非法但可分词的语法，避免误把解析错误混入事件。

对每个输入记录原始字节、命令、退出码、两条事件流和首次不同的位置。分歧先用独立期望值判定，保留最小复现。修复规则时同步写明原因。禁止由同一个待测实现批量重写期望值。

[回到版本首页](README.md) · [验收矩阵](acceptance.md)
