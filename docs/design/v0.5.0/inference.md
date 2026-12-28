# v0.5.0 · 类型推导、兼容性与隐式转换

**[决策 0034](../../decisions/0034-local-type-inference.md)已采纳。** [决策 0033](../../decisions/0033-type-identity-and-interning.md)已确定语义类型身份与驻留范围。比较两侧的上下文补全和查询格式仍待评审。现有规则见[值泛型](../v0.3.0/language.md)、[数值提升](../../decisions/0011-byte-promotion.md)、[可选值](../../decisions/0017-option-and-propagation.md)和[借用泛型](../../decisions/0031-borrow-generics.md)。

## 一行代码被提取成两行之后

在 `selfhost/src/semantics/resolve/index.lite` 中，`Problem` 的第三个字段是 `List<Site> Related`。当诊断没有关联位置时，`Index.Error` 传入空列表。在 `v0.4.0@dd9983c` 的临时副本上，分别替换该分支，运行 `lite check --project lite.toml --all-targets --no-gc --json`。

| 第三个实参及其来源 | v0.4.0 实测 | 可用的类型依据 |
| --- | --- | --- |
| `List<Site>()` | 通过 | 显式指定元素类型 |
| `[]` | 通过 | 构造器的第三个参数已经确定 |
| `let sites = [];` 然后传 `sites` | `E1301` | 声明处没有元素类型 |
| `let sites = List<Site>();` 然后传 `sites` | 通过 | 声明本身足以确定 |
| `Empty()` | `E1002` | 新增的 `List<T> Empty<T>() { return []; }` 没有提供推导 `T` 的实参 |
| `Empty<Site>()` | 通过 | 显式选择泛型实例 |

对原程序、直接传 `[]` 和显式构造后提取局部变量三版分别用 `--target resolver --no-gc` 构建。输入有效函数、未定义局部引用、重复声明和缺失导入四份文件，各版退出码依次为 0、1、1、1。两种改写与原版的退出码、标准输出和标准错误逐字节一致，合计 8 次对照。这里没有测量分配差异。

**对 AI 重构的要求。** 原来在构造参数里能省略的信息，提取局部变量时可能需要写回来。工具应指出类型来自哪个字段及其定义位置，不能为推导空列表随意添加占位元素。

## 同一个泛型调用的不同答案

定义 `Pick<T>(T a, T b)`，返回第一个参数。令 `b` 是已定型的字节，`i` 是已定型的整数。C# 使用 `byte/int`，Rust 使用 `u8/i32`，Go 和 LiteLang 使用 `byte/int`。表中比较同等调用，省略各语言的命名和泛型拼写差异。

| 语言 | `Pick(b, 66)` | `Pick(b, i)` | 为什么 |
| --- | --- | --- | --- |
| C# | `int` | `int` | 普通值参数提供推导下界，`byte` 可以隐式转换为 `int`。显式 `Pick<byte>(b, 66)` 可以利用范围内的整型常量转换 |
| Rust | `u8` | `E0308` | 无后缀整数可以直接获得 `u8` 类型，已知 `i32` 和 `u8` 不会在该调用中自动互转 |
| Go | `byte` | 推导失败 | 优先从有类型的实参确定 `T`，再检查无类型常量能否表示。`i := 66` 会先确定为 `int` |
| LiteLang v0.4.0 | `E1002` | `E1002` | `66` 已是 `int`。同一形参重复出现要求类型一致。显式 `Pick<int>(b, 66)` 后才按普通参数检查提升 |

本机使用 .NET SDK 11.0.101 的 Roslyn、rustc 1.100.1 和 LiteLang 0.4.0 实测。Go 按官方规范推演，本机没有可用的 Go 命令。C# 的 `int[] xs = Empty();` 在 `Empty<T>()` 返回 `T[]` 时得到 `CS0411`。Rust 的 `let xs: Vec<u8> = empty();` 可确定返回 `Vec<T>` 的 `empty<T>()` 的类型实参，`Vec::new()` 也可以从后面的 `push(b)` 得到元素类型。

- C# 的[泛型方法推导](https://learn.microsoft.com/en-us/dotnet/csharp/programming-guide/generics/generic-methods)、[类型参数求解](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/language-specification/expressions#126313-fixing)和[数值、常量转换](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/language-specification/conversions)。
- Rust 的[推导变量与统一](https://rustc-dev-guide.rust-lang.org/type-inference.html)、[整数字面量](https://doc.rust-lang.org/reference/expressions/literal-expr.html#integer-literal-expressions)和[允许隐式调整的位置](https://doc.rust-lang.org/reference/type-coercions.html)。
- Go 的[类型推导](https://go.dev/ref/spec#Type_inference)、[变量声明](https://go.dev/ref/spec#Variable_declarations)及[可赋值性](https://go.dev/ref/spec#Assignability)。

## 已选定保留的规则

### 先从实参确定泛型，再检查能否传入

```csharp
T Pick<T>(T a, T b) { return a; }

T Resolve<T>(T? hint, List<T> rest, T value) {
    return hint ?? rest.TryGet(0) ?? value;
}

int Main() {
    return Resolve(None, [], 42);
}
```

v0.4.0 原生返回 42。第三项使 `T = int`，前两项分别取得 `Option<int>` 和 `List<int>` 的期望类型。`Pick(None, Some(42))` 和 `Pick(Some(42), None)` 都能确定 `T = Option<int>`。`Pick(None, None)` 缺少依据。保留只从调用实参推导泛型的边界，不从目标返回类型、后续语句或可能实现接口的类型列表猜测。

当实参已各自有类型时，所有对同一 `T` 的推导证据必须一致。`Resolve(None, [42], b'*')` 也报 `E1002`。显式指定 `Resolve<int>` 才允许第三项提升。避免仅仅交换实参顺序就改变类型结论。`where` 在代入之后验证，满足接口不产生接口值、装箱或动态分派。

### 赋值方向、结果合并与权限

| 场景 | 建议 |
| --- | --- |
| 普通参数、返回、可换绑变量的赋值 | 以声明或既有绑定类型为目标。保留 `byte → int` 及现有可空共享句柄规则。不隐式缩窄 `int`，即使常量在范围内也沿用现有规则 |
| 算术、列表元素、`match` 与 `yield` 结果 | 各自遵循现有运算与结果合并规则。混合 `byte` 与 `int` 得到 `int`。两个字节的算术也得到 `int`，两个字节作为同一列表的元素则保留 `byte` |
| 集合与可选值 | `ReadMany(List<int> xs)` 接受 `ReadMany([b'*'])`。先写 `let xs = [b'*'];` 得到 `List<byte>`，再传入报 `E0104`。直接构造可逐项检查，已有容器不做隐式逐项转换。普通 `T` 进入 `T?` 仍需 `Some` |
| `mut`、`move` 与视图 | 精确匹配类型，独立验证实参模式、可写性、借用来源和移交状态。拒绝用临时 `int` 代替被要求原地写入的 `byte`。禁止隐式快照、取得所有权或延长视图寿命 |
| 显式转换 | `byte.FromInt` 和 `char.FromInt` 保留可失败契约。字符与字节、整数、文本不自动混用。暂不开放用户自定义隐式转换 |

## 局部上下文的覆盖边界

1. **同一表达式内。** 允许在没有外部期望类型的 `match` 和块表达式中，从已确定的结果推导缺少上下文的 `None` 或 `[]`。例如一个分支写 `Some(42)`、另一个写 `None`，两种顺序在 v0.4.0 均报 `E1101`，建议都得到 `Option<int>`。`Some(42)` 和裸 `0` 仍拒绝，两个 `None` 也不能自行决定载荷类型。
2. **比较两侧。** v0.4.0 的 `x == None` 和 `None == x` 在 `x` 已为 `int?` 时仍报 `E1101`。建议对 `==`、`!=` 允许另一侧唯一确定的普通可选类型补全 `None`，继续检查 `Equatable`。`Option<List<int>>` 不能通过此规则绕过列表的比较限制，判断是否有值可以用 `if let`。不把普通 `None` 当成共享句柄的 `null`。
3. **可选的局部类型标注。** 已选定 `let sites: List<Site> = [];`、`var selected: SymbolId? = None;` 这种写法。标注给初始化式提供已知目标，`let/var` 仍控制绑定权限。v0.4.0 尚无此写法，现阶段可写 `List<Site>()` 和 `Option<SymbolId>.None`。
4. **边界。** 只给需要上下文的表达式补类型。已确定的 `TypeId` 保持原样。即使有局部标注，`Empty()` 仍需写明泛型实参。暂缓跨语句回推和任意多层泛型调用之间的联合求解，保持诊断原因靠近写法。

## 自举实现与 AI 反馈

- 使用[类型身份](type-identity.md)区分已知类型、需要期望类型的表达式、受前序错误阻塞的表达式。类型池只接收规范类型。已知类型先收集证据，再按原有从左到右的顺序完成实参检查。试探推导不重复执行实参、登记移动、创建借用或报告诊断。
- 候选内部操作为 `Infer(expr)`、`Check(expr, expected)`、`InferTypeArgs(call)` 和 `CanPass(argument, parameter)`。类型相同、可按值转换、满足约束和可合法传参分别给出结论。把来源、实际类型、期望类型、最终类型和转换依据挂在使用位置上。
- `Pick(b'A', 66)` 已在 `E1002` 中关联了第一处推导。建议另列 `T` 的全部约束来源及各自字节区间。`Pick<int>` 会提升字节，改写成两个字节实参则选择 `byte` 实例。工具应展示影响，避免自动代选。`Pick(1, Missing())` 应先指出未定义的 `Missing`，保留 v0.4.0 的单条 `E0103`。
- 用 `Index.Error` 提取局部变量、形参顺序互换、同值不同数值类型、嵌套可选、`None` 对称比较和有副作用的 `mut/move` 实参检验。逐项比较 Rust 与 LiteLang 的类型结论、实际转换、错误位置及原生行为。新增候选需另建正反例，不能记作现行能力。

[类型身份与驻留](type-identity.md) · [文档索引](../../README.md)
