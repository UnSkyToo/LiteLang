# Task、TaskGroup、Channel、Mutex、Atomic 与失败边界

**[决策 0062](../../decisions/0062-tasks-and-synchronization.md)已选定七项方向，尚未实施。** 延续[结构化并发](../../decisions/0060-structured-concurrency-and-scheduling.md)、[线程内存](../../decisions/0061-thread-memory-and-runtime-selection.md)、[借用与拥有环境](../../decisions/0059-closures-and-escape.md)。具体接口、拼写和分期待整合。[契约实验](../../experiments/task-contracts-v0.6.0.md)中的 LiteLang 程序只使用 v0.6.0 已有机制，没有实际多线程运行库。

[构建驱动](../../../selfhost/src/driver/execute.lite)需要区分系统调用失败、工具超时、进程退出与产物验证。[发布路径](../../../selfhost/src/driver/publish.lite)还要处理清理失败和之前的成功版本。对[共享查询](incremental-queries.md)，取消一个客户端的等待不能取消其他人还需要的计算。这些是设计首批 API 的依据。

## 1. Task 区分执行、结果领取与共享观察

建议先以 `std.task` 中的操作启动任务。单项结果由组内有归属的 `Task<T, E>` 表示。T 为普通成功值，E 为用户错误载荷。显式启动，等待只观察执行，不触发重复执行。任务拥有者掌握清理责任，工作者不能依靠可复制句柄重复取走独占值。首版先避免 void 类型实参，只有状态的操作可提供独立入口。

- 单个结果句柄采用独占责任。候选 `task.Join(move job)?` 等待至终态并一次性取走结果，返回失败时句柄也已消费。不得在作用域外保存该句柄或丢弃后放任后台运行。任务描述、调度器内部存活记录和可复制的任务编号分开。
- 对需要多个读者的编译器查询，会话保留唯一计算，向读者返回快照约束下的只读结果或订阅。等待者各自可以取消。不能将一个可消费句柄复制给多个客户端。
- 首批用具体具名函数和有权限的普通输入。跨线程检查参数、返回值、错误、闭包环境、间接调用及清理。`owned fn` 不自动满足 `Send`。同一回调被多条线程共享还须证明共享访问安全。禁止普通借用或线程本地追踪对象混入可逃逸任务。

## 2. TaskGroup 管理作用域，先交付批处理

建议提供固定输入的有序操作，再评审动态启动、嵌套组和异构结果。候选调用如下。`ParseFile` 返回一份包含普通源码诊断的分析结果，可恢复的工作故障通过任务错误表达。

```csharp
import std.task;

let reports = task.MapOrdered(files, ParseFile, token)?(BuildError.Source);
```

- 启动前按输入下标分配稳定任务身份，按可用预算执行。正常完成按输入位置返回。进度可按完成顺序传递并带上任务标识。物理执行、外部副作用及 I/O 先后没有随结果顺序排序的保证。
- 组拥有未领取的所有子任务。正常返回、提前 return、错误传播或取消离开前都要等已接管的工作得到处理。清理责任在显式可失败的组操作上完成，避免依赖不能报告错误的隐式 Drop。批量操作由组统一收取，后续允许单独 Join 时，已交给调用方的错误不再作为另一条未领取错误重复发出。
- 默认收集独立项的失败，依赖失败的项标记受阻。源码诊断不触发全组取消。对无法继续的基础设施故障停止派发并请求取消。未来单设快速停止策略，保留未开始、已取消与真实失败，不能承诺恰好重现跑完全部工作才看得到的错误集。
- 沿用统一预算。单工作者等待同组任务时须有继续推进的机会。不可持有最后一个工作名额等待只能由同一池运行的消费者或依赖。CPU 批处理与长期阻塞管道分别建模。对无解的等待环报告依赖链。

## 3. 有界 Channel 分开方向和关闭权限

`std.channel` 首批建议提供正容量、有界、先进先出的多发送端单接收端通道。创建方拥有结束发送的权限。暂缓广播、无界队列、选择表达式和容量为零的会合模式。并发生产者之间只保证已经确定的入队顺序，编译输出还需按身份归并。

| 操作 | 语义 |
| --- | --- |
| `Send` | 满时等待空间，允许取消。成功意味着通道已接管，不能据此认为消费者完成 |
| `TrySend` | 立即区分接纳、已满和关闭。普通不可变载荷仍可由调用方持有 |
| `Receive` | 有值时得到 Some，关闭且排空为 None，取消和超时经明确错误返回 |
| `TryReceive` | 区分 Item、Empty、Closed。Item(None) 仍是一条消息 |
| `Complete` | 停止新增发送，唤醒等待者，已接管的消息仍可读。接收端放弃时单独清理剩余项 |

发送、接收、关闭和取消必须有唯一的生效顺序。一旦发送已生效，就不能因为稍后的取消向发送者报告“未发送”。接收已经取走消息也不能再把它交给下一人。取消应唤醒满队列上的发送者与空队列上的接收者。一个生产者失败不能替其他生产者提前正常关闭整条管道。工作失败由任务组报告，关闭本身不能掩盖失败。

[普通泛型](../../decisions/0014-value-generics.md)首批只支持可持有的不可变载荷并验证线程能力。`Channel<ListBuilder<int>>` 不能通过现有值泛型实现，[借用泛型](../../decisions/0031-borrow-generics.md)也不能把参数保存到队列。以后支持独占消息时，`Send(move b)` 即使被拒绝也不恢复旧绑定。需要找回资源应另外设计显式返回未交付载荷的接口，不能靠隐式复制、重试或销毁两次解决。

## 4. Mutex 把互斥量与受保护数据绑定

建议 `std.sync` 优先提供短小的同步 `WithLock` 回调，限定可写借用的作用域。回调能更新受保护记录的可写成员，不能让引用逃逸、把受保护的参数整体移走或交给其他线程。受保护存储必须可由合法的持锁线程访问和清理。`Mutex<Shared<T>>` 不自动取得跨堆权限。

- 等待锁时可取消。取得后保证正常返回和可恢复错误路径都释放锁。取消不能异步打断任意临界区。回调失败不会撤销已经发生的写入，需要原子提交时先构造候选，再在短临界区复核并提交。
- 不支持重入。首批临界区禁止已知会等待其他任务、阻塞收发、再次取得同一锁或跨异步挂起点的操作。间接调用需要检查效果或拒绝不明确的契约。锁外做解析、子查询、文件操作与发射。不能把普通可恢复错误自动等同于内部状态损坏。
- 先使用具体受保护类型和有界借用试验。通用的可变或独占容器、守卫返回、跨过程阻塞效果检查仍需设计。现有[文件锁](../../../std/fs.lite)用于操作系统文件协调，不能替代进程内临界区。

## 5. Atomic 只覆盖独立的小状态

先考虑 `AtomicBool` 和 `AtomicInt` 等少数受支持类型，提供 Load、Store、Exchange、CompareExchange，整数另有返回旧值的 FetchAdd。第一版只提供顺序一致语义，比较交换明确返回观察到的旧值。整数溢出必须按语言契约检查，若要另外允许环绕需另行命名。原子对象本身不得按普通值复制成另一份同步状态。

不能用 `Store(Load() + 1)` 实现并发累加。申请任务序号可用一次原子读改写。发布结果时还要维护读集、覆盖、当前尝试和等待者，建议由会话统一提交，或用短临界区完成。用户 API 与运行库引用计数内部的内存序验证独立。暂缓任意记录原子更新、裸指针、无锁集合和可调内存序。

## 6. 合作取消与等待者隔离

把发出请求的 `CancellationSource` 和只能观察的 `CancellationToken` 分开。父组取消向子任务传播，子任务不能凭令牌取消父任务。取消操作幂等。超时形成有来源的取消原因，应使用单调时钟的截止时间。`Cancel` 返回只说明已请求，`Join` 或组退出才确认任务和清理结果。

| 时机 | 行为 |
| --- | --- |
| 排队中 | 停止启动，释放已接管的输入，标记未开始及原因 |
| 正在计算 | 在文件、正文、实例批次或稳定检查点合作退出，不在任意写入之间强制中断 |
| 等待通道或锁 | 唤醒并裁决是否已交付或取得权限，不能丢掉或重复承担责任 |
| 共用查询 | 撤销当前等待者。仅当其他订阅及间接依赖也不再需要时，才请求停止计算 |
| 提交前 | 复核快照、尝试编号、取消状态与发布代次，过期结果不得覆盖新值 |
| 提交后 | 返回已经生效的事实，不宣称取消撤销了外部效果 |

等待超时只结束本次等待，任务截止时间才针对工作本身。已交出一次性句柄的 Join 不应在中途放弃清理。若需要可取消等待，用另一个不消费结果的观察接口。对未确认退出的子进程必须保留明确的回收故障，不得把超时伪装成全部工作已结束。

## 7. 继续使用有类型的错误与显式映射

保留[单一错误类型](../../decisions/0008-single-error-type.md)与[显式映射](../../decisions/0009-explicit-error-mapping.md)。以下为已跑通的串行模型中的核心声明。

```csharp
enum TaskError<E> { Failed(E), Cancelled, TimedOut }
type Failure<E> { int Index; TaskError<E> Error; }
enum BatchError<E> { Incomplete(List<Failure<E>>) }
```

v0.6.0 不允许将裸泛型参数 E 直接用作 throws 类型。通用回调可以写 `throws TaskError<E>`。已知目标时 `Read(ok)?(TaskError.Failed)` 可保留原始错误，外层 `?(BuildError.Source)` 明确标识失败来自哪一批任务。不能把 `?(TaskError<Fault>.Failed)` 当作已支持的映射语法。普通回调可用显式包装函数，暂缓隐式补错和增加新关键字。

- 源码诊断是分析结果中的事实，允许与可靠的局部结果并存。形如文件读入失败的可恢复错误由 E 表达。取消、截止时间和受阻项有各自状态，通道排空、可选值缺失也各有含义。
- 组在全部必要清理完成后形成汇总。保留已发生的真实错误，即使同组随后取消。按稳定输入序号及原始位置选择主错误，另保留其他错误与清理故障。仅有取消时报告取消或超时。启动失败、无法确认回收和内部故障单列。致命终止沿用现有边界，不能假定普通线程可以从任意崩溃恢复。
- 实验中的失败列表只表示已经开始的若干工作。真实批次还需报告未开始、受阻、取消来源、回收与提交状态。正常查询可以要求部分结果，供构建使用的成功产物必须通过完整检查。不按最先返回的错误裁决成功，不将未覆盖项当成无错误。

## 自举次序与验证

1. 首先用 LiteLang 现有语法表达批量输入、稳定序号、错误封装和结果归并。在[受控进程执行](../../../std/process.lite)与工作区请求上验证有界调度、关闭、取消和清理。遵守[旧种子换代](bootstrap.md)，测试辅助代码不进入日常工具链。
2. 独立原型先做无追踪 GC、普通安全值、具名函数、固定任务组与有界通道。Task 与同步对象需要受控的运行库支持，不能由普通可复制记录冒充。按实际需求评审通用独占泛型、跨线程可写存储、任务作用域和阻塞效果。
3. 以单工作者、双工作者和逆序完成验证同一批语义与产物。故意制造两项失败、取消与最后一次发送交错、满队列关闭、锁内失败、旧代迟到、未领取结果与两个查询读者。检查载荷只清理一次、错误按稳定次序、等待者不泄漏。跟踪尝试编号和工作者信息时不得写进稳定产物。
4. 在类型、所有权、上下文和构建查询里解释任务归属、移交点、等待原因、取消发起者、首个真实失败、其他失败、清理与最终发布。AI 不得自动把可重试发送改成丢弃式发送、重新执行已提交工作或用一个锁掩盖生命周期错误。

## 对照依据

- .NET 的 [WhenAll](https://learn.microsoft.com/en-us/dotnet/api/system.threading.tasks.task.whenall)、[等待与异常](https://learn.microsoft.com/en-us/dotnet/standard/asynchronous-programming-patterns/consuming-the-task-based-asynchronous-pattern)、[Channels](https://learn.microsoft.com/en-us/dotnet/core/extensions/channels)、[lock](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/statements/lock) 和 [Interlocked](https://learn.microsoft.com/en-us/dotnet/api/system.threading.interlocked)。
- Rust 的 [JoinHandle](https://doc.rust-lang.org/std/thread/struct.JoinHandle.html)、[作用域线程](https://doc.rust-lang.org/std/thread/fn.scope.html)、[SyncSender](https://doc.rust-lang.org/std/sync/mpsc/struct.SyncSender.html)、[Mutex](https://doc.rust-lang.org/std/sync/struct.Mutex.html) 和[原子顺序](https://doc.rust-lang.org/std/sync/atomic/enum.Ordering.html)。Tokio 的 [JoinSet](https://docs.rs/tokio/latest/tokio/task/struct.JoinSet.html) 和 [CancellationToken](https://docs.rs/tokio-util/latest/tokio_util/sync/struct.CancellationToken.html) 属于生态库能力。
- Go 的 [sync](https://pkg.go.dev/sync)、[atomic](https://pkg.go.dev/sync/atomic)、[通道关闭](https://go.dev/ref/spec#Close)、[context](https://pkg.go.dev/context) 与扩展库 [errgroup](https://pkg.go.dev/golang.org/x/sync/errgroup)。

[并发调度](concurrency.md) · [线程内存](thread-memory.md) · [独占泛型与资源容器](unique-generics.md) · [文档索引](../../README.md)
