# v0.2.0 语言规则

[首版自举组件](README.md)采用以下一套写法。已确认的设计方向见[决策索引](../../README.md)。本版已批准并实现。专题页保留对照实验与推导过程。未列出的行为沿用 [v0.1.0](../v0.1.0/language.md)。

## 一段覆盖多项规则的程序

```csharp
enum DigitError { Empty, Invalid(byte) }

int FirstDigit(string text) throws DigitError {
    if (text.ByteLength == 0) { throw DigitError.Empty; }
    let b = text.ByteAt(0);
    if (b < b'0' || b > b'9') { throw DigitError.Invalid(b); }
    return b - b'0';
}

int Twice(string text) throws DigitError {
    let number = { yield FirstDigit(text)?; };
    return number * 2;
}

int Main() {
    return match (Twice("7")) {
        Ok(n) => n,
        Err(err) => match (err) {
            DigitError.Empty      => 1,
            DigitError.Invalid(_) => 2
        }
    };
}
```

按本方案，`"7"`、空串、`"A"` 的退出码依次为 14、1、2。删去 `Invalid(_)` 会遗漏分支。删去 `?` 则是未处理错误。用例要求两种诊断可区分。这里的数字是示例程序自行选择的返回值。

## 语法轮廓

以下片段只描述新增部分。`Expr`、`Stmt`、`Block`、`Type` 复用现有语法。`Path` 是点分名称，`Call` 包括普通函数与方法调用。`import` 规则、名称解析和导出限制详见[模块和 I/O](io-stdlib.md)。

```text
Import      = "import" Path ";" ;
Enum        = [ "pub" ] "enum" Name "{" Variant { "," Variant } [ "," ] "}" ;
Variant     = Name [ "(" Type ")" ] ;
Signature   = Type Name "(" [ Params ] ")" [ "throws" Path ] ;
Pattern     = Path [ "(" ( Name | "_" ) ")" ] ;
MatchStmt   = "match" "(" Expr ")" "{" Pattern "=>" Block { Pattern "=>" Block } "}" ;
Arm         = Pattern "=>" Expr ;
MatchExpr   = "match" "(" Expr ")" "{" Arm { "," Arm } [ "," ] "}" ;
BlockExpr   = "{" { Stmt } "}" ;
YieldStmt   = "yield" Expr ";" ;
ThrowStmt   = "throw" Expr ";" ;
Propagate   = Call "?" [ "(" Path ")" ] ;
```

文件先导入再声明。顶层函数、`type`、`mutable type` 和 `enum` 可加 `pub`。`throws` 在参数表后、函数体前。传播属于调用的后缀操作，先于二元运算。`?` 在类型位置继续表示可空共享句柄。`=>` 是一个词法单元。表达式位置的 `{` 开启块表达式，语句位置维持原有块作用域。嵌套表达式沿用 64 层保护。

## 匹配、结果与控制流

- **枚举**　至少一个分支。用 `Kind.Word` 或 `Step.Found(token)` 构造。载荷为零个或一个不可变值，可嵌套其他符合要求的具名类型和枚举。拒绝递归值布局、可变对象、构建器、视图和共享句柄。仅无载荷枚举支持同类型相等比较，不从整数隐式构造。
- **模式**　以限定名显式覆盖全部分支，分支恰好出现一次。支持 `End(_)` 忽略已点名的数据，拒绝裸 `_`、`default` 和捕获剩余分支的变量。解构产生只读局部值。允许分支内再写一次 `match`，暂不支持嵌套解构、守卫、范围和并列模式。
- **求值**　匹配对象只执行一次，只有选中的分支运行。语句分支用大括号，无穿透。表达式分支用逗号分隔，可以直接写值或用 `yield` 块。只合并正常产生结果的路径，结果非 `void` 且同型，唯一的提升为 `byte` 与 `int` 合并到 `int`。
- **块**　`yield value;` 退出同一函数内最近的块表达式。普通控制流块不截获它。每个正常离开的路径都要给出值。v0.2.0 要求每个块表达式至少有一个可达的 `yield`。若整个分支都要退出函数，用匹配语句。拒绝隐式尾表达式。
- **失败**　每个函数或方法至多声明一个不可变的具名类型或封闭枚举作为错误类型。`return` 走成功路径，`throw e;` 走失败路径。`F()?` 原样传播相同错误，`F()?(Outer.Case)` 仅失败时包装一次，载荷类型精确匹配。两种写法成功时都继续执行，失败时从当前函数返回错误。禁止隐式选择枚举分支。
- **就地处理**　直接匹配可失败调用时只允许 `Ok(value)` 和 `Err(error)`，成功类型为 `void` 时用 `Ok`。二者都必填。`match (F()?)` 则匹配成功值。禁止直接丢弃未处理的调用或用赋值绕过检查。入口 `int Main()` 不能声明 `throws`。
- **资源**　所有正常和错误出口先保存结果，再按逆序清理已退出作用域。合并时，仍能到达后续代码的任一路径已移交资源，就不能继续使用，除非已重新初始化。运行时故障仍终止程序，不能用 `throws` 捕获。

详见[枚举与匹配](enums.md)、[块表达式](blocks.md)和[错误传播](errors.md)。本版暂缓 `Result<T,E>`、`Option<T>`、通用属性系统、函数式错误映射及异常展开。

## 字节、标量与只读视图

| 类别 | 本版接口与规则 |
| --- | --- |
| `byte` | 无符号 8 位。`b'A'`、`b'\xFF'`、`b'\n'`。直接字符限 ASCII。算术先零扩展到 `int`，禁止隐式缩窄，`mut` 参数要求原类型 |
| `char` | 32 位合法 Unicode 标量。`'中'`、`'💡'`、`'\u4E2D'`、`'\u{1F4A1}'`。拒绝空字面量、多标量、代理值、越界码点和 `\xHH`。不参与隐式转换 |
| 显式转换 | `byte.FromInt(int) throws ByteError` 与 `char.FromInt(int) throws ScalarError`。错误均为内置不可变值，带原始 `int Value`。`ToInt()` 取数值。`char.Utf8Length` 给出编码长度。`StringBuilder.AppendChar(char)` 追加已验证的标量 |
| `string` 和 `StringView` | `ByteLength`、`ByteAt(i)`、`CharAtByte(i)` 分别返回 `int`、`byte`、`char`。按字节偏移读取。保留 `string.RuneCount()`。`s[i]` 继续拒绝 |
| 仅 `string` | `IsBoundary(i)` 越界返回假。`ViewBytes(start,end)` 借用文本。`SliceBytes(start,end)` 取得独立字符串。两个端点都必须在 UTF-8 标量边界，区间左闭右开 |
| 仅 `StringView` | `Equals(string)` 比较内容，`ToOwned()` 取独立文本。视图内下标相对视图起点。创建、复制、传递和结束视图均无额外堆分配和引用计数操作 |

首版视图只从字符串字面量、`let` 字符串与只读字符串形参取得，允许立即使用、局部 `let` 别名与只读转借。来源必须覆盖所有使用点。禁止从临时表达式、可换绑的 `var`、构建器借用，禁止存入字段、枚举、共享对象，禁止用户函数返回视图。检查所有 `yield` 和分支合流的来源，不能通过别名延长借用。需要保存时显式复制。

无效的字节下标或标量边界是调用方契约错误。常量可判定时编译报错，动态触发时报告位置并终止。扫描用户输入时先判断位置，非法源码走结构化错误。字符串插值沿用 `int`、`bool` 和 `string`，新增 `byte` 按十进制、`char` 按 UTF-8 文本输出。视图不隐式转成字符串。字面量细节及数据对照见[字节和字符](byte-char.md)与[视图](string-views.md)。

## 兼容性与非目标

- 目标是保留首版示例、`print` 调用、原有权限和 GC 规则。新增保留字为 `import`、`pub`、`enum`、`match`、`yield`、`throws`、`throw`。新增内置类型名 `byte`、`char`、`StringView`、`ByteError`、`ScalarError` 不可重定义。`Ok`、`Err` 仅在匹配可失败调用时特殊。旧代码若占用新名字，在声明处提示重命名。
- 新的 `=>` 必须先于 `=` 识别，`b'` 前缀只在词法单元开头生效。`Shared<T>?` 与 `?(Error.Case)` 有不同语法位置。保留原有 UTF-8 坐标和受检整数运算。
- 无通用整数类型族、字节串、浮点、字符范围模式、命名生命周期或跨函数可写共享句柄。函数与类型按 PascalCase 编写，命名风格不决定可见性。

[回到版本首页](README.md) · [工程改造](implementation.md)
