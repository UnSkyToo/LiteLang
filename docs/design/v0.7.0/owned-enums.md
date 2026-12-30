# 独占枚举、OwnedOption、Result 与消费式匹配

**[决策 0064](../../decisions/0064-ownership-enums-and-results.md)已选定七项方向，尚未实施。** 延续[封闭枚举穷尽匹配](../../decisions/0004-explicit-enum-matches.md)、[单错误类型](../../decisions/0008-single-error-type.md)、[可选值与传播](../../decisions/0017-option-and-propagation.md)、[独占泛型](../../decisions/0063-unique-generics-and-borrowed-returns.md)与[任务接口](tasks.md)。具体拼写、诊断等级和放行范围待整合。[40 份旧版输入](../../experiments/enum-outcomes-v0.6.0.md)验证了现有调用出口、手写普通枚举和独占记录，没有实现新语法。

[扫描器](../../../selfhost/src/syntax/scanner/scan.lite)已经把 Found 与 End 作为正常结果，读取或词法失败另行传播。[发布驱动](../../../selfhost/src/driver/publish.lite)必须先保存主操作的结果，再处理解锁、临时文件和清理错误。未来有界队列还要把没能交付的资源交还调用方。这里分别需要业务状态、可保存的计算结果和一个持有实际资源的分支。

## 1. 独占性属于整个枚举

```csharp
unique type Ticket { int Id; }
unique enum Claim { Empty, Held(Ticket) }

unique mutable enum SendOutcome<unique T> {
    Sent,
    Full(T),
    Closed(T)
}
```

独占枚举的所有实例都不能隐式复制，包括 Empty 和 Sent。延续[单载荷规则](../v0.2.0/enums.md)，多项信息先用具名记录组合。每个分支可无载荷、带普通可保存值或带独占值。构造时向独占位置显式移交已有所有者。禁止在枚举中存放临时借用、视图、未满足存储条件的闭包或追踪句柄。也不让普通枚举因某个实际类型参数突然改变复制约定。

沿用上轮深度可变性方向。`unique enum` 用于不含可变状态的载荷。示意中的 `unique mutable enum` 允许可能包含可变状态的 T，具体拼写待评审。它不会自动产生可写借用、部分移动、`Send` 或 `Sync` 能力。活动分支只能通过合法构造与整体赋值改变。先统一具名独占资源嵌套时两端的检查分歧。

## 2. OwnedOption 表示一次领取，ResourceSlot 管理可复用的位置

```csharp
unique mutable enum OwnedOption<unique T> {
    Some(T),
    None
}
```

作为标准库独占枚举试验。普通 `Option<T>`、`T?`、`Some`、`None` 及已有的可空共享句柄规则保持不变。首批用限定的变体名，构造或匹配不根据隐藏推导在两套类型间切换。不开放隐式解包、可选链和自动复制。已知空分支也不能复制已声明的独占类型。

- `slot.TryTake()` 在占用时把原槽改为空并返回持有该项的 Some。若已空则返回 None。这两种结果都是正常状态。写回空状态与移交不能被其他观察者看见半完成的步骤。资源槽仍由调用方持有。已有的要求非空的 Take 可以保留单独的失败契约。
- `match (move item)` 消费的是取出结果。即使本次选中 None，原 item 也已失效。消费整个变量不会自动把该变量重置成 None。再次调用 TryTake 必须作用在仍然存在的槽上。
- 槽的内部可以复用 OwnedOption 的表示，暂不承诺相同 ABI。若某种资源只需一次交接，用[整体解构](../v0.3.0/ownership.md)即可。只在占用与空反复切换的场景引入槽。

## 3. 普通 match 观察，match (move ...) 接管

```csharp
let reply = sender.TrySend(move packet);
match (reply) {
    SendOutcome<Packet>.Sent => {}
    SendOutcome<Packet>.Full(p) => { Inspect(p); }
    SendOutcome<Packet>.Closed(p) => { Inspect(p); }
}
match (move reply) {
    SendOutcome<Packet>.Sent => {}
    SendOutcome<Packet>.Full(p) => { Retry(move p); }
    SendOutcome<Packet>.Closed(p) => { ReturnToOwner(move p); }
}
```

上述接口和 Packet 为示意。第一段只借用已保存的独占枚举，绑定限于各分支同步只读访问。禁止移出、保存、经闭包携走或修改仍被借用的来源。第二段先把拥有的局部变量整体移到匹配位置，所有路径都消耗原绑定。被选分支的绑定拥有载荷，可以显式继续移交。绑定按 let 权限，确需修改时另建合法的 var 绑定。不能依据分支内是否使用 move 自动改变匹配头的契约。

匹配头只求值一次。首批先绑定拥有值再消费，暂缓直接消费字段、索引和借入位置。普通枚举、已有可失败调用的 `match (Open()) { Ok(w) => ... }` 不改义。后者可以直接接管本次成功返回的独占资源。语句和表达式沿用相同的覆盖检查，表达式沿用结果合流与 yield。暂缓带 guard 的条件消费、同一模式部分借用部分移动和任意嵌套移动。

## 4. 按活动分支清理，明确放弃与错误

[类型检查](../../../selfhost/src/semantics/check/body_patterns.lite)应记录主体来源、变体、观察或消费模式、载荷权限与受阻范围。[MIR](../v0.6.0/lowering.md)在读取标签后才访问相应载荷。判定标签以前只允许清理完整、已初始化的值。将活动载荷交给分支绑定后，匹配临时值不再拥有它。空分支没有载荷清理。盲目把已移动值改写为首个变体可能错误地构造另一个资源。

- 不允许整个剩余集合的兜底模式。新增变体必须在观察和消费两类匹配处分别报漏。`Full(_)` 仍明确指向 Full 变体。观察时它不会取走数据。消费时它让本臂的隐含所有者负责释放未绑定载荷。按作用域退出清理，不将其理解成已成功发送。
- 对于需要确认的释放或可恢复错误，优先绑定资源并显式处理。自动清理 FileWriter 只放弃未提交数据。提交、再次发送和清理错误的处理必须允许调用方看见。禁止用自动 Drop 代替 Commit、重试或确认成功。
- 每条正常、return、yield、错误传播和循环出口分别验证。构造尚未完成只释放已取得部分。表达式移交结果时先交给目标位置，再清理其他资源。覆盖赋值先取得新值，在新值求值失败时按路径追踪旧所有权。继续核对[资源清理](../v0.6.0/resources.md)与[枚举布局](../v0.6.0/abi.md)。

## 5. throws 用于调用，Result 用于保存

建议普通值的 `Result<T, E>` 先作为 `std.result` 的具名枚举。沿用值泛型约束，不给用户自定义的同名类型增加魔法。按需导入，不更改现有 Ok、Err 模式的解析优先级。以下显式转换使用的语法已通过[串行对照](../../experiments/enum-outcomes-v0.6.0.md)。

```csharp
enum Fault { Bad(int) }
enum Result<T, E> { Ok(T), Err(E) }
```

- `int Read(...) throws Fault` 是调用契约。直接用 `match (Read(...))` 处理两个出口，或用 `Read(...)?` 和 `Read(...)?(Outer.Source)`传播或显式映射。成功类型可为 void 或独占资源。错误类型沿用现有单一不可变具名类型约束。
- `Result<int, Fault>` 是可独立保存的值。需要放入列表、批处理表或缓存时，在两个出口分别构造 `Result<int, Fault>.Ok(x)` 和 `Result<int, Fault>.Err(e)`。恢复为可传播的函数时显式匹配，分别 return 或 throw。读取原操作只执行一次，重复读取已保存值不应重复执行原操作。
- 不隐式互转。保留 `?` 只传播可失败调用的规则，普通值、Option 和 OwnedOption 都不能直接使用。普通 `Result<void, E>` 仍受 void 类型实参限制。仅有成功标记时使用具名状态枚举。暂缓泛型裸 `throws E`、新捕获运算符、Error 自动转换以及任何共享物理布局的保证。
- 如果真的有两层失败，`Result<T, E> F() throws Outer` 可以表达外层取得记录失败和内层已保存的计算失败。工具应能指出两者来源。禁止把一次失败在两个层次重复包装后要求调用者处理两次。

用户源码有诊断仍可是一份完整分析。查询被取消、依赖受阻、展示被截断也不能仅凭一个 Ok 或 Err 判断可否缓存。保留[按结果和覆盖发布](incremental-queries.md)的限制。获取资源本身失败与成功取得后才发生的故障，需要走各自的清理路径。

## 6. 需要返还资源时用领域枚举

`TrySend(move packet)` 接管后，原 packet 在所有路径失效。Sent 表示队列已接管，Full 和 Closed 各自返回同一个未交付资源的所有权。遇到 Full 只可重试分支取得的新绑定。若另有可取消的等待发送，在接管前取消时需要区分谁持有资源，提交后不能再报告可取回。状态改变与载荷交接必须有明确生效点。

保留[普通消费式发送](tasks.md)的失败后清理契约。需要找回资源时应使用明确的回收接口，不能靠异常或隐式复制找回原变量。`throws` 的错误槽不直接保存独占资源。`Result<T,E>` 的任一侧也不能突破普通值限制。先定义 SendOutcome、Claim 一类能说明领域含义的枚举。暂缓统一 OwnedResult，因为仅成功侧独占、仅失败侧独占及两侧都独占需要不同的参数约定。

| 调用方的问题 | 建议表示 |
| --- | --- |
| 取词成功还是读到末尾，还可能发生词法错误 | `LexStep ... throws Diagnostic` |
| 可复用槽里有没有一个可领取资源 | `OwnedOption<R>`，不把空槽强制解释为错误 |
| 正常排空、收到资源或等待被取消 | `OwnedOption<R> ... throws ReceiveError` |
| 非阻塞接收得到数据、暂时为空或永久关闭 | 独占的三分支枚举。不能把两种无数据状态都折成 None |
| 写入器创建失败，成功后由调用方继续持有 | `fs.FileWriter ... throws Fault`，已有机制足够 |
| 需要保存多项独立计算的成功或失败 | 普通 Result 或包含任务编号、失败与覆盖的具名记录 |

## 7. 诊断、AI 修改与放行

建议首版对标准 Result 和返回未交付资源的接口增加“结果未处理”检查。直接丢弃标明必须处理的返回值应报错，未使用的命名绑定先给出可定位提示。显式穷尽处理、继续返回或交给有责任的容器均可区分。对高风险的资源忽略标明丢弃代价，不能自动在缺失分支填 `_` 或静默销毁资源。不要把任意用户声明的 Result 或普通的离开作用域自动清理都判成错误。具体标注机制和严重性待评审。

`lite ownership` 和 `context --intent fix` 应给出移交发生点、观察与消费的区别、每个分支真正的所有者、可重试条件、错误出口与最后的清理责任。示例中的 Full 分支可重试，Sent 分支不能再次发送。错误经过存储和恢复时应保留原始位置，不能因匹配新类型而丢失来源。

- 自举优先沿用[当前调用出口](../v0.2.0/errors.md)、手写具名结果、已有的独占成功值与整体解构。抽取有真实使用者的普通 Result 接口，先以源码模型测试。保持[旧种子可读](bootstrap.md)。
- 独立试验从具体独占枚举和单个活动载荷开始，验证观察、消费、空分支、放弃、提前失败、重复使用和诊断。再依赖独占泛型实现 OwnedOption 与资源返还。不得通过刷新旧版断言掩盖接受范围变化。
- 双端测试对照[现有 40 份输入](../../experiments/enum-outcomes-v0.6.0.md)。额外覆盖多次借用后消费、错误分支再入队、已有成功结果不得重试、提交或放弃的真实文件、循环与 yield、分支新增、未激活载荷包含资源以及不同优化等级。检查释放恰好一次、错误可见性和无 GC 依赖，不能以计数相同代替行为等价。

## 对照资料

- C# 的[数值枚举](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/builtin-types/enum)、[联合类型](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/builtin-types/union)、[异常处理](https://learn.microsoft.com/en-us/dotnet/csharp/fundamentals/exceptions/)与 [using](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/statements/using)。
- Rust 的 [Option](https://doc.rust-lang.org/std/option/enum.Option.html)、[Result](https://doc.rust-lang.org/std/result/index.html)、[传播表达式](https://doc.rust-lang.org/reference/expressions/operator-expr.html#the-try-propagation-expression)、[绑定模式](https://doc.rust-lang.org/reference/patterns.html)和[返还消息](https://doc.rust-lang.org/std/sync/mpsc/enum.TrySendError.html)。
- Go 的[多返回值](https://go.dev/doc/effective_go#multiple-returns)、[错误值](https://go.dev/blog/errors-are-values)、[类型分支](https://go.dev/ref/spec#Type_switches)、[通道接收](https://go.dev/ref/spec#Receive_operator)与 [io.Reader](https://pkg.go.dev/io#Reader)。

[资源容器](unique-generics.md) · [任务接口](tasks.md) · [能力系统](capabilities.md) · [文档索引](../../README.md)
