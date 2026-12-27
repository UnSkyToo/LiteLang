# byte、char 与单引号字面量

**状态**　[决策 0011](../../decisions/0011-byte-promotion.md) 确定 `byte` 可无损提升到 `int`，`char` 保持独立。[正式版规则](language.md)采用以下字面量和接口，已在 v0.2.0 实现。 `ByteAt` 返回 `byte`，源码偏移保留 `int` 类型。沿用[受限字符串视图](../../decisions/0010-borrowed-string-views.md)和[显式错误处理](errors.md)。

## 词法器有两种读取需求

`src/parser/lexer.rs` 先用字节识别 ASCII 数字、运算符和注释。在报告无法识别的字符时，它按一个完整的 Unicode 标量确定错误范围。两种操作可以从同一个字节偏移开始，推进的距离却可能不同。

| 概念 | 建议表示 | 例子 |
| --- | --- | --- |
| 原始字节 | `byte`，无符号 8 位，范围 0 到 255 | `b'A'`、`b'\n'`、`b'\xFF'` |
| 单个 Unicode 标量 | `char`，独立值用 32 位表示，有效范围为 U+0000 到 U+D7FF 和 U+E000 到 U+10FFFF | `'A'`、`'中'`、`'💡'` |
| 文本 | `string` 与 `StringView` 继续使用合法 UTF-8 | `"中"`、`"👩‍💻"` |
| 字节位置 | `int`，从零开始的原始字节偏移 | `Span(1, 4)` |

两个新类型都是不可变、可复制的值。单独保存一个 `char` 用 4 字节，写进字符串时按 UTF-8 编码成 1 到 4 字节。读取和比较无需堆分配或 GC。追加到构建器可能触发扩容。

## 从写法直接判断类型

- `b'…'` 中直接书写的内容限一个可打印 ASCII 字符，单引号和反斜线需转义。允许 `\0`、`\n`、`\r`、`\t`、`\\`、`\'` 和恰好两位十六进制的 `\xHH`。后者允许全部 256 个值。拒绝 Unicode 转义。
- `'…'` 解码后必须恰好是一个 Unicode 标量。允许单个标量、上述简单转义、已有的 `\uXXXX` 与 `\u{H…}`（1 至 6 位十六进制）。拒绝原始换行、空内容、多个标量、代理码点与 `\xHH`。`'\u{1F4A1}'` 与 `'💡'` 相等。
- `b` 必须处于词法单元起点并紧挨单引号。扫描 `b'A'` 时先识别字节前缀。`b 'A'` 和 `ab'A'` 各自先读到一个标识符。双引号字符串与注释中的单引号保持原义。
- 保留十进制整数字面量的 `int` 推导。暂缓通用进制前缀、数值后缀和字节串语法。原有 `string` 继续拒绝任意原始字节转义。

## 调用点和转换

```csharp
bool IsDecimalDigit(byte b) {
    return b >= b'0' && b <= b'9';
}

int SkipDigits(StringView text, int start) {
    var pos = start;
    while (pos < text.ByteLength && IsDecimalDigit(text.ByteAt(pos))) {
        pos += 1;
    }
    return pos;
}
```

调用者传入视图内的有效起始位置，示例假设 `0 <= start <= text.ByteLength`。`ByteAt(i)` 可读取任意范围内字节。`CharAtByte(i)` 解码从该偏移开始的一个标量，要求偏移在标量起点且小于字节长度。两者均适用于 `string` 和 `StringView`。视图内的位置相对视图起点，转换为源码位置时要加回起始偏移。

```csharp
Span ScalarSpan(string source, int pos) {
    let ch = source.CharAtByte(pos);
    return Span(pos, pos + ch.Utf8Length);
}
```

`ch.Utf8Length` 返回该标量在 UTF-8 中占用的字节数，类型为 `int`。对 `"A中💡Z"`，`ScalarSpan(source, 1)` 是 `[1,4)`，`ScalarSpan(source, 4)` 是 `[4,8)`。处理未知标量时诊断覆盖整个区间。`ByteAt(2)` 合法，`CharAtByte(2)` 从 UTF-8 续字节开始，应拒绝。文件结束由游标和长度判断，零字节仍是数据。边界检查沿用[文本访问提案](string-views.md)。

## 数值提升与类型推导

词法器读到一个十六进制数字时，先判断字节范围，再直接计算对应的整数。以下函数只演示对其中一个数字的解码。

```csharp
int HexDigit(byte b, Span at) throws Diagnostic {
    if (b >= b'0' && b <= b'9') { return b - b'0'; }
    if (b >= b'A' && b <= b'F') { return b - b'A' + 10; }
    if (b >= b'a' && b <= b'f') { return b - b'a' + 10; }
    throw InvalidEscape(at);
}
```

提升应保留原字节的无符号数值。原生后端把 8 位值零扩展为 32 位，运算沿用现有的 `int` 溢出与除零检查。局部绑定不会因为后续运算而改变自身类型。

| 场景 | 建议规则 |
| --- | --- |
| `let b = b'9';` | 推导为 `byte`。只读取字节时保留原类型 |
| `b - b'0'`、`b + 1`、`1 + b` | 先在 `int` 中运算，结果也为 `int` |
| `b == 57`、`b < -1` | 以 `int` 比较，结果为 `bool`，不会截断右侧整数 |
| 对已有的 `int` 变量赋值、传给只读 `int` 参数、从 `int` 函数返回 | 允许按值提升 |
| `var b = b'9'; b += 1;` | 拒绝。算术结果为 `int`，写回需要缩窄，即使某次计算的结果在范围内 |
| 将 `byte` 变量传给 `mut int` 参数 | 拒绝。可写借用要求类型一致，避免把超过 255 的值写回原变量 |
| `match` 或 `yield` 合并结果 | 全部为 `byte` 时保留 `byte`。仅混合 `byte` 与 `int` 时推导为 `int`，与分支顺序无关 |
| `'A' == b'A'`、`'A' == 65`、`'A' + 1` | 拒绝。两个 `char` 可按标量值比较，需要数值时显式写 `ch.ToInt()` |

整数转回字节或标量需要显式检查范围，禁止截断。字节提升只用于普通值，不改变[错误映射](errors.md)要求载荷类型匹配的规则。

动态 Unicode 转义先用 `char.FromInt(value) throws ScalarError` 校验，再用 `StringBuilder.AppendChar(char)` 编码。这样可以在转换处保留源码区间。早期草案的 `AppendScalar(int)` 不再纳入本版。

```csharp
void AppendEscape(mut StringBuilder builder, int value, Span at) throws Diagnostic {
    match (char.FromInt(value)) {
        Ok(ch) => { builder.AppendChar(ch); }
        Err(_) => { throw InvalidEscape(at); }
    }
}
```

## AI 诊断与自举验收

| 输入或改动 | 应观察到的行为 |
| --- | --- |
| `b'A'`、`'A'`、`"A"` | 接口和诊断区分三种类型。把字节与 `'A'` 比较时提示 ASCII 字节写法或显式解码 |
| `b'ÿ'` 和 `b'中'` | 标出非 ASCII 内容。提示字符字面量及其 UTF-8 序列，禁止自动取首字节或截断码点 |
| `b'\xFF'` 和 `'ÿ'` | 前者提升为整数 255，后者要显式取标量值才得到 255。字符编码为 `C3 BF`，禁止将孤立的 `FF` 写进字符串 |
| 字节边界运算 | `b'\xFF' + 1` 为 256，`b'\x00' - b'\xFF'` 为 -255。用动态输入重复测试，捕获错误的符号扩展和 8 位回绕 |
| `''`、`'ab'`、`'👩‍💻'` | 拒绝。最后一个例子含三个标量，需要字符串 |
| `'\uD800'`、`'\u{110000}'`、`b'\xF'` | 拒绝无效标量或不完整转义，定位到原始转义区间 |
| `'💡'` 和 `'\u{1F4A1}'` | 词法输出类别均为 `CharLiteral`，值均为 128161。源码区间分别占 6 和 11 字节 |
| 输入文件只有 `💡`，无引号 | 保留已有非法源码诊断 `E0001` 和原始字节区间 `[0,4)` |

[词法对照协议](lexer.md) 采用 `ByteLiteral` 和 `CharLiteral`，以整数记录解码值并保留原始字节范围。将这些用例同时交给 Rust 种子和 LiteLang 词法器。另用日志中的 ASCII 分隔符与非 ASCII 正文验证接口，检查两种读取都能通过 `--no-gc` 构建。

## 对照依据

- C# 的 [byte](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/builtin-types/integral-numeric-types) 是 8 位无符号整数，[char](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/builtin-types/char) 表示一个 UTF-16 代码单元，[Rune](https://learn.microsoft.com/en-us/dotnet/api/system.text.rune) 表示一个 Unicode 标量。本机 .NET 11 验证 `'💡'` 作为 `char` 字面量报 CS1012。
- Rust 的 [byte literal](https://doc.rust-lang.org/reference/tokens.html#byte-literals) 对应 `u8`，[char](https://doc.rust-lang.org/std/primitive.char.html) 保证标量合法。本机 rustc 1.100.1 验证 `'💡'` 合法，`b'ÿ'` 和 `b'中'` 被拒绝。
- Go 的 [byte 与 rune](https://go.dev/ref/spec#Numeric_types) 分别是 `uint8` 与 `int32` 的别名。[单引号常量](https://go.dev/ref/spec#Rune_literals) 遵循可表示性规则。此处依照官方规范，未在本机执行 Go。

[返回 v0.2.0 规划](README.md)
