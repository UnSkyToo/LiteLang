# v0.3.0 语言规则 · 泛型与可选值

**状态**　已采纳并在 v0.3.0 实现。 未覆盖的行为沿用 [v0.2.0](../v0.2.0/language.md) 和 [v0.1.0](../v0.1.0/language.md)。本页补齐[值泛型](../../decisions/0014-value-generics.md)与[可选值](../../decisions/0017-option-and-propagation.md)的检查规则。`unique`、使用权限和解构见[所有权](ownership.md)。集合见[列表与视图](collections.md)。

## 先用匹配分支检验泛型

语句形式的 `match` 持有块，表达式形式持有表达式。共用如下候选结构，省略位置字段。`Name`、`ExprId` 和 `BlockId` 都是不同的不可变具名值类型。

```csharp
type Arm<T> {
    Name Pattern;
    Name? Binding;
    T Body;
}

Arm<T> MakeArm<T>(Name pattern, Name? binding, T body) {
    return Arm<T>(pattern, binding, body);
}

type Pair<T, U> {
    T First;
    U Second;

    Pair<U, T> Swap() {
        return Pair<U, T>(this.Second, this.First);
    }
}
```

`MakeArm(pattern, None, exprId)` 推导为 `Arm<ExprId>`。传给 `ListBuilder<Arm<BlockId>>.Add` 应定位到实参，指出替换后的预期类型和实际类型。不能按内存布局把两种 ID 或两种列表视为相同。

### 定义与实例

- 用户可声明一个或多个类型参数的 `type`、`mutable type`、`unique type`、`enum` 和顶层函数。修饰符改变外层类型的能力。方法可以使用所属类型的参数，本版暂缓方法额外引入自己的类型参数。类型参数同一声明内唯一，不能遮蔽内置类型、模块限定名或其他可见类型参数。无默认参数、变型、重载、特化和用户约束。
- 普通 `T` 表示可独立存储、按值复制、深度不可变的非 `void` 类型。含 `byte`、`char`、`int`、`bool`、`string`、符合规则的具名类型和枚举、递归满足规则的 `List<T>` 与 `Option<T>`。字符串或列表的值复制可以增加引用计数。`let` 不会把 `mutable type` 变成合法实参。
- 拒绝视图、独占类型、构建器、共享句柄及包含它们的类型作为普通实参。`ListBuilder<T>` 和 `ListView<T>` 约束的是元素，构建器和视图自身仍受独占或借用限制。因此 `First<T>(ListView<T> values)` 可以推导元素类型，`Option<ListView<int>>` 不合法。公开 API 摘要显式描述这种能力边界。
- **定义处检查。** 无论是否调用，泛型体都要独立通过检查。可以存储、复制、传递和返回 `T`。不能假定 `T` 可相加、比较、哈希、插值、默认构造或具有 `ByteLength`。允许读到 `Arm<T>.Body`，因为字段由 `Arm` 声明。声明 `int Size<T>(T x) { return x.ByteLength; }` 即报错。
- **调用处推导。** 构造具名泛型类型和限定枚举分支时显式写类型实参。泛型函数允许全部指定或全部从实参推导。按实参和形参结构递归匹配，重复出现的 `T` 需要一致。先从有类型的实参确定替换，再检查需要上下文的 `None`、`[]`。不依赖返回目标、之后的赋值或调用顺序倒推类型。无法唯一确定时给出需要补写的类型参数位置。
- **提升。** 普通算术和结果合并保留 `byte → int`。泛型推导本身不猜共同超类型。`Pick<T>(T a, T b)` 的 `Pick(b'A', 66)` 要求明确意图，`Pick<int>(b'A', 66)` 则按普通只读参数规则提升。禁止通过 `mut`、`move` 或容器协变转换。`List<byte>` 不能当作 `List<int>`。
- **布局与终止。** 拒绝直接或间接的无限按值布局。AST 递归通过具名 ID 截断。本版沿用保守规则，暂不开放用户类型经集合指回自身的递归定义。普通同实例递归可以生成一次。对 `Grow<T> → Grow<List<T>>` 及跨函数的无界扩张报告实例链，限制嵌套并有确定的资源上限，不能挂起或溢栈。后端只生成可达的具体函数、方法和清理函数。详见[实现](implementation.md)。

## 缺失、失败、损坏分别表示

以下为解析 `return` 之后、消费分号之前的候选片段，`AtSemicolon` 不推进游标。

```csharp
ExprId? ParseReturnValue(mut Parser p) throws Diagnostic {
    if (p.AtSemicolon()) {
        return None;
    }
    let value = ParseExpression(mut p)?;
    return Some(value);
}
```

| 输入 | 处理结果 |
| --- | --- |
| `return;` | 成功，返回 `None`，语义阶段再判断返回类型 |
| `return 0;` | 成功，保存表达式 ID。`Some(ExprId(0))` 完全有效 |
| `return 1 + ;` | 实际语法错误。产生诊断，交由最近的恢复点保留错误节点，不能改写成 `None` |

### 构造和读取

`T?` 对普通合法实参是 `Option<T>` 的语法糖。`Option` 由随附标准库提供，作为隐式可见的预定义泛型枚举，固定身份，不能由同名用户声明冒充。普通 `T` 默认不可空。

```csharp
pub enum Option<T> {
    Some(T),
    None
}
```

- 显式 `Some(x)` 与 `None`。`let v = Some(42);` 推导为 `Option<int>`。独立 `let v = None;` 缺少类型，需写 `Option<int>.None`。返回值、字段、参数等已知目标可为 `None` 提供上下文。禁止把裸 `42` 或 `null` 直接赋给 `int?`。
- `Some` 和 `None` 用作短写时由标准库身份或预期类型解析。保留 `TokenKind.None` 等完整路径。将裸 `Some`、`None` 限定为可选构造的上下文名字，对冲突声明明确提示限定或改名。匹配沿用 `Option<int>.Some(n)`、`Option<int>.None`，无兜底。
- `if (let x = value)` 只在存在时建立只读非可选绑定，接收者求值一次。普通可选值可以用 `match` 处理两种状态。拒绝直接访问未解包载荷的成员，不提供后缀 `!`、`Unwrap`、隐式默认值或隐式解包。逻辑非 `!flag` 保留。
- `Option<int?>` 可区分 `None`、`Some(None)`、`Some(Some(0))`。嵌套用完整写法，不写 `int??`。泛型替换、赋值、返回和普通构造不折叠层级。
- 旧版 `Shared<Node>?` 仍为可空共享句柄，允许 `null` 和 `if let`，保留字段、GC、写权限和跨函数限制。暂不允许 `Option<Shared<Node>>` 或把句柄隐式转入普通可选类型。本版新的可选操作先覆盖普通 `Option`。

### 运算符与短路

| 调用 | 本版规则 |
| --- | --- |
| `x ?? fallback` | 左侧 `T?` 只求值一次，存在时取 `T`，缺失时才求值右侧 `T`。右结合。保留原有只读、移交和错误传播规则 |
| `x?.Field` | 接收者必须可选。成员为 `U` 时返回 `U?`，已经是 `U?` 时仍返回 `U?`。只合并该步引入的一层缺失，不递归压平 |
| `x?.Method(args)` | 本版先支持只读、非 `void`、不声明 `throws` 且结果可存入普通可选值的方法。缺失时跳过实参和整个调用。需要显式处理失败时用 `if let` |
| `F()?`、`F()?(Outer.Case)` | 只传播或映射 `throws`。若成功类型为 `T?`，结果仍可能缺失。不能把 `None` 当成错误自动上抛 |
| `(LoadUser(id)?)?.Profile?.Name ?? "Anonymous"` | 先传播读取失败，再依次短路可选访问，最后才提供回退值。调用者可拆成多条语句 |

若接收者缺失和成员缺失需要区分，用显式匹配构造嵌套结果。`?.` 不能把数据库错误转换成缺失。`??=`、`?[]` 及用 `?` 传播缺失暂缓。详见[旧代码迁移](migration.md)。

## 语法增量

以下 EBNF 与[旧语法](../v0.2.0/language.md)合读。`Name` 为单个名称，`Path` 为可带模块限定的名称，语义阶段校验上下文、权限和能力。泛型参数列表与实参列表都不能为空。

```text
TypeParams   = "<" Name { "," Name } ">" ;
TypeArgs     = "<" Type { "," Type } ">" ;
Type         = Path [ TypeArgs ] [ "?" ] ;
Record       = [ "pub" ] [ "unique" ] [ "mutable" ] "type" Name [ TypeParams ]
               "{" { Field | Method | PublicCtor } "}" ;
Field        = [ "pub" ] [ "mut" ] Type Name ";" ;
PublicCtor   = "pub" "constructor" ";" ;
Method       = [ "pub" ] [ "mut" ] Type Name "(" [ Params ] ")" [ "throws" Type ] Block ;
Function     = [ "pub" ] Type Name [ TypeParams ] "(" [ Params ] ")" [ "throws" Type ] Block ;
Enum         = [ "pub" ] "enum" Name [ TypeParams ] "{" Variant { "," Variant } [ "," ] "}" ;
Pattern      = Path [ TypeArgs "." Name ] [ "(" ( Name | "_" ) ")" ] ;
Destructure  = "let" Path [ TypeArgs ] "{" FieldBind { "," FieldBind } [ "," ] "}"
               "=" [ "move" ] Expr ";" ;
FieldBind    = Name ":" ( Name | "_" ) ;
ListLiteral  = "[" [ Expr { "," Expr } [ "," ] ] "]" ;
Endpoint     = [ "^" ] Expr ;
Subscript    = "[" ( Endpoint | [ Endpoint ] ".." [ Endpoint ] ) "]" ;
ForEach      = "foreach" "(" "let" Name "in" Expr ")" Block ;
LoopExit     = ( "break" | "continue" ) ";" ;
```

`throws` 仍只接受单个合法的不可变具名错误类型或枚举，保留已有私有平台绑定特例。`move` 只在指定的移交位置有效。补充 `var b = move a;`、`return move a;` 和完整换绑中的整体移动。`let` 解构只接受字段名和显式目标。以上轮廓省略旧表达式产生式，带类型实参的调用、成员和范围的优先级见[解析器](parser.md)。

[回到版本首页](README.md) · [所有权](ownership.md) · [集合](collections.md)
