# Lambda、函数值和闭包的生命周期

**[决策 0059](../../decisions/0059-closures-and-escape.md)已选定七项方向，尚未实施。** 延续[函数值与借用闭包](../../decisions/0037-functions-and-borrowed-closures.md)和[本轮推导方向](../../decisions/0058-local-lambda-and-generic-inference.md)。显式类型头、`owned fn`、`copy` 与 `move` 捕获的具体拼写与放行范围待整合。现有行为和两端差异见[回调与环境实验](../../experiments/closure-captures-v0.6.0.md)。

[诊断排序](../../../selfhost/src/semantics/check/report_order.lite)把 `ReportLess` 传给 `merge.Sort`，也在二分查找中直接调用同一个函数。比较器无需保存检查器。若临时筛选某个文件的诊断，借用局部路径即可。若要把筛选条件返回给调用者，当前只能另写一个包含路径的记录及其判断方法。三种需求的区别在于谁保管数据、可以做什么、数据要活多久。

## 1. 短写法保留，完整写法与函数类型对齐

```csharp
let inc: fn(int) -> int = x => x + 1;
let positive = (int x) => x > 0;
let add = (int x, int y) -> int => x + y;
let safe = (int x) -> int => { if (x < 0) { return 0; } return x; };
```

- 没有捕获列表就不能读取外部局部状态。目标已提供输入时保留 `x =>`、`(x, y) =>` 和 `() =>`。显式参数沿用具名函数的 `类型 名字`，需要写类型时加括号并写全。暂缓 `(int x, y)`。形参的 `mut`、`move` 模式与具名函数一致，不能从体内写入推断提权。
- 显式结果写成 `(参数) -> R => 体`，沿用 `fn(参数类型) -> R`。明确错误契约可写 `(string s) -> int throws ParseError => Parse(s)?`。已有目标可提供完整契约。脱离目标时须写明错误类型，禁止仅从 `?` 反推。显式头和目标冲突即报错，函数值之间不生成适配器。
- 全部输入已知时，按[局部推导](lambda-inference.md)检查结果。上下文不足且输出只有 `None` 等无类型依据的结果时，指出缺失的标注。块体用 `return`，`yield` 仍只退出内部结果块。没有捕获且签名完全确定时可直接得到 `fn`。
- 解析时只在完整头后接 `=>` 时确认。分别回归列表、下标、`match`、嵌套函数类型、泛型尖括号、缺失箭头和错误恢复。推导重试不重复建立捕获或执行移交。

## 2. 具名函数值保留精确的签名

```csharp
let compare: fn(ReportKey, ReportKey) -> bool = ReportLess;
let identity: fn(int) -> int = Id<int>;
```

保留具体顶层函数、显式实例化的泛型函数和无捕获 Lambda。精确匹配参数类型与模式、结果和 `throws`。可以局部绑定、传参、返回。`Id` 作为值时没有调用实参，暂不由目标选择泛型实例。函数参数从 byte 到 int 的普通实参提升不能改变已有函数值的签名。

暂缓 `v.Get` 自动绑定接收者。同步借用写 `[v] () => v.Get()`，需长期保存时明确取得合法的拥有值。对扩展方法采用相同规则。暂缓普通记录字段、任意泛型容器、可空函数值、相等和哈希。先区分“使用位置受限”“泛型实例未确定”“确实有借用逃逸”，避免工具对三者都建议复制捕获。

## 3. 拥有环境和消费环境分开

| 候选类型 | 环境 | 调用约束 |
| --- | --- | --- |
| `fn(int) -> bool` | 无捕获 | 可保存于局部或返回，按签名调用 |
| `borrow fn(int) -> bool` | 调用期间只读 | 只作同步参数，可转借 |
| `borrow mut fn(int) -> bool` | 调用期间可独占写 | 可依次调用多次，不能让借用逃逸 |
| `owned fn(int) -> bool` | 独占持有，调用时只读 | 可移交或返回，可以不调用或反复调用 |

```csharp
owned fn(int) -> bool AtLeast(int limit) {
    return [copy limit] (int x) -> bool => x >= limit;
}
```

新类型名暂定 `owned fn`。沿用[独占值](../../decisions/0015-unique-ownership.md)的移交与清理机制，不引入新的共享模型。候选首批允许创建、局部持有、整体移交、返回，以及向只读同步回调临时转借。不提供隐式复制或从借用升级。现有空环境函数继续用 `fn`，无需为每个回调分配环境。

建议先单独试验只读、可重复调用的拥有环境。保存时移入构建器，调用时仅查询 Count，仍可重复执行。若调用时要移出构建器，首批拒绝，以手写 `unique type` 和消费式解构表达。后续单独评审拥有且可写、至多调用一次及外部共享的闭包。消费式调用若失败也已消费，不能自动重试。

## 4. 每个捕获项列出来源和权限

| 写法 | 建立回调时 | 调用时 |
| --- | --- | --- |
| `[limit]` | 借用原位置 | 只读原值，到本次调用结束 |
| `[mut total]` | 独占借用可写位置 | 多次修改原位置，调用方观察写入 |
| `[copy limit]` | 取得当前值，外部可继续使用 | 读创建时保存的值 |
| `[move b]` | 把整个独占值移入，来源立即失效 | 首批只读，不可移出字段 |

`copy` 先限于具有独立保存语义的不可变值，按值类型原有复制规则实现。复制整数直接保存值，字符串和不可变列表可按现有机制保留底层存储。可变 Builder 先显式形成快照或整体移交。禁止自动深拷贝、捕获整个 this、按字段隐式拆分、保存借用形参、视图、借用回调或绕过共享句柄限制。拥有环境首批不混入借用项。

按列表从左到右建立捕获，重复或冲突项拒绝。`borrow fn(mut Checker) -> void` 的可写权限来自本次调用的参数，不允许改写只读捕获。环境只读也可能执行 I/O。无须再增加专门禁止隐式捕获的 `static` 修饰符。

## 5. 接口决定能否逃逸，优化决定存在哪里

```csharp
fn(int) -> bool Bad(int limit) {
    return [limit] x => x >= limit;
}
```

该例应拒绝。返回类型要求无捕获，捕获又借用了即将失效的形参。替换为拥有版本会改变接口和取值时刻，不能作为静默修复。若只希望同步求值，可以将比较留在调用期间，或将 limit 改为显式实参。

1. 在检查阶段根据参数契约判断。借用覆盖后续实参和被调过程，只可传给同样不保留回调的同步参数。沿返回、字段、容器、嵌套捕获、延迟队列和挂起边界检查。未知契约不能假定不逃逸。调用点的合法性不依赖跨模块内联和优化等级。
2. 在 [MIR 和清理](../../decisions/0039-ownership-and-flow.md)中跟踪建立环境、初始化项、移交、转借、调用和释放。若尚未接管就因后续实参失败，由原责任方清理已初始化部分。接管后由接收者负责。正常退出、提前失败和零次调用都恰好清理一次，已经发生的外部写入不回滚。
3. 沿用[现有 ABI](../v0.6.0/abi.md)的代码和环境区分。借用环境有调用期存储。拥有环境还要找到正确的析构逻辑，可以试验环境描述符，暂不冻结布局。不能把[当前借用地址](../../../selfhost/src/backend/mir_emit_call.lite)直接返回。后端可以消除环境、使用栈存储或显式管理堆存储，不承诺每个闭包必然分配或零分配。
4. 类型、所有权和修复查询应连通捕获来源、权限、有效期、跨界位置、清理责任及可能的目标。创建回调与实际执行分别计入分析。`--no-gc` 复核保留代码、间接调用和析构依赖，未知目标报告受阻。禁用追踪 GC 仍然可能使用堆和引用计数。

## 6. 惰性序列以后可以建立在这些约束上

[序列算法](data-processing.md)的 `Any`、`VisitWhile` 和 `FilterToList` 在返回前完成必要调用。对固定路径执行 `rows.Any([path] r => r.File == path)` 可以同步借用。未来若 `Where` 返回可长期持有的迭代器，来源和谓词都要能活到消费结束。只保存谓词却留下指向临时列表的视图仍然不安全。

首批继续用显式立即执行的 API 和手写拉取状态。未来允许保存拥有的来源与具名函数、拥有谓词或具体状态。单次遍历、可重新枚举、提前停止、错误之后的状态及资源释放要各自约定。没有这些保证时，禁止把立即执行改为延迟执行，或通过隐式物化遮住借用问题。

## 7. 异步先规定挂起边界

同步借用如果在挂起前已结束，不影响后续工作。未来第一版挂起点只保留有权长期持有的值，拒绝把仍活跃的栈借用、视图和借用回调直接带入可逃逸状态。先用显式状态和 [MIR 生命周期](../v0.6.0/README.md)检查未启动、正常完成、失败和取消的清理。拥有状态不自动获得线程间传递权限，任务取消也不撤销已经发生的 I/O。

编译器里的延迟任务还有独立限制。即使复制了 TypeId，也不能把它用作另一份快照的类型。要么保留对应快照，要么通过[稳定身份](compiler-database.md)重新定位并处理失效与歧义。可持久化的任务优先保存显式任务种类、输入和快照依据，避免把整个 World 或带地址的闭包放进增量缓存。

## 建议的版本范围和放行条件

- v0.7.0 优先交付显式参数与结果、现有函数值和借用规则的一致诊断、逃逸原因与查询。先让旧种子可读的编译器继续使用现有语法，按照[换代流程](../../decisions/0052-bootstrap-handoff-and-default.md)单独测新语法。
- `owned fn` 只读原型独立验收。优先测试 `copy`，再试验整体 `move`。把手写记录与新实现分别在两个后端、不同优化等级下验证，核对相同输入、结果、失败位置、捕获事件、实际分配、释放、代码体积及无 GC 链接。不可用手写原型代替真正的闭包测试。
- 复核[已有 21 个输入](../../experiments/closure-captures-v0.6.0.md)，加上返回后调用、从不调用、重复调用、移交后再用、构造中途失败、调用失败、关闭优化、未知间接目标和跨快照误用。以诊断排序完整次序作为自举回归。暂缓通用存储、异步调度、生成器与惰性查询框架。

## 对照依据

- C# 的 [Lambda、显式结果和 static](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/operators/lambda-expressions)、[方法组转换](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/language-specification/conversions#108-method-group-conversions)、[延迟 Where](https://learn.microsoft.com/en-us/dotnet/api/system.linq.enumerable.where) 和[异步方法](https://learn.microsoft.com/en-us/dotnet/csharp/asynchronous-programming/async-scenarios)。
- Rust 的[函数指针转换](https://doc.rust-lang.org/reference/types/function-pointer.html)、[捕获模式与调用约束](https://doc.rust-lang.org/reference/types/closure.html)、[迭代器](https://doc.rust-lang.org/std/iter/trait.Iterator.html)和[异步块](https://doc.rust-lang.org/reference/expressions/block-expr.html#async-blocks)。
- Go 的[函数字面量](https://go.dev/ref/spec#Function_literals)、[方法值](https://go.dev/ref/spec#Method_values)、[逃逸分析](https://go.dev/src/cmd/compile/internal/escape/escape.go)、[序列](https://pkg.go.dev/iter)和[并发调用](https://go.dev/ref/spec#Go_statements)。

[调用语法](call-syntax.md) · [推导规则](lambda-inference.md) · [并发与线程安全](concurrency.md) · [文档索引](../../README.md)
