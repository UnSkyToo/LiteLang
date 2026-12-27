# 枚举与模式匹配

**状态**　v0.2.0 规划同时支持 [`match` 语句和表达式](../../decisions/0005-match-expressions.md)，两者都[禁止封闭枚举兜底匹配](../../decisions/0004-explicit-enum-matches.md)。以下为[正式版规则](language.md)的设计用例，已在 v0.2.0 实现。第一批用例是[取词](lexer.md)与[输入读取](io-stdlib.md)。

## 一个值恰好属于一个分支

```csharp
enum Category { Word, Digits, Symbol }

enum LexStep {
    Found(Token),
    End(Span)
}
```

`Category` 是用来演示比较和分支的独立无载荷枚举。[正式扫描器的 `TokenKind`](lexer.md) 还携带字节和字符值，使用穷尽匹配。`LexStep` 描述取词成功后的两种结果，失败由 [`throws Diagnostic`](errors.md) 表达。构造时写 `LexStep.Found(token)`，取出数据时用相同的名字。分支名决定含义，所以 `Open(Span)` 与 `Close(Span)` 即使携带相同类型也能区分。

以下是用来检查语义的简化取词循环，假定输出函数是不会失败的测试替身。为突出控制流，省略了字符串模式切换与输出失败处理。自举版本的跨模块调用见[词法器驱动](io-stdlib.md)。

```csharp
void Scan(string source) throws Diagnostic {
    var cursor = Cursor(0);
    while (true) {
        match (Next(source, mut cursor)?) {
            LexStep.Found(token) => { Emit(token); }
            LexStep.End(span)    => { EmitEof(span); return; }
        }
    }
}
```

`?` 先传播失败。成功时，`match` 仍须列出 `Found` 和 `End`。如果以后支持分块输入并增加 `NeedMore`，这里会报告缺失分支。`?` 不会替调用方选择如何处理新结果。

## 用表达式计算一个值

词法器需要把类别映射为输出名称。用表达式可以在一次初始化中取得名称，再把它交给公共的输出逻辑。

```csharp
let name = match (kind) {
    Category.Word   => "Word",
    Category.Digits => "Digits",
    Category.Symbol => "Symbol"
};
EmitName(name);
```

建议按上下文区分两种形式。独立的 `match` 语句用 `模式 => { 语句 }` 执行操作。初始化、赋值、`return` 和实参等需要值的位置使用 `match` 表达式，分支之间用逗号分隔。一个分支可以直接给值，也可以用[块表达式](blocks.md)执行多步计算后显式 `yield`。这两种产生值的写法可以并列。

建议各分支产生相同的非 `void` 类型，唯一的提升是[字节与整数](byte-char.md)混合时统一为 `int`。上例推导出 `name` 为 `string`。若把 `"Digits"` 换成 `42`，检查器应指出错误分支、实际类型 `int` 和预期类型 `string`，并关联提供类型依据的位置。所有分支都接受静态检查，运行时只执行选中的分支。

## 建议的共用规则

1. **封闭的值类型**。只有枚举声明中列出的分支可以构造。禁止整数强转、隐式选取分支和未初始化的默认值。无数据分支写作 `Category.Word`，可按分支比较相等。
2. **每个分支最多带一个不可变值**。多个字段组合成具名 `type`。先允许整数、布尔、字符串和满足深度不可变规则的非递归值。暂缓直接递归、`Shared<T>`、构建器、可变借用和移动匹配。
3. **一次求值，执行一个分支**。匹配对象只求值一次，分支之间无穿透。分支中的变量按 `let` 只读绑定，作用域限于本分支。原枚举值仍可使用。若语句的所有分支都返回，检查器应认定此处无正常后继。若任一继续执行的路径移交了外层资源，后续访问仍须检查。
4. **每个分支恰好覆盖一次**。遗漏、重复、分支属于另一种枚举、数据绑定数量不符均为编译错误。允许 `LexStep.End(_)` 明确忽略位置。按[决策 0004](../../decisions/0004-explicit-enum-matches.md)，禁止 `_ => ...` 和 `default` 等兜底模式。
5. **只处理当前分支的数据**。候选布局为标签和按最大分支对齐的存储区。枚举本身无需追踪式 GC。复制、覆盖和退出时只对当前分支持有的字符串等资源执行相应操作。大分支会增加每个值的大小，后续 AST 可用具名节点 ID 控制复制成本。

嵌套解构、条件守卫和范围模式留给后续用例。

## 只关心一个分支时

例如只想统计单词数量，使用普通条件就能表达意图。

```csharp
if (kind == Category.Word) {
    wordCount += 1;
}
```

把 `=>` 单独归类为 `Category.Arrow` 后，单词计数无需改变。负责把每种词法单元转换为输出名称的 `match` 则必须补上 `Arrow`。这两处可以放在同一份回归用例中，验证诊断只指向需要重新处理的地方。

## 设计依据与验证

早期实验基于包含 `Found`、`End` 和 `Error` 的旧模型，新增第四种结果 `NeedMore(int)` 模拟分块输入。给 C# 的实现单独定义 `NeedMore` 数据类型，Rust 的实现直接增加同名枚举分支。保留旧匹配，再加入兜底分支，对比两次编译。当前 LiteLang 草案已把失败移到函数签名。

| 方案 | 显式处理旧分支，遗漏新增分支 | 加入兜底后 |
| --- | --- | --- |
| [C# 15 的 union 和 switch 表达式](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/operators/switch-expression) | 本机 .NET SDK 11.0.101 默认发出 CS8509，编译成功 | 编译成功，无遗漏提示 |
| [Rust 的 enum 和 match](https://doc.rust-lang.org/book/ch06-02-match.html) | 本机 rustc 1.100.1 报 E0004，编译失败 | 编译成功，无遗漏提示 |
| [Go 的 switch 和类型选择](https://go.dev/ref/spec#Switch_statements) | 按语言规范，无穷尽检查要求 | 可使用 default。未在本机运行 Go |
| LiteLang 候选规则 | 报错，给出所有不完整的匹配位置 | 拒绝枚举兜底分支 |

**AI 维护实验**　沿用规划中的 `TokenKind.Arrow` 任务。在一个函数的匹配语句和另一个函数的名称映射表达式中分别遗漏新分支，要求一次 `check --json` 同时给出两个位置。每条诊断包含 `primary`、`missing_variants` 和指向新增声明的 `related`。不自动补空分支。修复后用独立输入验证 `=>` 映射到 `"Arrow"`，字符串中的 `=>` 仍作为正文输出。

**运行时反例**　用会推进游标的 `Next` 验证只求值一次。让未选中的表达式分支调用带输出的函数，断言没有额外输出。复制含动态字符串的枚举，再用匹配表达式取出字符串。把原枚举覆盖为无数据分支，确认副本仍可读取。副本离开作用域后，确认字符串结果仍有效。验证退出时未释放块数为零，并检查 `--no-gc` 构建不链接回收器。

[返回词法器规划](README.md) · [特性取舍原则](../../decisions/0003-compiler-first.md)
