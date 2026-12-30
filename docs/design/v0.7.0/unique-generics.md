# 独占泛型、资源容器和受限借用返回

**[决策 0063](../../decisions/0063-unique-generics-and-borrowed-returns.md)已选定七项方向，尚未实施。** 延续[值泛型](../../decisions/0014-value-generics.md)、[独占与穷尽解构](../../decisions/0015-unique-ownership.md)、[借用泛型](../../decisions/0031-borrow-generics.md)、[控制流](../../decisions/0039-ownership-and-flow.md)与[任务契约](../../decisions/0062-tasks-and-synchronization.md)。具体语法、资源槽接口与交付范围待整合。现行限制及分歧见[44 份输入的实验](../../experiments/resource-owners-v0.6.0.md)。

[构建发布](../../../selfhost/src/driver/publish.lite)需要在提交前持有临时目录与文件锁，退出时区分主操作和清理失败。[MFreeze](../../../selfhost/src/backend/mir_helpers.lite)取得整个 MBuilder 后仍为三个表创建快照。[编译器数据库](compiler-database.md)希望短暂访问已冻结的事实区间。分别评审长期持有、转移责任和借用一段已有存储，避免每种需求都加一个容器。

## 1. 保留已有模式，增加显式独占形参

| 声明 | 允许的用途 | 禁止的用途 |
| --- | --- | --- |
| `<T>` | 深度不可变、可复制且可独立保存的值，沿用现有容器 | 直接保存借用、独占资源或共享句柄 |
| `<borrow T>` | 调用期间只读或经 `mut` 临时写入 | 复制、保存、移交或以拥有值返回所借的 T |
| `<unique T>` | 以具体独占类型实例化，允许借用、接管、整体移交、在独占外壳中保存和按路径清理 | 暗中复制、部分移动、借用升级、当作普通值实参 |

建议第一版只接受编译器已认可的独占类型，包括构建器和具名独占资源。不要自动把普通 int 转成只可移动的值。若同一算法仅需读取或修改两类对象，继续使用借用泛型。如果以后多个库都必须统一处理拥有的普通值和独占值，再讨论更一般的参数模式。代价是当前值容器和独占容器不能仅换一个实参就互相替代。

```csharp
T Forward<unique T>(move T item) {
    return move item;
}
```

`<unique T>` 说明允许哪类实参，`move T item` 说明这次调用取得资源。只读参数 `T item` 仍然借用。函数体不得假定 T 有某个成员，要调用能力时沿用显式接口约束。泛型定义处验证权限，实例化后再核实实际布局、资源操作、线程与 GC 要求，不能根据当前只有一种实例而放宽。

## 2. 类型、形参、字段和绑定是不同权限

```csharp
unique mutable type Envelope<unique T> {
    T Item;
}

T Unpack<unique T>(move Envelope<T> box) {
    let Envelope { Item: value } = move box;
    return move value;
}
```

候选解构由来源确定所属实例，不能借机推导不明确的调用实参。声明上的 unique 禁止复制整个外壳。形参上的 unique 允许它保存独占值。mutable 允许该类型包含可变状态，未标 mut 的字段不能直接改写。let 不授予写入权限，允许将自己拥有的独占值一次移交。访问字段和解构还要满足可见性与构造权限。

建议泛型体若保存可能带有可变状态的 T，要求外层显式为 `unique mutable type`。不因为某次实例是只读资源就默许缺少标注。现有 `unique type Envelope { Resource Item; }` 包含具名 `unique mutable type Resource` 时，两端存在实质分歧。优先统一具名类型的深度可变性检查，并单独复核当前允许的只读构建器字段。若要改变内建构建器的已有行为，应先扫描自举源码并提供迁移。禁止机械给字段增加 mut。

## 3. 先做独占外壳与单槽，再讨论批量容器

先用 Envelope 证明一次接管、一次解构和未领取时的清理。资源可能尚未取得、被取走后还要复用位置时，再提供 `ResourceSlot<unique T>`。它有明确的空与占用状态。第一版可由受控标准库原语表达，若大量用户代码需要区分带独占载荷的多个状态，再评审通用独占枚举和消费式 match。

| 操作示意 | 成功 | 失败 |
| --- | --- | --- |
| `Put(move value)` | 空槽接管整个值 | 槽已占用时保留旧值，按消费式调用约定清理已接管的新值并报错 |
| `Take()` | 返回拥有值，原槽转为空 | 空槽报明确的空状态，不能重复取走 |
| `Replace(move value)` | 返回旧所有者，槽持有新值 | 若限定原槽必须占用，空槽行为须显式定义并保留唯一清理责任 |
| `WithValue(read)` | 同步访问，不取走资源 | 空槽或回调失败分别报告，借用不逃逸 |

以上是行为方向。常见需要重试且不能丢失载荷的场景，优先先取得空槽的独占使用权，或者提供明确返还资源的操作，再决定是否开放可能清理新值的 Put。不要在失败时暗中恢复原绑定。暂缓 Replace 和可恢复发送的通用返回形式。禁止将普通 `T?`、`Option<T>`、`List<T>`、`Dictionary<K,V>` 或 `throws` 的现有可复制约定改为按实参隐式变换。

后续按实际需要提供资源栈或队列。只对已初始化元素负清理责任，扩容不能调用普通元素复制。取走后必须更新占用状态。按值索引、切片快照、普通迭代变量的复制、相等性和哈希都不能直接继承。`Task` 句柄可以独占而成功载荷依旧是普通值。支持资源结果、资源消息和通用 Mutex 需要专门的存储与同步契约，独占本身不能证明 `Send`、`Sync` 或无 GC。

## 4. 取出资源必须留下完整状态

沿用 `return move x`、接管整个参数和字段列全的消费式解构。要从仍需继续使用的容器取资源，通过有明确占用状态的操作完成。继续拒绝 `move box.Item`、`move xs[i]` 和借用后直接移交。若检查空槽与取出分成两步，不能跨可重入回调依靠旧的占用事实。

- 新实参求值失败时，被调用方尚未接管，按[当前 MIR 交接规则](../v0.6.0/resources.md)清理已经取得的临时值。接管后所有权由接收方处理。提前失败、循环、分支、容器释放和任务取消分别验证。
- 清理和成功提交分开。对 [FileWriter](../../../std/fs.lite)，未提交时清理暂存文件，成功路径显式 Commit。可能失败并且调用方必须知道的结束动作保留 throws。不能靠隐式清理发布文件、同步成功、发送最后一条消息或替调用者吞掉错误。
- 默认先不开放用户析构、任意字段部分移动和延迟执行的清理代码。新增泛型资源的构造权限、具体化清理、可见性与布局均须独立核对。

## 5. 受限返回从单一来源的只读视图开始

```csharp
ListView<int> Pair(List<int> items) from items {
    return items[1..3];
}

StringView Prefix(string text, int end) from text {
    return text.ViewBytes(0, end);
}
```

`from` 暂作参数表之后的上下文标记，置于可选 throws 和 where 之前。它只表达成功结果的来源，不能跳过下标、字符边界和错误检查。明确记录参数位置或接收者身份，改名时同步更新源码，不把参数名当作类型身份。实现必须证明每条可达的成功返回确实由所标来源派生，不能只信任标注。即使调用处把同一个值传了两次也不放宽定义处检查。

- 首批接受稳定只读的 string、List、合法视图参数及其子区间。函数可以有多个参数，结果只允许来自标明的一个来源。依照已有规则，调用点的临时值、可换绑来源和构建器不能直接借出。视图参数转借时追踪到最初的所有者，不延长原期限。
- 先验收参数形式。第二步允许 `from this` 只读方法返回稳定不可变字段的区间。公共契约保守借用整个接收者，不能假定私有字段无关。当前字段先存入局部才可切片，放开直接投影要另测清理、稳定性、重入与可见性。局部拥有副本不能伪装成接收者来源。
- 暂缓任意 `borrow T` 返回、可写借用返回、多来源生命周期方程、把视图放入普通容器和经通用函数值擦除来源。函数值接口无法保留来源时拒绝转换。不能把资源槽、互斥守卫或可能被驱逐的缓存项当作稳定列表。

## 6. 让使用边界可以从调用处判断

```csharp
let rows = [9, 20, 22, 8];
let pair = Pair(rows);
let answer = pair[0] + pair[1];
```

成功返回后，将结果借用与调用方实参的来源路径关联。立即使用的视图覆盖本次使用。命名的视图首版保守覆盖其局部块，派生视图、转借、循环回边和分支都要保留来源约束。冲突时可缩小局部块。后续再评估按最后使用点提前结束。来源失效之前不得销毁、换绑、整体移交或产生冲突写入。失败出口未形成返回视图，已有调用借用按原规则结束。

```csharp
ListView<int> Bad(List<int> items) from items {
    let local = [9, 20, 22, 8];
    return local[1..3];
}
```

该例即使在新规则下也应拒绝。来源是 local，声明的 items 没有提供这份存储。不能为了通过检查自动引入保活引用、延长临时值、复制区间或启用 GC。

| 调用方意图 | 首选接口 |
| --- | --- |
| 只在本次操作读取、短暂访问可变容器或持锁数据 | 已有 `borrow fn` 同步回调。用后立刻释放借用 |
| 在若干表达式中组合使用一段稳定数据 | 带来源的只读视图，禁止跨线程、挂起和长期保存 |
| 需独立跨越所有者、快照或工作线程 | 显式复制、提取普通值或移交资源，另查 `Send` 与身份 |
| 从编译会话查单个声明 | 优先返回快照约束的强类型 ID 或小结果。查大表时再比较回调和有来源的区间 |

## 7. 给工具保留资源来源和失效依据

[类型查询](../v0.5.0/type-queries.md)应分别解释外壳属性、泛型参数模式、是否可保存、资源当前所有者、移交发生处和最后清理路径。借用返回需要记录声明中的来源、实际绑定与路径、派生区间、最早冲突和结束范围。修改 `from a` 为 `from b` 会改变调用方的有效期，需要失效对应查询和调用点检查。不要仅按相同的 ListView 结果类型复用旧结论。

- 当一个资源交给多个任务时，指出首次移交、第二次使用以及可替代的同步借用方式。跨线程能力、内存寿命和语义快照分别证明。拥有一个 TypeId 的副本不证明它能查询另一快照。
- 对 `ListBuilder<T>.ToList()`、`List<T>.From(move b)`、视图与回调，分别报告复制、额外持有、可复用来源和调用期要求。不要默认把用户需要保留的快照替换为借用或消费。
- 先统一[实验](../../experiments/resource-owners-v0.6.0.md)的反例，再复核泛型体、跨模块签名、具体 MIR、错误路径、移动两次、空槽、临时值、分支合流、受阻范围和旧引用。用真实文件内容与失败后目录状态核对提交，不能只看进程退出码。

## 版本建议

v0.7.0 优先统一既有独占字段规则与诊断，用现有消费式解构和同步回调完成自举路径。对 `<unique T>` 加独占记录、参数来源标注的只读视图分别做小原型，不让它们阻塞[旧种子重建](bootstrap.md)。按实测需要推进单槽、受限接收者和成批存储。暂缓泛型资源集合全面铺开、通用生命周期参数、可写返回和用户析构。只有新旧检查器、原生行为、实际成本和迁移规则都明确后再确定正式放行范围。

## 对照依据

- C# 的 [using](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/statements/using)、[ref struct 与泛型](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/builtin-types/ref-struct)、[scoped](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/statements/declarations#scoped-ref) 和 [List 的区间访问约束](https://learn.microsoft.com/en-us/dotnet/api/system.runtime.interopservices.collectionsmarshal.asspan)。
- Rust 的 [Copy](https://doc.rust-lang.org/std/marker/trait.Copy.html)、[Option::take](https://doc.rust-lang.org/std/option/enum.Option.html#method.take)、[借用](https://doc.rust-lang.org/book/ch04-02-references-and-borrowing.html)、[生命周期省略](https://doc.rust-lang.org/reference/lifetime-elision.html) 和[文件关闭](https://doc.rust-lang.org/std/fs/struct.File.html)。
- Go 的[赋值](https://go.dev/ref/spec#Assignments)、[defer](https://go.dev/ref/spec#Defer_statements)、[返回局部地址](https://go.dev/doc/effective_go#pointers_vs_values)、[切片有效期](https://pkg.go.dev/bytes#Buffer.Bytes) 和[锁复制检查](https://pkg.go.dev/golang.org/x/tools/go/analysis/passes/copylock)。

[任务接口](tasks.md) · [视图基线](../v0.3.0/collections.md) · [独占枚举](owned-enums.md) · [文档索引](../../README.md)
