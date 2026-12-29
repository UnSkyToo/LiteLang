# Lowering · 把已检查的语法转换成有类型的基本块

**[决策 0043](../../decisions/0043-structured-lowering.md)已采纳，v0.6.0 的实现与复核见[验收记录](../../experiments/v0.6.0-windows-x64.md)。** [决策 0041](../../decisions/0041-mir-and-backends.md)与[决策 0042](../../decisions/0042-mir-body-and-places.md)确定架构和数据模型。已有程序的求值顺序、所有权和错误行为沿用既有决策。块名和操作名只用于解释。

## 从自举词法器看问题

[NextStringPart](../../../selfhost/src/syntax/scanner/scan.lite) 的 `let value = { … };` 既有早期 `yield`，也有循环、可写方法、失败传播和资源移交。没有转义时直接给出空串或切片结果，不应创建构建器。有转义时才创建构建器。`builder.AppendChar(Escape(source, mut cursor, Literal.Text)?)` 在求实参时可能失败。失败要撤销接收者预留，不进入追加操作，并清理仍由本函数持有的构建器。成功路径最终由 `string.From(move builder)` 接管它。不能把已经发生的游标写入自动回滚。

v0.5.0 已有可复用的经验。自举端 `FlowCondition` 在[控制流检查](../../../selfhost/src/semantics/check/flow_control.lite)中传入真假目标，Rust 端在 `src/codegen/expr.rs` 的 `transfer` 中让多个分支复用新结果位置。各自的检查和生成仍分别展开多种语法。下一步在每套实现内共享一次构图的结果，保留双实现独立对照。

## 1. 按使用位置选择入口

由不可变 AST 和已有的类型、绑定、调用模式、转换、匹配覆盖及来源事实直接构图。按正文使用一个构建器，持有当前块、结果目标、循环目标、清理作用域与正文出口。以下为接口意图。

| 入口 | 调用者需要什么 | 约束 |
| --- | --- | --- |
| `LowerPlace(expr)` | 可以被定位的位置 | 接收者和下标按顺序各求值一次，保留稳定性、借用来源和权限 |
| `LowerInto(expr, destination)` | 把结果交给指定位置 | 直接计算可产生块内值。多分支需要跨块的结果时使用共同的新局部。若无目标可由辅助函数申请 |
| `LowerCond(expr, yes, no)` | 真和假分别去哪里 | 直接连接分支，避免多余的布尔合流。真实副作用必须保留 |
| `LowerStmt(stmt)` | 有序执行与可能的继续位置 | 表达式语句要处置未使用的资源，现有未处理的 `throws` 仍属错误 |
| `EmitExit(kind, target, payload)` | 带着结果退出哪些作用域，最终去哪里 | 记录跨越的作用域及应履行的义务，后续用同一张图展开清理 |

每次转换都消耗明确的起始块。可能产生多个块，仅在存在正常继续路径时才返回一个开放块。已终结路径不追加普通跳转。错误恢复可以保留不完整的区域，须明确标记，不能拿来生成代码。

某些类型事实依赖可达性，例如只有可达的 `yield` 参与块结果推导。可先登记每条供值边的来源和待定目标，求出可达路径及共同类型后在原边上补齐转换并封闭。不可达表达式仍要单独检查类型。禁止为了试探候选类型重复生成有副作用的操作。完整 MIR 交给后端前不得留下待定目标。

结果直写只适用于已证明可用的新位置。已有变量的覆盖赋值先计算右侧，再按原规则替换。实参按从左到右的求值点建立借用或移交。`Take(move b, Step(mode)?, mode)?` 不能等到 `Step` 成功后才移出 `b`。详见[局部与临时值](mir.md)。

## 2. 条件、短路与布尔结果

| 输入 | 转换 |
| --- | --- |
| `!e` | 交换真假目标 |
| `a && b` | 左侧真进入右侧，假直接到假目标 |
| `a \|\| b` | 左侧真直接到真目标，假进入右侧 |
| `if (e) … else …` | 调用 `LowerCond`。只有能正常完成的分支连接后续代码。两边都终结时不生成可达合流 |
| `let ok = e;` 中的短路逻辑 | 同一套条件转换，真、假出口分别写入结果后合流 |

普通布尔计算以已确定的类型生成条件操作。合流只为需要布尔值的场合服务。即使真假去向相同，也不能省略有副作用或可能触发检查的条件。已知为假的左项可以使右侧没有执行边，但代码仍受语法、类型和既有保守依赖规则约束。

## 3. 循环和遍历

`while` 的继续目标是重新测试条件的入口，条件中的临时值每轮按规则结束。`foreach` 的继续目标是推进到下一项，不能直接回到当前元素的入口。每个循环保存独立的 `break`、`continue` 目标及其作用域边界。

```text
source_once → open → test ── empty ──→ finish → after
                       │                 ↑
                     item                │ break
                       ↓                 │
                  bind → body ───────────┘
                          │ normal / continue
                          ↓
                   end_item → advance → test
```

`body` 经 `break` 离开时同样结束当前元素借用，图中以简写表示。每次进入遍历只求集合表达式一次。已有稳定集合在整个遍历期间只读借用，临时集合保活至退出。每轮借用元素，保存为独立值时再按规定取得副本。`continue` 保留集合借用，`break` 和耗尽都结束它。跨出循环的 `yield`、`return`、`throw` 按实际目标结束经过的借用和临时资源。

列表、列表视图和列表构建器可用长度与索引。字典和集合走有效条目，保持[插入顺序与删除重插规则](../v0.4.0/collections.md)，不能按哈希桶遍历。首版只复用循环控制结构，暂缓开放迭代器协议。保留[现有已知长度分析](../../../selfhost/src/semantics/check/flow_control.lite)对零次、一次和可能多次执行的区分，防止给单次循环引入虚假的移交回边。

## 4. 匹配、块结果与 yield

匹配对象求值一次，按类型检查给出的变体集合分派。封闭枚举用 `Switch`，先证明变体再取载荷。每臂单独建立绑定与清理范围，不能穿透。遵守[显式穷尽](../../decisions/0004-explicit-enum-matches.md)，不生成有业务含义的默认结果。底层格式若需要默认边，须明确区分已证明不可达和运行时故障。首版不需要通用的模式判定图。

语句匹配只连接正常继续的分支。表达式匹配与[块表达式](../../decisions/0006-block-expressions.md)共享结果目标。按已确认类型在产生值的边上执行转换，再交出结果。`yield` 找到同一正文中最近的结果块，先保存值、验证视图来源，再退出穿过的作用域，跳到结果合流点。普通 `if` 块、循环和语句匹配不会截获它。Lambda 重置控制目标。每个能正常离开块的路径都须给值，并沿用至少一个可达 `yield` 的规则。已终结的路径无需填充默认值。

在[遍历实验](../../experiments/lowering-v0.5.0.md)的 `Find` 中，`continue` 只到下一项，`break` 先离开循环再执行 `yield 9;`，`yield x;` 先保存当前值并直接结束外层结果块。三个目标不能共用一个“退出最近块”的规则。

## 5. 普通可选值与按需求值

按[可选值决策](../../decisions/0017-option-and-propagation.md)统一“求值一次，再按存在性分派”。`if let` 只在成功边绑定载荷，`?.` 只在存在边计算实参和成员，`??` 只在缺失边求右侧。可选成员本身已经返回 `U?` 时沿用这个结果。只合并当步引入的缺失，不能抹去显式 `Some(None)`。`Shared<T>?` 保持独立的可空句柄表示和 GC 规则。`?.` 仍遵守现有只读、返回类型和错误限制。

下图对应实测表达式 `(Load(mode)?)?.Get(Arg()) ?? Default()`。用符号块名省略常规清理和位置细节。

```text
entry:    try_call Load(@mode) -> loaded(@opt), failed(@err)
loaded:   switch tag(@opt) -> Some: get, None: fallback
get:      %arg = call Arg()
          init @v, call Get(payload(@opt), %arg)
          switch tag(@v) -> Some: found, None: fallback
found:    init @result, payload(@v)
          goto done
fallback: init @result, call Default()
          goto done
failed:   throw @err
done:     return @result
```

`%arg` 只在本块使用。`Get` 的结果跨块使用，因此分派前将其保存到局部 `@v`。`fallback` 的两个来源只有在各自结束了不再需要的借用和资源后才可以复用同一块。相同的返回值不等于相同的调用序列。

## 6. 错误传播与统一的退出处理

可恢复的失败调用只发出一次 `TryCall`。两条边各自初始化对应输出，`void` 成功没有载荷。按源码决定错误边的去向。

| 写法 | 成功 | 失败 |
| --- | --- | --- |
| `match (F())` | 就地进入 `Ok` | 就地进入 `Err`，不自动离开函数 |
| `F()?` | 继续使用成功结果 | 以当前错误退出本函数或 Lambda |
| `F()?(Outer.Inner)` | 同上 | 只在此边用指定的枚举分支包装一次再传播 |
| `match (F()?)` | 对成功值进行普通匹配 | 传播，不能进入成功值的任一分支 |

`throw` 直接走错误出口。可选值缺失和致命的 `Trap` 都不能伪装成可恢复的失败。参见 [throws](../../decisions/0007-typed-throws.md) 和[显式错误映射](../../decisions/0009-explicit-error-mapping.md)。

所有非局部退出共用一套处理。保存目的地、结果、退出原因和作用域边界，由所有权分析决定各路径仍持有的资源，再按取得的逆序展开必要清理。转移出去的结果不能被本地清理。每条正常或错误边都要结束实参借用。预留后求参失败须撤销，进入调用后按接管规则清理。即使目标相同，也不能合并仍持有不同资源的两条路径，除非分别清理或有等价的条件保护。

## 让 AI 能核对结果

建议保留来源、角色和关键前驱。例如 `Default` 的执行条件包含两个缺失入口，`Load` 的失败边不能到达它。输出应区分“可能经过”“本次运行实测”和“已证明不可达”。条件求值、类型补全、运行期分配和错误路径分别给出证据。避免将静态边数当作动态次数。

首次验收用两套独立实现和手写期望核对[分支与调用轨迹](../../experiments/lowering-v0.5.0.md)。再用 [NextStringPart](../../../selfhost/src/syntax/scanner/scan.lite) 验证空串、无转义、合法转义、错误转义及插值，核对原始范围、游标、输出、清理和分配。另测嵌套循环与块、`Some(None)`、`yield` 越过 Lambda、增删枚举变体以及提前求值的反例。不要求块编号或物理排列相同。

## 实现参考

- C# 的 [Roslyn 分支重写](https://github.com/dotnet/roslyn/blob/main/src/Compilers/CSharp/Portable/Lowering/LocalRewriter/LocalRewriter_IfStatement.cs)、[遍历重写](https://source.dot.net/Microsoft.CodeAnalysis.CSharp/Lowering/LocalRewriter/LocalRewriter_ForEachStatement.cs.html)和 [switch 表达式](https://github.com/dotnet/roslyn/blob/main/src/Compilers/CSharp/Portable/Lowering/LocalRewriter/LocalRewriter_SwitchExpression.cs)分别展示显式目标、按集合类型专门化、共享结果临时值。
- Rust 的 [MIR 构建](https://rustc-dev-guide.rust-lang.org/mir/construction.html)、[表达式写入目标](https://github.com/rust-lang/rust/blob/master/compiler/rustc_mir_build/src/builder/expr/into.rs)及[问号运算符](https://doc.rust-lang.org/reference/expressions/operator-expr.html#the-try-propagation-expression)展示结果位置、短路与提前返回。
- Go 的 [range 转换](https://go.dev/src/cmd/compile/internal/walk/range.go)、[switch 转换](https://go.dev/src/cmd/compile/internal/walk/switch.go)和 [SSA 构建](https://go.dev/src/cmd/compile/internal/ssagen/ssa.go)展示按源类型展开、显式控制流与结果合流。

[MIR 数据结构](mir.md) · [资源与清理](resources.md) · [文档索引](../../README.md)
