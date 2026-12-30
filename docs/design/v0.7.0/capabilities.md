# 接口、能力约束、操作权限与结果义务

**[决策 0065](../../decisions/0065-static-capabilities-and-usage.md)已选定七项方向，尚未实施。** 延续[静态接口](../../decisions/0030-static-interfaces.md)、[泛型接口与约束验证](../../decisions/0036-generic-interfaces.md)、[跨线程权限](../../decisions/0060-structured-concurrency-and-scheduling.md)、[独占泛型](../../decisions/0063-unique-generics-and-borrowed-returns.md)及[结果处理](../../decisions/0064-ownership-enums-and-results.md)。具体语法、标准模块与交付范围待整合。见[旧版 52 组输入](../../experiments/capabilities-v0.6.0.md)。

[语法树模块](../../../selfhost/src/syntax/ast/ast.lite)中的 ReportAll 要求接收者实现 DiagnosticSink，并要求本次调用取得写权限。Counter 可计数，独占 Builder 还持有多张表，二者没有相同的复制和清理行为。[源码提供者](../../../selfhost/src/semantics/source/source.lite)可以通过统一接口读磁盘或内存。若以后把加载改为并行，还要单独证明跨线程访问、输入快照与实际调用的运行时需求。

## 1. 一个约束入口，按不同依据检查

建议沿用 `where` 组合行为接口和可证明的类型能力。保留形参模式、参数权限和调用结果义务的原有位置。让工具用同一个入口查询结论与原因。

| 要回答的问题 | 所需依据 | 首批写法 |
| --- | --- | --- |
| T 支持哪些行为 | 显式接口声明、已代入的类型实参、完整方法签名 | `where S : Sink<T>` |
| T 满足哪些可组合保证 | 语言规则、声明选择、字段、载荷、捕获与可信运行库约定 | `Key`、`Equatable`，候选 `cap.Send` 与 `cap.Sync` |
| 泛型体可以怎样使用参数 | 形参类别与本次读写、接管契约 | `<T>`、`<borrow T>`、候选 `<unique T>`，以及实参上的 `mut`、`move` |
| 现在能否移交某个位置 | 所有者、初始化、别名、尚未结束的借用和可达控制流 | `move item`，不增加 Move 接口 |
| 退出时要做什么 | 具体类型及活动分支、位置当前责任和退出路径 | MIR 自动清理，显式提交使用普通接口 |
| 调用结果能否直接丢弃 | 声明和返回类型的处理要求、具体的使用位置 | 候选 `must_use`，不作为泛型约束 |

保留同名接口必须显式实现、一个具体接收者对同一泛型接口定义只提供一组实参、同签名方法保留所有来源并合并具体调用边等规则。继续按[局部推导](lambda-inference.md)先确定类型再验证约束。不要因为作用域内恰好只有一个实现就倒推未知实参或选择重载。

```csharp
interface Read { int Value(); }
key type N : Read { int Number; pub int Value() { return this.Number; } }
int Select<T>(T left, T right) where T : Key, Read {
    if (left == right) { return left.Value(); }
    return 0;
}
int Main() { return Select(N(42), N(42)); }
```

这是现有可执行样例。Key 蕴含 Equatable。Read 提供 Value，不赋予比较能力。约束次序可以改变，行为和选中的方法保持一致。暂缓通用接口继承、自动按形状实现、负约束、关联类型、任意逻辑表达式和用户定义的编译器特权。

## 2. Copy 表示普通值的语义复制

先作为编译器和查询可解释的类型事实。能由合法的普通值读取取得另一份独立持有的值，不保证仅做位复制，不保证零成本。现有 `<T>` 已包含可按值复制、独立保存和深度不可变的保证，首版不要求重复写 Copy。是否有必要开放显式 Copy 约束留待存在更一般的拥有型泛型时复审。

- 不可变列表可以保留同一底层存储，生成的副本需要独立清理。是否实际保留引用由具体操作决定。复制字符串或列表也不意味着支持相等性、哈希或跨线程访问。
- `<borrow T>` 只借用。即使 T 最终是 int 或附带行为约束，也不能将参数私自保存。`<unique T>` 禁止隐式复制。若以后允许显式 Copy 约束，不让它绕过这些模式限制。
- 视图的局部转借、Shared 的别名复制分别附带来源和访问权限，不得据此获得独立存储资格。区分普通绑定的赋值规则与值泛型的准入条件。保留 [Key 的显式参与](../../decisions/0029-equality-and-keys.md)。新加私有字段可能改变外部能力，需要进入影响分析。

## 3. Move 是本次资源交接

一个独占类型在不同程序点可以分别处于未初始化、持有、借用中、可能已移交和确定已移交等状态。只有合法的完整所有者才能交出它。let 的只读访问不阻止交出自己拥有的值，mut 不允许取走借来的值。检查字段重叠、实参由左到右求值、中途失败、循环回边与重新初始化。消费式解构和[消费式匹配](owned-enums.md)使用同一规则。

不提供可自行实现的 Move 方法来证明合法性。Move 也不代表分配地址永远不变、零字节搬运或跨线程安全。`Send` 描述类型可交给另一执行线程，调用点仍要另外通过本次移动检查。

## 4. Drop 由编译器计算，可能失败的完成动作显式调用

保留[资源责任与清理展开](../v0.6.0/resources.md)。公开接口中需要提交、关闭、取消或等待时，明确给出参数模式、成功结果和错误类型。禁止要求用户通过 `where T : Drop` 表示是否需要清理。也不把名为 Drop 的方法自动当成析构代码。

- 对类型和实例报告可能需要的清理，例如无需动作、释放计数存储、依次清理字段、按活动标签选择、执行可信平台资源清理。对本次使用另报发起清理的位置、此前是否已移交以及条件。GC 根登记和撤销仍单列。
- 只包含整数的独占凭证可以禁止复制而没有运行库资源。普通列表可以允许语义复制又需要释放。两者都不矛盾。某个枚举类型可能需要清理，当前选中的空分支可以没有载荷动作。
- [FileWriter](../../../std/fs.lite) 自动清理时放弃未提交数据，只有 Commit 能报告提交结果。不能把引用计数降为零、撤根或释放锁解读成业务操作成功。暂缓用户析构、自定义复制钩子和任意隐式 I/O。

## 5. Send 和 Sync 是可组合、不可伪造的类型保证

```csharp
import std.cap as cap;

void Submit<unique J>(move J job) where J : Job, cap.Send {
    // 工作队列还要单独检查入队、取消和最终清理。
}
```

这是签名示意，Job 表示业务接口。实际接管任务时还须传给合法的队列。要求放在真正跨线程的入口，本地队列或只读加载器不要为了以后也许并行而增加前提。

- Send 允许所有权跨线程传递，包含在新线程合法销毁的保证。Sync 允许从多条线程共享只读访问，仍需证明借用有效期、写入同步与任务范围。二者不能相互替代。单纯出现 Sync 不会放开[约定中仍禁止的短期借用逃逸](concurrency.md)。
- 编译器根据已代入的字段、全部可能的枚举分支、闭包捕获、资源清理和平台能力递归核对。对不可见字段也要验证，面向外部可以只报告类型路径与缺失保证。[引用计数协议](thread-memory.md)必须能支持实际使用。Shared、线程亲和句柄、未知外部入口和擦除了必要保证的函数值不能凭名称放行。
- 把证明类型安全与验证本次调用效果分开。只读回调可以执行 I/O。任务函数还要核对参数、返回、错误、实际调用目标和清理中的运行库依赖。仅写约束不能直接启动线程池，也不能依据 `--jobs` 推导产物能力。将类型需要哪种存储支持与当前目标是否提供支持分开记录，避免用预期结论证明自身。
- 建议新标记以标准模块导出的固定声明身份出现，允许普通模块别名。不能通过声明普通 `interface Send` 或自行实现空接口授予该能力。旧版六个同名接口都能运行，不能把字符串名或别名 cap 作为特权判据。Key、Equatable 继续兼容现有身份。暂缓用户编写不经验证的肯定或否定实现。

## 6. MustUse 是结果的使用义务

建议先允许返回类型和函数声明显式标注。名称示意如下。

```csharp
must_use enum Report { Success(int), Failure }
must_use bool TryPublish(Output output) { /* 示意，省略实现 */ }
```

- 结果类型标注适用于产生该类型的操作，函数标注用于区分同样返回 bool 的不同 API。两者取并集。普通 bool 和用户命名的 MustUse 接口不受影响。void 无成功值可标注。`throws` 的失败出口仍必须独立处理，`F()?;` 传播失败后也要检查成功结果是否被直接丢弃。
- 直接忽略明确标注的结果报错。命名绑定后从未使用，先给可定位提示。显式匹配、继续返回、依法移交或保存可以履行当前使用点的直接义务，不能证明业务最终得到处理。首版暂不追踪任意容器内每个元素的最终去向。保留具名模式忽略载荷的现有规则，指出未交付资源可能被销毁。不给自动修复器生成无意义临时变量来消音。
- 接口方法的调用义务属于公开契约。首批要求接口和实现保留一致的直接使用要求。约束合并保留全部来源，矛盾要求在声明处报告。已标注的具名函数不能经未承诺该义务的函数值静默擦除，尚未扩展表示时拒绝该转换。对具体化后才知道的返回类型重新检查，解释哪个实例引入义务。
- MustUse 不是释放策略，也不放进 where。编译器可保证资源被清理，仍不能据此断言调用者检查过失败、消息已交付或文件已发布。见[枚举对照](../../experiments/enum-outcomes-v0.6.0.md)。

## 7. 统一证明过程、解释与增量复用

沿用[类型准入](../../../selfhost/src/semantics/check/decl_types.lite)、[约束验证](../../../selfhost/src/semantics/check/decl_abilities.lite)与[调用推导](../../../selfhost/src/semantics/check/call_generic.lite)。现有 Satisfies 已可区分内建能力与显式接口，建议把内部布尔结果扩展成可复核的证明。不要把程序位置的可移动状态作为类型的永久属性。

1. **声明与定义。** 解析声明身份，规范化接口和类型实参，保留所有原始约束位置。检查接口实现完整性、冲突、可见性与约束蕴含。未实例化泛型体也必须通过。只承诺已规定的蕴含，不根据当前恰好可用的实现或私有函数体补齐公开条件。
2. **具体调用。** 先确定所属类型和方法实参，按形参模式核对准入，再验证 where、具体方法和本次访问。保留等价契约的各自声明，合并相同的调用目标。用户接口显式实现，内建能力按专用规则检查。不同来源能分别给出失败说明。
3. **控制流与生成。** 在正文中分析位置、借用期限、结果义务、条件移交和清理。具体化后核对能力、运行库与调用边。策略统一不要求通用运行时字典、动态派发或所有结果都在同一个阶段完成。
4. **三种结论。** 已证明提供依据，已否定给出反例路径，受阻标明仍缺的名称、类型、依赖或运行库事实。不能把未知当作满足，不能用过早的假否定遮住根因。重复展开和递归采用有依据的终止规则，不能见到循环就自动放行。
5. **查询与复用。** 使用当前快照、实际类型与约束身份、完整代入和有效假设作为类型证明依据。目标相关结论还需保存对应运行库契约。调用权限额外依赖正文和程序位置。记录接口签名、私有字段、枚举分支、捕获和使用义务的真实读集，变化时按[增量规则](incremental-queries.md)验证。合并证明时保留每处声明与调用点的位置映射，跨快照不能搬用内部 ID。

现有 `lite type --why`、`ownership`、`impact` 与 `context --intent fix` 应共享结论。对同一调用回答缺少了哪一项、依据指向哪里、是否已有合法实现、哪次移动发生在先、什么结果未被处理、修改后改变哪些调用方。不能用自动添加接口、复制资源或开启 GC 来“修复”缺失的证明。

## 建议的放行范围

先给 v0.7.0 自举路径统一现有 Key、Equatable、接口、形参模式和资源分析的依据与查询。增加同名兼容、定义与实例分离、双端诊断和约束重排测试。候选 MustUse 用上一版可读的独立语料验证迁移和调用方义务。Send、Sync 等待线程原型和平台保证后单独放行。不能让尚未实现的标记成为[旧种子重建](bootstrap.md)的条件。

以[52 组输入](../../experiments/capabilities-v0.6.0.md)为基线，补充嵌套私有字段、不同构建目标、别名、相同接口不同类型实参、函数值擦除和取消清理。对比增量与从头检查、查询解释、具体调用边及实际产物。当前实验没有测试新能力的安全性。

## 对照资料

- C# 的[泛型约束](https://learn.microsoft.com/en-us/dotnet/csharp/programming-guide/generics/constraints-on-type-parameters)、[接口](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/keywords/interface)、[using](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/statements/using) 与 [CA1806](https://learn.microsoft.com/en-us/dotnet/fundamentals/code-analysis/quality-rules/ca1806)。
- Rust 的 [Copy](https://doc.rust-lang.org/std/marker/trait.Copy.html)、[Drop](https://doc.rust-lang.org/std/ops/trait.Drop.html)、[needs_drop](https://doc.rust-lang.org/std/mem/fn.needs_drop.html)、[自动 trait](https://doc.rust-lang.org/reference/special-types-and-traits.html#auto-traits) 与 [must_use](https://doc.rust-lang.org/reference/attributes/diagnostics.html#the-must_use-attribute)。
- Go 的[接口类型集合](https://go.dev/ref/spec#General_interfaces)、[比较约束](https://go.dev/ref/spec#Satisfying_a_type_constraint)、[锁复制限制](https://pkg.go.dev/sync#Mutex)和 [go vet](https://pkg.go.dev/cmd/vet)。

[线程内存](thread-memory.md) · [结果与消费式匹配](owned-enums.md) · [函数效果](effects.md) · [文档索引](../../README.md)
