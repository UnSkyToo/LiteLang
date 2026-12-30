# 契约编程、静态证明与运行时检查

**[决策 0067](../../decisions/0067-contracts-and-independent-checks.md)已选定八项方向，新增契约尚未实施。** 延续[面向 AI 的开发原则](../../decisions/0001-ai-first.md)、[错误传播](../../decisions/0008-single-error-type.md)、[安全语义](../../decisions/0049-optimization-and-debugging.md)、[独立验证](../../decisions/0050-native-verification-and-bootstrap.md)和[函数效果](../../decisions/0066-function-effects-and-guarantees.md)。具体拼写与交付范围待整合。[前置实验](../../experiments/contracts-v0.6.0.md)在旧工具上使用普通代码、宿主断言和独立期望，不代表 LiteLang 已支持契约声明或自动证明。

## 1. 先约定可机械检查的关系

[ReportLowerBound](../../../selfhost/src/semantics/check/report_order.lite)在按文件、字节起点、代码和终点排序的诊断中，寻找第一个不早于指定文件及起点的位置。只保证下标有效，错误实现仍然可能漏掉正文开头的诊断。范围、顺序、状态变化和错误路径可作为首批契约。自然语言仍需说明业务意图，例如按诊断起点归属还是按区间重叠归属。

区分四层。类型、所有权和能力限制可表达的操作。效果保证限制可能发生的行为。值契约说明在给定条件下输入、输出与状态之间应满足的关系。对照测试与业务样例检查这份关系是否正确表达了意图。契约是需要验证的义务，不能单凭作者声明优化或删掉检查。

## 2. 前置条件是已知调用者的责任

```csharp
int At(ListView<int> items, int i)
    requires (0 <= i && i < items.Count)
    ensures (value => value == items[i])
{
    return items[i];
}
```

候选签名条件写在参数及已有 from、throws、guarantees、where 子句之后。多条规则按源码顺序检查，允许短路保护后续访问。同一调用按既定次序求值一次，将条件绑定到真实接收者与实参。不能为验证重复调用有副作用的实参。编译器对可静态确认的错误定位到调用点与要求处，否则在进入被调逻辑之前验证。检查位置可以因跨模块调用或别名改到入口，必须覆盖函数值、接口和未知外部调用者，不重复检查同一责任。

调用者可以为内部 At 提供合法下标。来自文件、编辑中的损坏源码、网络或用户输入的错误应通过分支、Option、诊断或 throws 处理。解析器的公共入口不能把“输入程序语法正确”写成要求，借此过滤它本来应该处理的输入。契约失败属于程序错误，按现有致命检查处理，不进入普通可恢复错误出口，不能捕获后继续使用破坏了不变量的状态。

## 3. 成功与可恢复错误分别约定

本例检查一个字节读取器，遇到末尾返回 End。`b =>` 和 `e =>` 只在条件中引入结果名，不建立闭包。没有隐藏的 result 变量。void 成功条件只读状态。

```csharp
byte Next(string input, mut Cursor cursor) throws Fault
    requires (0 <= cursor.Offset && cursor.Offset <= input.ByteLength)
    ensures (b => old(cursor.Offset) < input.ByteLength
        && cursor.Offset == old(cursor.Offset) + 1
        && b == input.ByteAt(old(cursor.Offset)))
    ensures_error (e => e == Fault.End
        && old(cursor.Offset) == input.ByteLength
        && cursor.Offset == old(cursor.Offset))
{
    let i = cursor.Offset;
    if (i == input.ByteLength) { throw Fault.End; }
    let b = input.ByteAt(i);
    cursor.Offset += 1;
    return b;
}
```

- 在前置条件成功、函数体开始前，仅保存用到的 old 投影。首批限标量、长度、标签等有固定成本的只读事实。禁止自动深拷贝整个集合、解引用已移交资源、将可变别名当作旧状态，或让临时借用持续到退出。结果仅借用检查，不能被条件消费。
- return、正常落空、throw 和 `?` 的实际出口分别检查。错误映射完成后使用调用方实际收到的错误。先保存唯一的退出值，按现有责任完成会改变可观察状态的清理，再在值与被观察参数仍有效时检查出口并交接。若某个表达式无法在该阶段合法观察，拒绝该契约。致命终止与不返回路径不承诺后置条件已验证。
- 已知业务失败需要原地回滚时才写相应保证，编译器不自动撤回任何写入。错误可伴随已有输出或部分进度，必须按接口实际要求描述。不能把例子的“末尾不动”套到可能跳过空白的完整扫描器。
- `old(i) + 1` 等计算沿用受检整数语义。先用条件保证表达式有定义。条件求值自身出现越界、溢出或除零须指明是契约求值错误，不能包装成布尔条件为假。

## 4. 类型不变量约束可观察的稳定状态

```csharp
type ByteRange {
    int Start;
    int End;
    invariant (0 <= this.Start && this.Start <= this.End);
}
```

ByteRange 只能独立证明起止顺序。是否在某份文本范围内、是否为 UTF-8 边界、是否属于当前快照，必须在携带这些证据的接口上验证。不能给不含来源的整数对承诺这些关系。

首版优先不可变记录和可写路径受封装的记录。首次完整构造、with 更新、工厂返回、恢复外部可见的可写借用以及方法向调用者返回时检查。恢复性错误退出后，只要对象仍供外部使用也应成立。一个方法对内部字段的多步修改可以短暂打破关系，但在重新暴露对象、传进回调或可重入调用前必须恢复。初期无法证明重新暴露安全时拒绝。销毁或已完全移交的旧绑定不能被再次读取。

不对每个字段写入重复检查整个对象。对存在不受控公开写入、别名共享、锁外可变状态或原生指针的类型，先限制支持范围。集合排序等全表不变量可由一次受控构造和不可变存储维护，避免每次二分查找先线性扫描。

## 5. 始终生效的断言与调试断言分开

```csharp
import std.contract as contract;

contract.Assert(begin <= limit);
contract.DebugAssert(PartitionMatches(rows, begin, limit));
```

采用受信标准声明身份的示意写法。已有同名普通函数不获得特殊待遇。requires、ensures、invariant、old 仅在新增语法上下文识别，复核旧的函数、变量和字段名称。DebugAssert 必须由编译器识别，关闭时连条件求值一起省去，不能先按普通函数计算实参。无论启用与否都要完成名称、类型、访问和效果检查。

- requires、ensures、错误后置条件、稳定状态不变量与 Assert 在 dev 和 release 都有效。允许消除已证明冗余的检查，保留失败次序、位置和之前发生的副作用。DebugAssert 可以单独配置，不得用它代替安全检查、错误处理或发布授权，也不能在关闭时把它当成证明前提。
- 首批只允许有明确求值规则的布尔条件，包括标量、稳定的长度或标签、受检比较、逻辑短路及受保护的只读访问。扩展到函数调用时要求纯、无追踪、无分配、无阻塞、无可恢复错误且可验证终止的受限操作。Pure 本身不能保证这些条件。禁止移动、写入、消费枚举和修改隐藏状态。昂贵的参考算法在测试运行器中独立执行。
- 暂缓通用 static_assert、用户可写的 assume、跨集合量词、任意递归证明和可动态关闭的公共契约。验证失败不能被编译成未检查的优化假设。

## 6. 静态证据不足时保留运行时保护

| 结论 | 行为 |
| --- | --- |
| 已证明满足 | 记录依据，可移除该检查。不能移除必要的实参求值 |
| 已证明违背 | 在可确定的违规调用或返回处报告编译错误，关联条件和实际值 |
| 条件合法，静态未决 | 生成受检分支，提供检查点和保留原因。若分析预算耗尽则明确说明 |
| 规则本身不合法或缺少可信信息 | 报契约声明错误或受阻，不伪造成功。若只是某次静态推导不完整且表达式仍可安全执行，则按上一行处理 |

先从常量、整数区间、短路条件、控制流支配、判空和枚举标签开始。追踪长度与对应存储身份，检查循环回边，可能修改或换绑的调用使依赖该状态的旧事实失效。推导须符合实际整数溢出、字节边界和赋值规则。未证实可达性的路径不能仅凭猜测报必然失败。遇到永假前提、互相矛盾的条件或没有正常出口时提示空洞的保证。

先在类型化正文与[控制流](../v0.5.0/ownership-flow.md)中标记义务和来源，再在[统一出口](../v0.6.0/lowering.md)生成检查。MIR 验证条件的支配范围、依赖版本、求值次数、所有权和失败路径。调试和优化版本比较成功值、失败位置与已经发生的效果。禁止在业务实现通过验证前，拿待证明的后置条件去证明它自己。暂不依赖外部求解器完成正常构建。

## 7. 接口替换和增量分析

公开接口的调用者只需满足接口前提。实现不能额外缩小合法输入，也不能减少成功和失败后已经承诺的保证。首版沿用接口前提、继承全部后置义务，允许额外可核对的后置条件。复杂前提替换无法证明时暂缓，不能用运行时对调用方增加检查来解决。多个接口对同一方法的约束若有不同前提，不能直接把前提相与。保留各自适用条件和来源，首批只接受可证明兼容的组合。经函数值调用也不能丢失调用责任。

结合[函数效果](effects.md)和[增量查询](incremental-queries.md)，分别记录声明、实现证明、使用点、来源和运行时计划。收紧前提或削弱后置条件时，沿接口、调用、静态分派与具体泛型实例更新影响分析。即使签名文本相同，依赖的常量、私有字段和判定函数变化也可能使证明失效。失败诊断给出条件位置、实参或出口、旧值、观察值和影响范围。对大值与敏感输入使用受控展示，不为错误报告执行用户代码。

## 8. 用独立的业务判据验证 AI 修改

以诊断定位为例。输入先保证按文件与起点排序。查询键 k 只取当前文件和正文起点，比较遵守字节顺序。若 i 是第一条不早于 k 的记录位置，下面三句可以在常数次元素访问内检查。比较长路径本身仍有字节访问成本。

```text
0 <= i && i <= rows.Count
i == 0          || Before(rows[i - 1], k)
i == rows.Count || !Before(rows[i], k)
```

这组条件能区分“某个合法下标”和“正确的分界位置”，前提是顺序保证成立。ReportHasError 还有独立要求，记录必须属于同一文件，起点必须落在正文的左闭右开区间。不能把通过下标契约当作调用方业务已经正确。

建议给 AI 一份可审查的验证流程。

1. 先明确正常结果、允许输入、失败后的状态和禁止发生的外部变化。保留人工确定的正反例。未知意图单列，禁止将当前实现自动提升为规范。
2. 独立编写期望。用线性查找核对二分查找，用实际文件内容核对发布，用前后状态核对失败是否移动游标。测试空、重复、跨文件、字节边界、提前错误和重新进入。
3. 故意改坏比较符、起点、文件筛选和错误路径，确认契约与测试能识别它们。保留最小输入、目标、编译器和首个分歧。若反例通过，先复查测试是否观测了真正的要求。
4. `impact` 单列契约强度、受保护范围和运行时开销变化。不得自动收紧前提排除失败输入、弱化保证、用调试断言替代必要检查、删除反例或按新实现刷新期望。把已证明、运行时已保护、已测试输入和仍未覆盖的业务假设分别报告。

## 建议分期

v0.7.0 先验证编译器自身的查找、扫描、错误出口、构建与发布约束，建立统一失败信息和独立回归。针对标量、长度、界限和受保护访问原型化 requires、始终生效的断言及有限静态检查。其次验证结果条件、旧值、错误出口和封装记录的不变量。正式放行按[滚动自举](bootstrap.md)复核，不要求前版种子直接理解新语法。复杂证明、外部验证器与自动生成公共契约待后续评审。

## 参考

- [Eiffel 的契约与断言](https://www.eiffel.org/doc/eiffel/Design_by_Contract_and_Assertions)及[替换规则](https://www.eiffel.org/doc/eiffel/ET-_Inheritance)。
- C# 的 [.NET Framework Code Contracts](https://learn.microsoft.com/en-us/dotnet/framework/debug-trace-profile/code-contracts)、[可空分析属性](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/attributes/nullable-analysis)和 [Debug.Assert](https://learn.microsoft.com/en-us/dotnet/api/system.diagnostics.debug.assert)。
- Rust 的 [assert!](https://doc.rust-lang.org/std/macro.assert.html)、[debug_assert!](https://doc.rust-lang.org/std/macro.debug_assert.html)与[实验性 contracts](https://doc.rust-lang.org/nightly/core/contracts/index.html)。
- Go 的[断言取舍](https://go.dev/doc/faq#assertions)、[类型断言](https://go.dev/ref/spec#Type_assertions)与[覆盖引导的模糊测试](https://go.dev/doc/security/fuzz/)。

[函数效果](effects.md) · [测试与重放](testing.md) · [前置实验](../../experiments/contracts-v0.6.0.md) · [文档索引](../../README.md)
