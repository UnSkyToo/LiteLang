# 扩展方法、限定调用、链式语法和管道

**[决策 0057](../../decisions/0057-explicit-extension-calls.md)已选定七项方向，尚未实施。** [决策 0056](../../decisions/0056-data-processing-and-iteration.md)已选择明确执行的序列算法。扩展块、导入列表和示例 API 的具体拼写仍是候选，管道暂缓。v0.6.0 的普通方法、函数和回调实测见[调用对照](../../experiments/call-chains-v0.6.0.md)。

## 1. 用明确的声明开放点调用

建议从 C# 风格的泛型扩展块开始，块只声明目标类型和接收者。每个函数仍属于定义模块，保留单一声明、可见性、泛型约束、错误及效果契约。示例位于候选 `std.seq` 模块。

```csharp
extension<T>(List<T> items) {
    pub bool Any(borrow fn(T) -> bool test) {
        foreach (let item in items) {
            if (test(item)) { return true; }
        }
        return false;
    }
}
```

这相当于给模块函数 `Any<T>(List<T> items, borrow fn(T) -> bool test)` 增加一个允许点调用的标记。接收者是第一个只读参数，块内显式使用 `items`。不得获得目标类型的额外私有权限，也不能为类型添加字段、改变布局、补齐接口实现或引入虚分派。[构造权限](../../decisions/0018-module-members.md)和[静态契约](../../decisions/0030-static-interfaces.md)照常检查。

建议首版接收者有明确的外层类型，如 `List<T>`、`ListView<T>` 和具体记录。块参数都须可从接收者唯一确定。暂缓裸 `T` 上的全局扩展、属性、静态扩展、运算符、独占接收者移交和将绑定后的扩展方法保存为函数值。上下文关键字只在明确的语法位置生效，旧标识符继续验证。

## 2. 受限的统一调用与文件级选择

```csharp
import std.seq as s extensions { Any, FilterToList, MapToList };

let exists = players.Any(p => p.IsAlive);
let same = s.Any(players, p => p.IsAlive);
```

- `import std.seq as s;` 只允许 `s.Any(...)` 等限定访问。显式选择的扩展只影响当前文件，不向相邻文件、下游导入者或整个项目传播。新增普通导入或库函数不会扩大点调用候选集。第一版不提供通配选择。
- 上例代表两种独立写法。一个调用只执行一次。限定形式和点形式都绑定到同一个模块函数，不额外生成包装方法。不会把任意普通函数、局部闭包或同名全局变量纳入方法搜索，也不把固有方法自动提升为同名顶层函数。
- 扩展块内的函数按普通模块顶层名称查重。即使接收者不同，同一模块也不能声明两个同名扩展或和普通函数重名。模块内部优先使用已有的普通函数调用。新增同名算法可选不同的模块或明确命名。遵循[文件级导入](../../decisions/0025-directory-modules.md)与[无重载](../../decisions/0026-scope-and-name-resolution.md)。
- 导入时检查扩展名确实存在、可见并具备扩展资格。同一文件对同一个扩展点名只允许一个显式来源。两个库都提供 `Score` 时，可以选择其一，另一个保留模块限定形式。需要两者都显式时不选任何一个。

## 3. 同名不静默改绑

首先按现有规则确定左侧是模块、类型还是值。模块限定调用和静态构造保持原解释。值接收者先检查可确定的静态类型，再查该名字的既有成员、内置成员或约束契约，以及本文件明确选择的同名扩展。根据接收者结构做精确匹配，不通过隐式复制、取视图、可选包装、数值提升或改变权限使接收者适配。

| 当前情况 | 建议处理 |
| --- | --- |
| 只有既有成员 | 走原有解析规则，包括[多份同契约来源](../../decisions/0035-members-and-instances.md) |
| 只有一个显式扩展匹配 | 固定其声明，再检查剩余实参、约束、权限和错误 |
| 同一接收者存在原成员和已选同名扩展 | 在该调用点报冲突。要用扩展就写 `s.Score(x)`，要用原成员就取消该名字的扩展选择，复核本文件受影响调用 |
| 既有成员不可访问、实参错误、借用失败或缺少错误处理 | 保留原有失败原因，不换目标重试。明确的限定函数仍须单独检查 |
| 接收者还不能确定或候选集不完整 | 返回缺少的类型或受阻原因。不能用扩展先猜出一个目标 |
| 同名扩展不适用于当前接收者 | 不影响可用的既有成员。没有既有成员时解释所需及实际接收者 |

在泛型正文中只根据定义处可证明的接收者与约束绑定。实例化必须沿用原契约及其真实分派，不能因为某个具体类型另外有同名方法就改绑。扩展选择不参与动态接口实现。

例子见[两个 Score](../../experiments/call-chains-v0.6.0.md)。已有扩展返回 42，类型升级后新增的固有方法返回 7。仅规定优先级仍可能悄悄改变行为。显式冲突会带来一次源码兼容性调整，换来可审查的行为选择。它无法防止显式改导入、改接收者或删除再新增同名声明带来的变化，这些情况仍须用影响分析核对。

## 4. 接收者、求值与错误

建议只开放只读接收者的点调用。其他参数保持 `mut`、`move`、显式捕获和 `throws` 等既有形式。只读接收者不保证函数无副作用。`seq.FilterInto(items, mut out, test)` 可以开放为 `items.FilterInto(mut out, test)`。移交和写入来源仍保持 `seq.Finish(move b)`、`seq.Sort(mut b, compare)` 等明确写法。

[两阶段借用](../../decisions/0039-ownership-and-flow.md)只适用于符合条件的固有方法接收者。`b.Add(b.Count)` 与 `Add(mut b, b.Count)` 的实测接受性不同。若以后允许可写扩展，必须先明确采用哪套借用时间线及如何显式还原。

先求接收者一次，再从左到右求其余实参，各一次。链中间值保持到对应消费和清理结束。失败时跳过后续调用并沿原有出口清理。只有普通可选访问许可的只读、无 throws 成员才能使用 `?.`。缺失时不得计算实参。`(Load()?).Any(test)` 与 `Load()?.Any(test)` 保留[现有区别](../../decisions/0017-option-and-propagation.md)。扩展调用不引入新的错误传播或默认值规则。

## 5. 逐段推导，按写法兑现成本

```csharp
let names = players
    .FilterToList([limit] p => p.Score >= limit)
    .MapToList<string>(p => p.Name);
```

若 `players` 为 `List<Player>`，前一段返回同类型。下一段的块实参 `T = Player` 来自接收者，方法实参 `U = string` 由调用点提供。展开成已有函数表示时依次放置块实参与方法实参。

```csharp
let names = s.MapToList<Player, string>(
    s.FilterToList<Player>(players, [limit] p => p.Score >= limit),
    p => p.Name
);
```

扩展声明的完整实参序列固定为块参数在前、函数参数在后。点调用只写函数实参。v0.6.0 可以从签名足够的具名函数推导 U。[推导增强决策](../../decisions/0058-local-lambda-and-generic-inference.md)允许从已知输入的 Lambda 体推导 U，并在有意指定输出类型时保留显式写法。禁止因链尾的期望类型反向改选前面的调用目标。

点调用仍遵守[序列算法](data-processing.md)的契约。示例是两次物化。要提前停止，用 `Any`、`Find` 或 `VisitWhile`。要控制输出缓冲，用显式目标。调用顺序与计数有可观察差异时不能自动融合。对于 `ListView<T>` 形式，要求显式的有效视图，不借用即将失效的临时结果。

## 6. 管道作为独立的后续选择

```text
values |> seq.FilterToList(Keep) |> seq.MapToList<int, int>(Project)
```

若引入 `|>`，建议左结合，仅让左侧表达式作为右侧具名函数调用的第一个只读实参，支持模块限定名。先求左侧一次，再求后续实参。保留函数的静态身份。暂缓占位符、隐式柯里化、自动解包、自动传播和异步管道。优先级、带 `?` 的文法与链中临时值的清理需另行验收。示例仅表达翻译意图，管道并非实现方法链的先决条件。

v0.7.0 优先评审扩展方法及其限定形式。建议暂缓管道运算符、查询表达式、生成器和通用惰性链。保持 `|`、`||`、`>`、`=>`、`->` 的现有词法行为。

## 7. 一处目标，多处证据

- 在语法树保留每一步的源区间、导入选择和调用写法。名称阶段记录扩展声明及导入来源，依赖接收者类型的成员留到检查阶段。按[现有调用表](../../../selfhost/src/semantics/check/call.lite)记录唯一目标、接收者和实参来源、权限、错误、契约与实例。Lowering 使用已经选定的调用，不再解析名字。
- `definition`、`references`、`type --why`、`ownership`、`impact` 和 `rename` 应一致识别限定和点形式。区分扩展选择位置、直接调用、点调用及其他同名符号。扩展改名须同步复核导入和两种用法。应用前检查未编辑位置是否改绑。多目标未全部复核时不签发修改许可。
- 增量查询既依赖扩展声明、导入选择及接收者类型，也依赖原类型在这个名字上的候选集，包括此前不存在的成员。升级后增加方法、交换导入顺序、改变别名、出现新接口约束或替换文件，须与全新分析得出一致结果。
- 第一批验收使用 [MIR 合流](../../../selfhost/src/backend/mir_flow.lite) 的只读关系和实际诊断筛选，配合[回调顺序和借用对照](../../experiments/call-chains-v0.6.0.md)。检查一次求值、空序列、可选缺失、提前失败、临时值释放、无 GC 和类型实参来源。用旧版种子构建必要工具源码，候选语法先在用户测试工程中验证。

## 实现参考

- [C# 扩展查找和查询翻译](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/language-specification/expressions)与 [C# 14 扩展成员](https://learn.microsoft.com/en-us/dotnet/csharp/whats-new/csharp-14)。
- [Rust 方法查找](https://doc.rust-lang.org/reference/expressions/method-call-expr.html)和[显式消歧](https://doc.rust-lang.org/reference/expressions/call-expr.html)。
- [Go 方法声明](https://go.dev/ref/spec#Method_declarations)与[方法表达式](https://go.dev/ref/spec#Method_expressions)。
- [D 的统一调用](https://dlang.org/spec/function.html#pseudo-member)和 [F# 管道](https://learn.microsoft.com/en-us/dotnet/fsharp/language-reference/functions/)分别说明了两种不同的参数传递约定。

[标准库与迭代](data-processing.md) · [实验记录](../../experiments/call-chains-v0.6.0.md) · [文档索引](../../README.md)
