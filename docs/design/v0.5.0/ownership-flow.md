# v0.5.0 · 所有权、借用和控制流分析

**[决策 0039](../../decisions/0039-ownership-and-flow.md)已采纳。** 沿用[整体移交与解构](../../decisions/0015-unique-ownership.md)、[现有借用规则](../v0.3.0/ownership.md)、[借用泛型](../../decisions/0031-borrow-generics.md)、[借用闭包](../../decisions/0037-functions-and-borrowed-closures.md)和[按正文保存的语义事实](../../decisions/0038-body-type-facts-and-ir.md)。[前置实验](../../experiments/ownership-flow-v0.4.0.md)把已发布行为与下列建议分开。

## 首先解释一次真实调用

`selfhost/src/semantics/source/load.lite` 的 `Discover` 包含以下两处操作，省略中间语句。

```csharp
files.Add(Read(provider, mut state.Session, name, module)?);
let loaded = Collect(List<File>.From(move files), sourceRoot != "");
```

`Read` 只借用 `provider`，独占修改 `state.Session`，可能失败。成功才追加文件。失败时不会调用 `Add`，已经读入的文件仍由本地构建器负责清理，游标或会话上已发生的写入不自动撤销。正常路径随后把整个构建器移交给 `From`。若合流或清理只看语法顺序，容易把尚未执行的移交套到失败路径上。

## 编译器取舍

- C# 的[确定赋值规范](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/language-specification/variables#94-definite-assignment)要求在所有相关入边上确认赋值。[Roslyn 实现](https://github.com/dotnet/roslyn/blob/main/src/Compilers/CSharp/Portable/FlowAnalysis/DefiniteAssignment.cs)合并已赋值集合。[`scoped`](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/statements/declarations#scoped-ref)限制引用逃逸，[`using`](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/statements/using)保证资源退出时释放。引用安全与独占访问需分别判断。
- Rust 在 [MIR 上检查借用](https://rustc-dev-guide.rust-lang.org/borrow-check.html)，以[移动路径](https://rustc-dev-guide.rust-lang.org/borrow-check/moves-and-initialization/move-paths.html)和[区域推导](https://rustc-dev-guide.rust-lang.org/borrow-check/region-inference.html)跟踪初始化和活跃借用，并通过[清理展开](https://rustc-dev-guide.rust-lang.org/mir/drop-elaboration.html)处理有条件的释放。LiteLang 先保留整体移动，在借用冲突检查中使用字段路径。
- Go 的[逃逸分析](https://go.dev/src/cmd/compile/internal/escape/escape.go)沿数据流判断指针是否会比栈对象活得更久，并记录形参到结果及堆的流向。[`defer`](https://go.dev/ref/spec#Defer_statements)按函数退出执行。可借鉴可复用的跨函数摘要。LiteLang 受限借用越界时应报告错误，不能悄悄改为堆上保活。

## 建议的数据模型

| 需要回答的问题 | 检查依据 |
| --- | --- |
| 谁持有这个值，能否再次使用 | 当前 `BodyId` 的局部槽或临时槽，以及到达此处的移交与初始化状态 |
| 这次访问会碰到哪些存储 | `PlaceId` 对应根绑定和字段投影。使用已解析的字段身份与前缀关系，显示名仅用于诊断 |
| 哪种访问正在生效 | `LoanId` 对应路径、只读或独占权限、借用起点、结束条件和来源位置 |
| 哪个出口由谁清理 | 所有者、已初始化范围、临时值与退出的作用域。区分成功、失败、跳转和短路路径 |
| 为什么无法使用 | 相关操作和控制流边、冲突路径、根因及分析完整性 |

所有权、绑定是否可写、借用是否活跃、是否需要运行库回收分开记录。`let` 持有的独占值可以整体移交，但不能经该绑定写入。`mut` 允许当前调用写入，不能据此移走借来的所有者。不可变集合可共享底层存储，`Shared<T>` 则继续遵守显式共享和 GC 规则。

## 可达性与合流

现有 `src/sema/flow.rs` 为每个可达块保存可能已移交的槽及一个移交位置。`src/sema/borrow.rs` 在检查调用和遍历时维护活跃借用。建议在新的 Typed IR 中显式记录操作和边，以便检查、查询和后续生成共用依据。

1. 每个函数、方法、Lambda 独立建图。入口标记可达，其他块从不可达开始。普通分支、匹配、短路、循环回边、`break`、`continue`、`return`、`throw`、`?` 与 `yield` 的出口分别建边。跳转只抵达其实际目标。不可达代码仍做独立的语法和类型检查。
2. 对已进入作用域的独占槽，可用两位表示可能状态集合。`{持有}` 可读取或移交，`{已移交}` 不可读，`{持有, 已移交}` 也不可读。空集代表没有可达输入，必须与“没有槽被移交”区分。沿可达入边取并集。只有成功完成的整体初始化才恢复成 `{持有}`。
3. 工作队列从入口开始，块的输出状态改变后重新调度后继，直到循环回边也不再改变结果。有限状态负责收敛，证据路径另存，禁止将不断增长的路径序列纳入不动点判断。可用连续表和位集合实现，先用简单表示测量开销。
4. 分析是保守近似。已证明不执行的短路分支不参与移交。对 `if (flag)` 与后续 `if (!flag)` 的逻辑关联，首版不承诺完整谓词推理。只有能证明安全的路径才放行，无法证明时建议调整控制流并解释原因。
5. `--no-gc` 保留 v0.4.0 的独立标准。对已纳入的函数，不能只用所有权分析裁剪后的边推断无 GC。实测 `false && Use(move b)` 不消耗 `b`，而把 `examples/cycle.lite` 的调用放入 `if (false)` 仍报 `E0501`。以后若改按优化后的可达性链接，需要另行评审和验证。

## 借用冲突与期限

- 同一路径或祖先和后代路径重叠。只读借用可以并存，重叠的写入、换绑或移交与活跃借用冲突。普通值与独占值的不同静态字段可拆借。跨共享句柄、动态索引或切片时，不能仅凭路径外观认为互不相交。
- 普通调用按从左到右顺序获取权限，已有借用覆盖后续实参及调用。`foreach` 的来源在遍历期间保持只读，`continue` 结束本轮元素借用，`break` 退出遍历后释放集合借用。视图保留来源检查，首版不放宽已有稳定来源、禁止返回与存储等规则。
- 借用闭包通过显式捕获建立访问权限，至少覆盖约定的调用区间。计算闭包体的权限时要验证每次合法调用都满足前提，调用者必须考虑可能调用零次或多次。不得因为回调体暂时没有用到捕获，就缩短公开契约或隐式复制。暂缓通用引用返回、部分移动和完整的跨函数生命周期求解。

### 已选定受限两阶段借用

v0.4.0 的 `b.Add(b.Count)` 在接收者处已取得写借用，读取 `b.Count` 报 `E0204`。可先读到局部变量再追加。v0.5.0 将引入一个窄例外，参考 [rustc 的两阶段借用](https://rustc-dev-guide.rust-lang.org/borrow-check/two-phase-borrows.html)。

只对可证明路径稳定的隐式可写方法接收者，先保留写入资格，在实参求值后才激活独占写入。准备期间允许不保留重叠借用、只产生独立值的读取，禁止对重叠位置写入、换绑和移交。激活时仍有重叠借用必须拒绝。实参提前失败时撤销保留并清理，不能进入方法体。显式 `mut` 实参、`foreach` 来源和可写捕获沿用原有规则。

迁移时需调整 `src/sema/lists.rs` 中的旧拒绝用例，同时保留 `Sort(mut rows, mut left, 0, rows.Count)` 和 `b.Append(string.From(move b))` 等反例。不能自动重排实参。

## 让退出路径明确交代资源归属

以 `Take(move b, Step(mode)?, mode)?` 为例。处理第一个实参时，`b` 已移入临时位置。第二个实参失败，调用方清理已取得的临时值。进入 `Take` 后，清理责任转到被调方，正常返回和失败均不自动归还 `b`。

建议逐条退出边推导需要结束的借用和释放的所有者，先保存或移交结果，再逆序清理退出作用域。分支中只有部分路径仍持有资源时，用路径分离、受保护的释放或等价的空槽策略确保恰好清理一次。已有 `src/codegen/expr.rs` 的 `take` 会清空源槽。不要预设每个值都需额外运行时标志。运行时致命契约故障继续沿用已有终止规则。

## 自举范围与 AI 验收

v0.5.0 已选定在 LiteLang 端独立检查现有整体移交、借用路径、受限视图、循环合流和已选的借用闭包，输出可对照的清理责任。Rust 种子继续驱动实际代码生成。诊断格式和具体存储布局另行评审。

- 用[循环反例](../../experiments/ownership-flow-v0.4.0.md)验证 `E0205`。即使源码位置相同，也要能指出“上一轮移交 → 回边 → 本轮再次使用”。对分支保留可复查的入边及代表性原因，不能把“可能已移交”显示为“全部路径都已移交”。
- `E0204` 需要保留两条路径、读写模式、先前借用和必须持续到何时。区分根因和连锁错误，关联同一表达式内重复的冲突。
- 现有 `context` 与 `impact` 优先复用上述证据。变量类型已知时允许查询，即使这个位置的使用非法。禁止自动删除 `move`、补快照、丢弃剩余输入、缩窄作用域或提前返回。
- 对照 Rust、LiteLang 和独立手写预期，验证错误路径、实际输出、资源释放及内存成本。用真实排序函数和[缓冲区用例](../../experiments/queue-buffer.md)检查只通过编译却改变数据的修法。

[检查器与 IR](typed-ir.md) · [借用闭包](functions.md) · [文档索引](../../README.md)
