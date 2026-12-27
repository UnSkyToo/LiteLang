# UTF-8 字节访问、文本切片和 StringView

**状态**　[决策 0010](../../decisions/0010-borrowed-string-views.md) 确定 v0.2.0 的 `StringView` 使用受限的编译期只读借用，不参与引用计数。[正式版规则](language.md) 采用下列接口和限制，已在 v0.2.0 实现。保留 [v0.1.0 字符串](../v0.1.0/language.md)的合法 UTF-8、不可变值语义和显式计数单位。

## 同一个区间会读到什么

```text
文本           A     中           💡             Z
UTF-8 字节     41    E4 B8 AD     F0 9F 92 A1    5A
字节区间       [0,1) [1,4)        [4,8)          [8,9)
```

| 对照项 | C# 的 string | Rust 的 str | Go 的 string |
| --- | --- | --- | --- |
| 长度 | 5 个 UTF-16 代码单元 | 9 字节 | 9 字节 |
| 下标 1 | `s[1]` 为 `中` | `s.as_bytes()[1]` 为 `0xE4` | `s[1]` 为 `0xE4` |
| 区间 [1,2) | `s[1..2]` 为 `中` | `s.get(1..2)` 为 `None` | `s[1:2]` 只含字节 `E4` |
| 区间 [1,4) | `中💡` | `中` | `中` |

本机使用 .NET 11 和 rustc 1.100.1 验证。Go 一列依据[字符串和切片规范](https://go.dev/ref/spec#Slice_expressions)，未在本机运行 Go。LiteLang v0.1.0 的无 GC 程序实测得到 9 个字节和 4 个标量。当时 `s[1]` 报 `E0008`，尚无下列新方法。

- C# 的 [string 范围操作](https://learn.microsoft.com/en-us/dotnet/csharp/tutorials/ranges-indexes)通常创建子串，`AsSpan` 可得到原存储的只读视图。按 UTF-16 单元切片可以切开代理对，本例 `s[2..3]` 仅含 `U+D83D`。
- Rust 的 [str](https://doc.rust-lang.org/std/primitive.str.html#method.get) 切片要求两端在 UTF-8 标量边界上，原始字节可单独访问。借用期由编译器检查。
- Go 的字符串可以包含任意字节。小子串可能使大块原文保持存活，需要分离时可以用 [strings.Clone](https://pkg.go.dev/strings#Clone)。

另在 .NET 11 上用一个长度为 64 的 ASCII 字符串，分别执行 10,000 次 `AsSpan(4, 8)` 和 `Substring(4, 8)`，每次读取结果的首个单元。本次线程托管分配增量分别为 0 和 400,000 字节。这个实验只比较该写法的分配量，LiteLang 视图成本另见[本版验收](../../experiments/v0.2.0-windows-x64.md)。

## 词法器需要三种数据

当前 Rust 词法器在 `src/parser/lexer.rs` 中为普通词保存借用的原文和位置，`string_part` 还会处理转义。自举版建议把跨调用数据和临时访问分开。

| 要做的事 | 保存什么 | 代价 |
| --- | --- | --- |
| 返回词法单元、报告诊断 | `TokenKind` 和字节位置 `Span(Start, End)` | 两个偏移不持有原文。调用者负责提供对应版本的源码 |
| 比较关键字、临时读取一段原文 | 局部 `StringView` | 借用原文，无字符复制、堆分配或引用计数操作 |
| 在释放源码后保留名称，或保存解码结果 | 拥有存储的 `string` | 按需复制选中区间，或用 `StringBuilder` 构造解码后的文本 |

例如源码中的转义序列 `\n` 占两个字节，解码后只有一个换行字节。诊断始终使用原始位置。多文件和增量编辑阶段还要给位置关联文件与源码版本。

## 建议的最小接口

所有文本区间均为从零开始的 UTF-8 字节区间，包含起点，排除终点。继续禁止 `s[i]`。按[字节与字符设计](byte-char.md)，读取结果是 `byte` 或 `char`，偏移仍用 `int`。

| 写法 | 类型与含义 | 成本 |
| --- | --- | --- |
| `s.ByteAt(i)` | `byte`，范围 0 到 255，可以读多字节标量内部的任一字节 | O(1) |
| `s.CharAtByte(i)` | `char`，从有效的标量起点解码一个标量，文件末尾不能读取 | 最多读 4 字节 |
| `s.IsBoundary(i)` | `bool`，越界返回假。合法标量起点和文本末尾返回真 | O(1) |
| `s.ViewBytes(start, end)` | `StringView`，只读借用 | O(1) |
| `s.SliceBytes(start, end)` | `string`，沿用原草案的独立子串语义，等价于取视图后调用 `ToOwned()` | 通常复制选中区间 |
| `v.ByteLength`、`v.ByteAt(i)`、`v.CharAtByte(i)` | 以视图起点为零计算长度和偏移，返回类型与字符串一致 | O(1) |
| `v.Equals("let")` | 按 UTF-8 内容比较，区分大小写，无隐式字符串分配 | 长度相等时至多扫描整个视图 |
| `v.ToOwned()` | 显式取得可独立保存的 `string`，短片段不会拖住整份大源码 | 至多复制选中区间 |

建议保留边界检查。访问字节要求 `0 <= i < ByteLength`。文本切片要求 `0 <= start <= end <= ByteLength`，两端都必须是标量边界。已知输入非法时给编译诊断，运行时才发现的调用方错误报告位置并终止，禁止静默截断或补替换字符。对来自外部的偏移，可先用 `IsBoundary` 和顺序检查返回[可恢复错误](errors.md)。UTF-8 标量边界不能保证完整的用户可见字素。

## 用法和借用限制

候选代码假设 `span` 已由扫描器从同一份源码生成。解析器比较关键字时只借用文本。

```csharp
bool IsLet(StringView word) {
    return word.Equals("let");
}

bool IsLetToken(string source, Span span) {
    let word = source.ViewBytes(span.Start, span.End);
    return IsLet(word);
}

string SaveName(string source, Span span) {
    let word = source.ViewBytes(span.Start, span.End);
    return word.ToOwned();
}
```

建议首版按以下规则检查。编译器在创建视图时记录原文的绑定和作用域，转交只读参数或复制视图时沿用同一来源。编译器生成代码时，要让原文至少活到最后一次借用结束。

| 场景 | v0.2.0 建议 |
| --- | --- |
| 字符串字面量、由 `let` 绑定的局部字符串、只读 `string` 参数 | 允许直接借用 |
| 可换绑的 `var`、临时计算结果、`StringBuilder` 缓冲区 | 暂不允许直接借用。先取得一个稳定的 `let` 字符串 |
| 立即比较、局部 `let` 别名、只读 `StringView` 形参 | 允许。形参在被调用方也受同样的限制 |
| 用户函数返回值、普通字段、枚举载荷、共享对象 | 拒绝存放视图，包含通过别名间接传出的情况 |
| `yield` 或 `match` 合并多条路径 | 每一条产生视图的路径都要证明原文在使用处仍然有效 |

以下反例应在编译期拒绝。假设 `prefix` 和 `suffix` 是传入的字符串。即使把视图复制给 `alias`，内部字符串仍会在块退出时释放。

```csharp
let word = {
    let text = prefix + suffix;
    let view = text.ViewBytes(0, text.ByteLength);
    let alias = view;
    yield alias; // 拒绝，text 的有效期在块内结束
};
```

如果只需要判断关键字，可以改为 `yield IsLet(alias);`，让布尔值离开块。确实需要保留文本时，用 `yield alias.ToOwned();`。两个修复的返回类型和复制成本不同。

对可换绑的 `var`，可以先写 `let snapshot = source;` 再借用。快照可能增加一次引用计数，建立视图本身不增加计数。普通取词只需记录位置，在实际比较时再创建视图。

## AI 误用时的反馈

若 AI 将比较关键字的函数改成返回原文，直接 `return word;` 可能把视图带出函数。诊断应关联视图的创建位置和返回位置，说明两种修复的差别。调用方仍持有相同源码时可返回 `Span`，需要独立保存文本时才用 `word.ToOwned()`。不要自动插入复制。

对 `s[i]` 的诊断也应按目的给出选择。读取单个字节用 `ByteAt`，统计标量用 `RuneCount`，取一段文本必须提供两个有效边界。把所有整数下标自动替换为字节读取可能改变原意。

## 验收与反例

- 对 `A中💡Z`，合法边界为 0、1、4、8、9。枚举所有满足 `0 <= start <= end <= 9` 的 55 个区间，应接受 15 个、拒绝 40 个。`ByteAt(2)` 得到 184，`ViewBytes(1, 4)` 的内容为 `中`。`[9,9)` 是合法空视图，`[2,2)` 则从标量内部起始。另测逆序、越界与内嵌零字节。
- 让关键字比较路径反复读取同一个动态来源，准备输入后再计数。验证创建和比较视图没有新增分配或复制，另查生成的 IR 是否插入多余的保留与释放。将输出格式化和字符串解码的开销单独统计。
- 从局部字符串返回视图时，诊断同时定位逃逸点和来源，说明 `ToOwned()` 的复制成本。将等价的持有型版本移出作用域，验证原文已经释放且结果仍然可读。
- 用日志行的前缀判断作为第二个用例。筛选时借用，保留选中的短标签时复制。比较大输入下的活跃存储与文本结果，两个用例均要求支持 `--no-gc`。

[返回 v0.2.0 规划](README.md)
