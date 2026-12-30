# 运算符、泛型数学、静态接口成员与构造语法

**[决策 0074](../../decisions/0074-operators-and-member-syntax.md)已选定八项方向，新增机制尚未实施。** 延续[数值规则](numerics.md)、[接口与实例](../v0.5.0/interfaces.md)、[调用与扩展](call-syntax.md)、[构造权限](../../decisions/0018-module-members.md)、[相等与键](../../decisions/0029-equality-and-keys.md)、[效果](effects.md)与[契约](contracts.md)。新增语法和接口均为候选。现有命令、样例与对照见[边界实验](../../experiments/operators-v0.6.0.md)。

[扫描器的 Span](../../../selfhost/src/syntax/scanner/scan.lite) 有两个相同类型的字段，交换位置仍能通过类型检查。[语法树](../../../selfhost/src/syntax/ast/ast.lite)的 Diagnostic 和 Node 也有多项同型参数。读取 Tree 的节点时，ID 中包含来源树，访问失败要保留缺失语义。[布局加法](../../../selfhost/src/backend/mir_abi_layout.lite)还需要检查负值、溢出和错误标记。写法更短不能丢掉这些条件。

## 八项选择

| 主题 | A | B · 建议 | C |
| --- | --- | --- | --- |
| 运算符 | 仅内建类型 | 固定符号映射到显式实现的标准接口 | 按候选优先级寻找任意重载 |
| 泛型数学 | 每种数值单独写算法 | 组合小接口，精确约束结果 | 统一大而全的 Number |
| 静态接口成员 | 传入初值或策略实例 | 显式声明无接收者的静态函数要求 | 静态状态、默认实现和继承一起引入 |
| 自定义数值 | 基础整数的别名 | 具名值类型选择性实现运算 | 开放单位推导和任意跨类型算术 |
| 用户转换 | 只使用模块工具函数 | 受类型管理的具名转换和可失败工厂 | 允许用户隐式转换与通用强转 |
| 属性 | 字段和普通方法 | 显式只读计算属性 | 读写访问器与隐式存储 |
| 索引器 | 仅内建集合 | 每个类型至多一个只读、单键索引器 | 多个读写重载和可写引用 |
| 对象初始化 | 只有位置参数 | 全字段具名构造，保留 with 和工厂 | 构造后依次调用任意 setter |

## 1. 运算符只指向一个已知契约

保留[名称唯一](../../decisions/0026-scope-and-name-resolution.md)。首个试点只验证二元 `+`。内建算术、字符串连接等仍用既有规则。用户定义类型必须在自己的声明上显式实现标准加法接口。不靠方法碰巧叫 Add，不从普通导入或扩展方法中寻找候选。标准接口按受信声明身份判断，用户自建同名接口不能取得符号资格。

- 首批要求两个操作数和结果为同一普通不可变值类型。实现为静态具名方法。两个操作数按从左到右顺序各求值一次。不得交换操作数、搜索隐式转换链或依据期望返回类型改选目标。
- 操作本身要求只读、无隐式移交、纯、非阻塞且没有 `throws` 出口。普通算术仍可能按已有规则溢出终止。Pure 不意味着 NoAlloc，也不意味着满足交换律或结合律。编译器不得仅凭实现接口就改变求和顺序。上下文需要 NoAlloc 或 NoGC 时额外验证。
- 可以逐步评估同型 `-`、`*`。有多种有效结果的除法、业务错误、精度和舍入政策用具名方法。暂缓自定义比较、位运算、复合赋值、递增及任意新符号。保留编译器对相等、哈希、短路、可选访问、错误传播与赋值的控制。
- 已有静态调用和查询记录应能解释 `a + b` 关联的操作符位置、契约、具体声明和实例。普通函数仍按[成员规则](../../decisions/0035-members-and-instances.md)唯一绑定。两种写法指向同一实现时，影响分析不能漏掉无方法名的符号调用。

## 2. 泛型按算法真正使用的能力约束

以下为候选标准模块 `std.math` 的两个接口。约束自身使用现有的显式实现思路，签名末尾沿用效果讨论稿的拼写。

```text
pub interface Add<T> {
    static T Add(T left, T right) guarantees(Pure, NoBlock);
}

pub interface Zero<T> {
    static T Zero() guarantees(Pure, NoBlock);
}
```

候选调用端显式使用已声明约束。`Add<T>` 在这里要求 `T + T → T`，参与运算的类型自身是实现者。

```text
import std.math;

T Sum<T>(ListView<T> values) where T : math.Add<T>, math.Zero<T> {
    var total = T.Zero();
    foreach (let item in values) {
        total = total + item;
    }
    return total;
}
```

只加两个值时不要求 Zero。调用者能提供初值时沿用当前 `Sum(initial, items)` 的做法即可。空输入若没有自然初值，可提供返回可选值的规约。需要混合元素和累加器类型时应显式指定映射或初值与函数，不靠返回上下文猜测。`Zero` 表达加法单位元的承诺，不等于任意类型的全零内存。用具体性质测试检验 `x + Zero()` 与 `Zero() + x`，接口签名不证明代数规律。

**关键反例。** 按[决策 0073](../../decisions/0073-numeric-types-and-operations.md)，两个 byte 做普通加法得到 int。因而 byte 不满足这里的闭合加法约束。例中的 `Sum<byte>` 必须被拒绝，不能偷偷改成 8 位回绕或 8 位受检加法。可在循环内显式把每个字节提升到 int 累加，避免临时集合。对其他提升到 int 的同型小整数遵循同一规则。int、支持的宽整数可由编译器登记其原有运算和零值。禁止为适配泛型而改变直接调用的检查模式。

## 3. 静态抽象成员与静态分派分开

现有静态分派能将 `total.Add(item)` 绑定到具体类型的实例方法。它需要 total 已经存在。新增能力用 `T.Zero()` 在没有接收者时调用类型提供的函数。接口中无函数体的 `static` 函数表示实现要求，首版无需再写 abstract。类型自身可声明同名同签名的公开静态函数。只提供完整类型实参已知的 `Type.Member(...)` 和已约束的 `T.Member(...)`，不经对象访问静态函数。

1. 定义时检查显式实现、普通或静态成员类别、参数类型及权限、返回、错误和保证。静态函数没有 this。首批不含静态可变字段、初始化顺序、虚默认实现、接口继承、关联类型和额外的方法泛型。
2. 先按实参或显式类型确定替换，再验证约束。`T.Zero()` 必须在泛型定义处有约束依据，不能因为当前只有某个类型被实例化而放行。相同契约来源保留全部，冲突拒绝。静态和实例方法不能用同一个名字形成重载。
3. 具体化时按声明、所属类型和类型实参产生可达的直接调用，验证效果、所有权与 ABI。内建类型和普通类型共享查询结构。检查生成结果是否真的没有额外动态分派或装箱，先测量再承诺成本。

## 4. 具名值类型保留单位与身份

```text
import std.math;

pub type ByteCount : math.Add<ByteCount>, math.Zero<ByteCount> {
    int Value;

    pub static ByteCount Zero() guarantees(Pure, NoBlock) {
        return ByteCount(0);
    }

    pub static ByteCount Add(ByteCount a, ByteCount b) guarantees(Pure, NoBlock) {
        return ByteCount(a.Value + b.Value);
    }

    pub int ToInt() { return this.Value; }
}
```

该片段仅演示类型内部的构造和运算。外部从任意 int 构造需要另设检查非负的工厂。普通加法沿用整数溢出规则，处理外部长度用显式的可恢复方法。`ByteCount`、`ByteOffset` 和 `NodeId` 即使底层都有整数，能做的操作也不同。偏移加长度得到偏移可先写 `offset.Advance(count)`，偏移之差用 `DistanceTo` 说明方向和失败条件。节点 ID 不取得算术能力。

未来 Decimal 可在舍入、范围和异常语义明确时选择合适的接口。若一次计算必须选择舍入或返回错误，保留 `Divide(other, rounding)?` 等具名方法。不要为了让所有自定义类型都能使用相同符号而隐含策略。

## 5. 显式、具名的用户转换

优先复用现有的工厂和实例方法，增加类型侧的静态工厂。例子为 `ByteCount.FromInt(n)?`、`count.ToInt()`、`Decimal.Parse(text)?`。总能无损完成的转换和可能失败的验证分开表达。按数值、单位、编码、复制、位型或舍入区分方法名，传递错误时沿用 `throws` 和 `?`。

保留已有 `byte → int` 等有限的语言规则。用户不声明隐式转换边，首版也不增加统一的用户强转运算符或全局转换搜索。函数调用、泛型推导、运算符、集合键、条件、初始化和值比较都不能靠额外导入而获得转换。可复用的转换规律有真实需求时再设计显式 From 或 TryFrom 接口。新语法不能绕过模块构造权限、借用或 Move 约束。

## 6. 首批只读计算属性

以 [scanner.Span](../../../selfhost/src/syntax/scanner/scan.lite) 为例，以下示意在其现有声明上增加一个只读成员。

```text
pub type Span {
    pub int Start;
    pub int End;
    pub constructor;

    pub int Length { get => this.End - this.Start; }
}
```

- 字段表示存储，属性表示指定的只读调用。属性没有自动后备字段，不影响存储布局、构造参数、结构相等与 Key 生成。访问器通过 `this.Start` 等显式字段名读取。属性和字段、方法同名时拒绝，不允许扩展导入改变绑定。
- 首版要求读取不写接收者、无 IO、无可恢复错误、无外部阻塞和动态分配，效果按实际实现验证。优先常数时间的直接计算。纯度不能证明时间复杂度，扫描整个文件、统计整棵树、构造快照或访问外部状态都保留具名方法。保留原有算术和边界检查。需要新增堆分配或错误路径时不自动放宽契约。
- 一个读取点求值一次，每次访问独立，不能假设已经缓存。读取产生普通值，首批不作为可写位置、`mut` 实参、可移出存储或长期借用返回。持有引用计数存储的结果需报告保留或复制成本。
- 保留字段本身的可变性规则。需要验证、可能失败或修改多项状态时优先写 `SetCapacity(n)?` 等显式变更方法。暂缓通用 set、init、自动属性、隐式 field 和有副作用的惰性 getter。

## 7. 每个类型一个单键只读索引器

候选语法用 `this[...]` 声明访问接口，`this.GetExpr` 仍是具名方法。实际接入前要证明其实现满足读取效果和结果限制。

```text
pub Node? this[ExprId id] { get => this.GetExpr(id); }
```

- 首版索引器要求一个精确的键类型和一个确定的返回类型。接收者和键从左到右各计算一次。返回普通值或可选值，不因 `[]` 变成可写位置。要求只读、无隐式消费或 IO，不把可恢复异常藏在索引内。
- [真实的 Tree.GetExpr](../../../selfhost/src/syntax/ast/ast.lite) 从 ID 提取局部槽前校验 Owner。别树 ID、缺失槽等结果仍为 None。`tree[id]` 若对应这个接口则必须得到 Node?。不能把不同 ID 都转换为 int。其他读法保留 GetStmt、GetBlock 等方法。需要同时按多种键索引时，先用独立表或显式方法，不引入重载搜索。
- 现有列表、[字典](../v0.4.0/collections.md)和视图沿用原规则。字典缺键时 `[key]` 的契约失败与 `TryGet(key)` 的 None 不合并。可由查询准确看出每个索引的返回、缺失规则、资源和检查成本。切片、从尾部取值和范围语法单独保留。
- 首版写入用 `items.Set(index, value)` 等方法。将来开放 `items[Next()] += Compute()` 前，需分别验证接收者、索引、旧值读取、右侧运算和写回都只执行一次，期间遵守互斥借用与失败清理。不能做两份表达式的文本替换。

## 8. 全字段具名构造

```text
let span = scanner.Span { Start = 5, End = 9 };
let wider = span with { End = 12 };
```

保持位置构造供短小、含义清楚的类型使用。用新形式构造普通记录时，字段名绑定到具体声明，按以下原则检查。

1. 验证类型可见性、直接构造权限和每个字段的可见性。外部需要 `pub constructor;`。有不可访问的必填字段时走工厂。禁止借新语法直接构造 ID。已有 `with` 继续检查构造权限。首版不允许把计算属性写入初始化列表。
2. 所有存储字段恰好出现一次，报告缺失、重复、拼错和不可访问的字段。不依赖默认零值、字段排序或构造后的 setter，也不混合位置和具名参数。新增必填公开字段可能破坏外部调用者，要进入 API 差异报告。
3. 先按源码从左到右各求值一次，再按声明布局形成完整值。禁止按物理顺序重排有副作用的求值。字段表达式不能观察半成品。失败路径销毁已取得的临时资源并保留原错误，已发生的外部操作不自动撤销。构造后验证适用不变量。首个实验先用普通不可变记录，有消费字段的构造按现有接管规则单独验收。
4. 初始化只能减少参数错位，不能证明 `Start <= End`。不可信输入由可失败工厂处理。`with` 从已有合法值产生新值并重查约束，不原地修改旧值。跨模块省略和更改构造权限必须独立回归。

语法解析需保留原始字段标签坐标和求值顺序，验证与 `match`、`with`、控制流块和模块限定类型的相邻花括号不会造成误判。不得通过查询作用域或从候选类型里择一来决定语法树。泛型构造首版显式写出必要类型实参。

## AI 查询与验收

| 使用处 | 必须能查到的事实 |
| --- | --- |
| `x + y` | 两个操作数及转换、运算类型和结果、内建规则或标准契约、具体实例及溢出路径 |
| `T.Zero()` | 约束来源、是否已具体化、最终函数、可见保证及未知范围 |
| `span.Length` | 字段或属性、读取目标、实际效果、是否分配与结果权限 |
| `tree[id]` | 键与返回类型、归属检查、缺失行为、是否产生独立值 |
| `Type { Field = value }` | 构造许可、字段身份、表达式求值顺序、布局、临时值和清理 |
| `ByteCount.FromInt(n)?` | 数值范围、失败类型、是否分配、传播位置 |

把符号调用与隐含访问器纳入引用、影响分析、语义差异、重命名和调用图。重命名字段时更新所有具名构造和 with 中的标签。重命名实现方法时不得把运算符文本当标识符改写。替换字段为同名属性时单列布局、赋值权限、构造入口和调用成本变化。查询必须区分开放泛型可见的契约与已经绑定的具体实例。工具可以预览等价具名调用和已知行为差异，不自动加转换、默认值、公开构造或更改错误处理。

## v0.7.0 的建议范围

- **先验证调用端。** 沿用前版可读的编译器源码。在新端独立样例上优先做具名记录构造和只读计算属性，核对 Span、Diagnostic、不可伪造 ID、跨模块工厂、with 和求值次序。
- **数学试点。** 先做静态接口函数和闭合加法、零值的小范围验证。让 Count、int、空序列以及必须拒绝的 byte 闭合求和共同验收。对照具名调用和操作符，验证类型、单态化、实际执行、溢出、效果、引用和优化前后结果。不能要求前版种子在启动编译器时已经认识新关键字。
- **再决定开放范围。** 索引器先验证实际的 ID 访问是否比已有方法更清楚。可失败工厂和显式类型转换可先复用现有函数。暂缓可写属性、读写索引器、独立复合赋值重载、任意混合结果类型、用户隐式转换、泛型大接口和默认实现。以上功能不作为[完整自举](bootstrap.md)的先决条件。

## 参考

- C# 的[泛型数学](https://learn.microsoft.com/en-us/dotnet/standard/generics/math)、[静态接口成员](https://learn.microsoft.com/en-us/dotnet/csharp/advanced-topics/interface-implementation/static-virtual-interface-members)、[运算符重载](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/operators/operator-overloading)、[用户转换](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/operators/user-defined-conversion-operators)、[属性](https://learn.microsoft.com/en-us/dotnet/csharp/programming-guide/classes-and-structs/properties)、[索引器](https://learn.microsoft.com/en-us/dotnet/csharp/programming-guide/indexers/)与[初始化器](https://learn.microsoft.com/en-us/dotnet/csharp/programming-guide/classes-and-structs/object-and-collection-initializers)。
- Rust 的 [Add](https://doc.rust-lang.org/std/ops/trait.Add.html)、[关联项](https://doc.rust-lang.org/reference/items/associated-items.html)、[实现一致性](https://doc.rust-lang.org/reference/items/implementations.html)、[From](https://doc.rust-lang.org/std/convert/trait.From.html)、[TryFrom](https://doc.rust-lang.org/std/convert/trait.TryFrom.html)、[Index](https://doc.rust-lang.org/std/ops/trait.Index.html) 和[结构表达式](https://doc.rust-lang.org/reference/expressions/struct-expr.html)。
- Go 的[重载取舍](https://go.dev/doc/faq#overloading)、[类型集合](https://go.dev/blog/intro-generics)、[访问方法](https://go.dev/doc/effective_go#Getters)、[索引](https://go.dev/ref/spec#Index_expressions)和[复合字面量](https://go.dev/ref/spec#Composite_literals)。

[数值类型](numerics.md) · [实验与反例](../../experiments/operators-v0.6.0.md) · [元编程](metaprogramming.md) · [文档索引](../../README.md)
