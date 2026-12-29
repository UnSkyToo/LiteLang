# MIR 的正文、基本块、操作和存储位置

**[决策 0042](../../decisions/0042-mir-body-and-places.md)已采纳，v0.6.0 的实现与复核见[验收记录](../../experiments/v0.6.0-windows-x64.md)。** [决策 0041](../../decisions/0041-mir-and-backends.md)确定统一 MIR 与 LLVM 后端的边界。名称、打印形式与验证策略仍可调整。伪代码只展示内部语义，不增加 LiteLang 源码语法。

## 先看哪条路径执行了什么

在 `b.Add(Stop()?)` 处，v0.5.0 已经能分别报告接收者的预留、撤销和激活。同一源码位置可以有互斥的行为。[前置实验](../../experiments/mir-v0.5.0.md)记录了两套检查器的输出和实际运行结果。新的图应让消费者直接读到下面的分支关系。

```text
entry:
    reserve L0, @b
    try_call Stop() -> ok(@item), err(@error)
ok:
    activate L0
    call ListBuilder.Add(mut @b, copy @item)
    end_loan L0
    return 0
err:
    cancel L0
    throw @error
```

`@b` 是借来的参数。`@item` 和 `@error` 是调用的两个可能输出，只在对应边初始化。`cancel` 解除本次预留，不销毁调用者的列表。`L0` 是一次借用，不是列表位置。这里展示通用调用约定，即使当前样例的 `Stop` 总会失败也保留两条语义边。

## 六项已选方向

| 问题 | 已选方向 | 取舍 |
| --- | --- | --- |
| 正文如何存 | 一个 `MirBody` 对应一份函数、方法或 Lambda 正文。按正文使用紧凑表和强类型 ID | 复用当前自举端的顺序表，避免递归对象图。跨正文访问须验证归属 |
| 块如何结束 | 零条或多条有序指令加一条终结指令。终结指令定义后继和边的角色 | 处理提前退出和错误路径时无需猜测块的排列。前驱表按需派生 |
| 如何定义操作 | 以带载荷枚举区分指令、终结指令和有类型的内置操作 | 编译器可穷尽检查各种消费者。避免字符串操作码和随意组合的可选字段 |
| 局部变量是什么 | 统一的 `LocalId` 表，区分参数、环境、源码绑定和编译器生成的槽 | 表示可定位的语义存储。后端可消除槽，局部编号不决定栈偏移 |
| 临时结果如何传递 | 块内无独立清理义务的计算结果用 `ValueId`，需跨块、取址、借用或持有资源时按需生成局部槽 | 不必自己维护整函数 SSA。跨块会多出可优化的读写，需要实测 |
| 如何表示位置 | `PlaceId` 指向一个局部根和有序的投影。访问方式另记 | 能比较字段、来源和重叠关系，不能仅凭不同 ID 判定互不冲突 |

### 一份正文的表示

```text
MirBody     = owner, stage, entry, locals, values, places, blocks, instructions, origins
Block       = instructionRange, terminator
Instruction = operation, origin
Local       = kind, type, access, sourceBinding?, origin
Value       = type, definingInstruction
Place       = rootLocal, projections
Operand     = Constant | Value(ValueId) | Copy(PlaceId) | Move(PlaceId)
Argument    = ByValue(Operand) | ByLoan(LoanId)
Destination = Define(ValueId) | Initialize(PlaceId) | Void
Origin      = sourceSite, role, parentOrigin?
```

`owner` 验证项目快照、目标、`BodyId` 和具体化环境。泛型定义可保留符号参数，具体实例还要区分 `InstanceId`。转换生成的新正文不能盲用上一阶段的下标。`BlockId`、`InstId`、`LocalId`、`ValueId`、`PlaceId` 不可互换。可以在表的入口验证归属，内部存紧凑下标。大载荷如调用实参、匹配分支、投影列表可单独存表，用区间引用，避免最大的枚举载荷撑大每一行。先测常见指令和整工程的峰值，再决定拆哪些表。

自举端可先用现有 `ListBuilder<T>` 预分配块号，按求值顺序追加指令，封块时写入左闭右开的区间与终结指令，再用 `List.From(move …)` 交给只读分析。只有构建器允许未封闭块。后续变换可按正文重建受影响的表，保留来源映射。临时工作表按正文释放，不要求所有阶段长期并存。

`Operand` 描述一次取值，`Destination` 描述正常结果写到哪里。`Read` 可以是标量取值的打印简写。`Copy` 和 `Move` 在操作数消费点生效，打印器不得把它们再展开为第二次复制或移交。`ByLoan` 引用之前建立的借用，借用记录指回位置。`Void` 只用于没有结果的操作。忽略一个持有资源的调用结果仍须显式接管并清理。`TryCall` 的边输出只能写入对应的局部位置或为空，不能把前一块的临时值带入后一块。

### 操作和出口

| 类别 | 代表操作 | 必须保留的含义 |
| --- | --- | --- |
| 值计算 | `Const`、`Compare`、`Convert`、`Binary`、`TagOf` | 类型、运算种类、溢出策略、显式或隐式转换 |
| 访问与资源 | `Read`、`Copy`、`Move`、`Init`、`Replace`、`Drop` | 只读使用、获得副本、消耗来源、初始化、覆盖和清理分别验证。覆盖前先完成新值求值 |
| 借用 | `Borrow`、`Reserve`、`Activate`、`Cancel`、`EndLoan` | 记录 `LoanId`、路径、读写权限和来源。验证通过后可消去纯分析标记 |
| 调用与构造 | `Call`、`Construct`、`Intrinsic` | 调用目标或间接签名、接收者模式、参数顺序、效果和结果位置。保留接口契约及具体分派依据 |
| 控制流 | `Goto`、`Branch`、`Switch`、`TryCall`、`Return`、`Throw` | 明列目标，区分成功、失败、穷尽匹配和返回。普通可继续的调用留在块内 |
| 运行时检查 | `Check`、`Trap`、`Unreachable` | 需要拆出的检查使用继续边与故障边。致命契约错误按原规则终止，不能改成可捕获错误。`Unreachable` 只表示已有证明的不可达 |

先用单个块内的顺序表达副作用。`TryCall` 为终结指令。即使后面紧跟 `?`，也要保留错误边上的清理和传播。`throw` 是 LiteLang 的类型化失败出口，后端可按现有 ABI 映射。短路、循环、`match` 和 `yield` 展开为基本操作和明确的跳转。取地址、实际执行和保守的 `--no-gc` 依赖分别记录。

```text
test:
    %i = read @pos
    %n = byte_length @value
    %more = less %i, %n
    branch %more -> inspect, done
inspect:
    %j = read @pos
    %b = byte_at_checked @value, %j
    %escape = call NeedsEscape(%b)
    branch %escape -> done, advance
advance:
    %p = read @pos
    %next = add_checked %p, 1
    replace @pos, %next
    goto test
```

节选自 [WriteJsonValue](../../../selfhost/src/cmd/lexer/main.lite) 的首个循环。`done` 接后续逻辑。`%i`、`%j`、`%p` 分属不同块，重复读的是稳定的普通局部。不能为了重用计算结果而重复调用有副作用的表达式。带检查的内置操作在此用简写，须保留越界、溢出和故障位置。空字符串和遍历到末尾时都不能读取下一个字节。

### 局部、临时值与位置

`@pos` 是一个局部绑定，`Place(@pos, [])` 表示其当前位置，`%i` 表示一次读取的结果。后续更新 `@pos` 不改变 `%i`。循环每次进入同一块会重新计算该次的值。块内结果只有一个静态定义，使用前必须已定义。控制流合流处可在每个正常入边分别初始化同一个隐藏局部，跳出了表达式的边无需赋值。任一可达入边漏初始化，都不能在合流处读取它。

`io.Write(string.From(move builder))?` 中，临时字符串虽无源码名字，却需要独立的清理责任。建议将它直接初始化到隐藏局部，成功和错误边各自保证清理一次。移交后的构建器不再持有该资源。不保证每个隐藏局部都分配内存或发生数据复制。可选的槽存活标记只描述存储期，结束存储期不能代替释放资源。

| 场景 | 表示和限制 |
| --- | --- |
| `p.A`、`p.B` | 同一根，分别投影到所属记录的字段身份。普通值的不同字段允许拆借，`p` 与 `p.A` 重叠。字段身份按声明解析，打印时再恢复名字 |
| 枚举载荷 | 先验证当前分支的变体，再允许取其载荷。继续限制部分移动，保留穷尽解构规则 |
| 索引或视图 | 只对语言允许定位的操作建立投影。下标先求值一次，需要保存时写入稳定局部。按值读取可直接用内置操作。不能按不同动态下标或不同视图名推断不重叠 |
| `Shared<T>`、借用参数和捕获 | 保留解引用或借用来源，两个根槽可能指向相同可变对象。别名关系不明时保守处理。捕获环境关联外部声明，不跨正文直接使用父局部编号 |

`Place` 表示访问位置。使用者以 `Read / Copy / Move / Borrow` 等说明用途，当前位置是否可访问取决于程序点、授权和所有权状态。只读绑定仍可在符合规则时整体移交。不同位置共享底层只读数据时，逻辑复制不能被解释为必然逐字节复制。

例如 `Take(move b, Step(mode)?, mode)?` 必须先把 `b` 移到隐藏局部，再执行 `Step`。将 `Move(b)` 直接挂在最后的 `Take` 上会把首次移交推迟到第二个实参之后，破坏错误路径。成功进入 `Take` 时，交出的是隐藏局部持有的值。

## 验证和 AI 查询

1. 构图后检查编号归属、区间、终结指令、入参、边类型及块内先定义后使用。普通块的物理排列不应改变控制流。故意删除一个终结指令或跨正文塞入同下标 ID，验证器应拒绝。
2. 检查后核对所有可达路径的初始化、移交、借用和访问权限，循环按回边合流。将示例的 `err` 边错误地接到 `ok`，应暴露未初始化的 `@item` 或错误的借用状态。
3. 清理展开后按路径核对存活资源。若取得 `move b` 后第二个实参失败，由调用方清理临时所有者。进入被调方后失败则由被调方负责。不能让调用者再次释放。验证器另测漏释放与重复释放。
4. 具体化后拒绝残留的开放类型、缺少签名或缺少必要布局的操作。合法的间接调用可保留至运行期。错误程序中的局部证据继续可查询，不能越过完整构建检查。
5. 工具优先返回源码、操作、当前阶段、关键前驱和规则。原始 UTF-8 区间关联声明和使用，隐式操作另记角色及父来源。按目标和实例区分，复用快照与分页。保留 `reserve` 到 `cancel` 的因果关系，让 AI 可以回答“这次写入为何没有发生”。块号仅在该图内用于导航，不能作为跨版本身份。

## 实现参考

- C# 的 [Roslyn 基本块](https://learn.microsoft.com/en-us/dotnet/api/microsoft.codeanalysis.flowanalysis.basicblock?view=roslyn-dotnet-4.14.0)与[临时结果关联](https://learn.microsoft.com/en-us/dotnet/api/microsoft.codeanalysis.flowanalysis.iflowcaptureoperation?view=roslyn-dotnet-4.14.0)适合工具查询。[RyuJIT](https://github.com/dotnet/runtime/blob/main/docs/design/coreclr/jit/ryujit-overview.md)另有局部表、树形和线性操作。
- [Rust MIR](https://rustc-dev-guide.rust-lang.org/mir/index.html) 以局部和基本块组织正文。[Place](https://doc.rust-lang.org/nightly/nightly-rustc/rustc_middle/mir/struct.Place.html) 和 [Operand](https://doc.rust-lang.org/nightly/nightly-rustc/rustc_middle/mir/enum.Operand.html) 区分位置与使用。LiteLang 拟单列块内计算值。
- [Go SSA](https://go.dev/src/cmd/compile/internal/ssa/README) 显式记录值依赖与内存状态。[Block](https://go.dev/src/cmd/compile/internal/ssa/block.go) 保存控制值、前驱、后继与块内值。首版暂缓完整 Phi 和内存 SSA。

[架构方向](../../decisions/0041-mir-and-backends.md) · [Lowering](lowering.md) · [所有权规则](../../decisions/0039-ownership-and-flow.md) · [文档索引](../../README.md)
