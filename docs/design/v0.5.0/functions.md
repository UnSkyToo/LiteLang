# v0.5.0 · 函数类型、Lambda 与闭包

**[决策 0037](../../decisions/0037-functions-and-borrowed-closures.md)已采纳。** 具体环境布局和优化策略待验证。沿用[类型身份](../../decisions/0033-type-identity-and-interning.md)、[局部推导](../../decisions/0034-local-type-inference.md)、[方法与实例](../../decisions/0035-members-and-instances.md)及[泛型接口](../../decisions/0036-generic-interfaces.md)。[前置实验](../../experiments/callbacks-v0.4.0.md)只验证现有工具链和手写等价结构。

## 从两处编译器代码出发

在 `src/sema/control.rs` 中，`match_statement` 和 `match_expr` 共用 `match_arms` 的穷尽性和分支检查。语句分支处理块，表达式分支还要读取外层的 `expected`。两者都要写入当前检查器。迁移到 LiteLang 时可以把检查器作为显式 `mut` 参数，把期望类型作为只读捕获。这样只有一个可写检查器入口。

另一个场景是 `selfhost/src/semantics/source/order.lite` 和 `selfhost/src/semantics/resolve/order.lite`。两份代码都要做稳定归并排序，分别比较文件名与声明位置。可以复用泛型排序算法，将比较规则作为回调。验收应保留对等键的原始次序、输出协议和临时存储成本。两处现有归并策略有差异，是否统一算法取决于实测。

## 需要独立表达的三件事

| 问题 | 已选写法 | 语义 |
| --- | --- | --- |
| 怎样调用 | `fn(int) -> bool` | 非空的无捕获函数值。可以绑定具体函数或无捕获 Lambda |
| 能否保存环境 | `borrow fn(int) -> bool` | 只在本次调用及受限转借期间使用。可接收普通函数或带只读借用环境的回调 |
| 能否修改捕获的状态 | `borrow mut fn(int) -> void` | 在上述期限内还能独占修改显式借用的外部状态，允许多次顺序调用 |

`borrow` 约束回调本身的存活期。`borrow mut fn` 中的 `mut` 约束对捕获环境的访问。括号里的 `mut` 或 `move` 只约束本次调用传入的参数。例如 `borrow fn(mut Checker, ExprId) -> TypeId` 可以修改显式传入的检查器，仍不能改写捕获环境。只读环境也可能调用 I/O，纯度和副作用单独分析。

**候选示例。** 只读回调统计满足条件的项。Lambda 的 `[limit]` 明示借用这个局部变量。

```csharp
int Count<T>(ListView<T> items, borrow fn(T) -> bool test) {
    var count = 0;
    foreach (let item in items) {
        if (test(item)) { count += 1; }
    }
    return count;
}

int Main() {
    let values = [10, 20, 22];
    let limit = 20;
    return Count(values[..], [limit] (x) => x >= limit);
}
```

期望返回 2。`T` 由 `values[..]` 决定，再将 `int` 作为 `x` 的期望类型。首版不从任意 Lambda 体倒推外层尚未确定的类型实参。若增加 `Map<T,U>`，且只有未标注的 Lambda 体能给出 `U`，先要求显式泛型实参或已知的完整函数签名，避免暗中扩大推导范围。

```csharp
void Each<T>(ListView<T> items, borrow mut fn(T) -> void visit) {
    foreach (let item in items) { visit(item); }
}

int Main() {
    let values = [1, 20, 22];
    let limit = 20;
    var total = 0;
    Each(values[..], [limit, mut total] (x) => {
        if (x >= limit) { total += x; }
    });
    return total;
}
```

期望返回 42。`total` 是外层 `var` 的实际存储，写入对调用者可见。省略 `mut` 时拒绝写入，省略捕获项时指出所用的外部声明。不能通过捕获给只读形参或 `let` 提权。

## 函数值与类型检查

- 建议先支持具体顶层函数、已显式实例化的泛型函数和无捕获 Lambda。可传参、局部绑定和返回无捕获函数值。暂缓绑定实例方法作为值、函数值的集合存储、普通泛型容器包装、可空回调、函数相等和哈希。需要借用接收者时先用显式 Lambda 表达。
- `let next: fn(int) -> int = x => x + 1;` 由标注确定参数类型。`let next = x => x + 1;` 缺少依据时报告需要的函数签名，不根据后续 `next(42)` 倒推。具名函数可以直接提供完整签名。参数数量、参数类型与模式、返回类型和 `throws` 参与匹配，参数名称不参与。函数值之间先精确匹配，调用时才使用已有普通实参转换。
- `fn(int) -> int throws ParseError` 显式描述回调的失败出口。调用方仍必须 `match`、传播或映射。Lambda 体中的 `return` 和 `?` 只从当前 Lambda 返回或传播。不能向外层循环或块表达式执行 `break`、`continue`、`yield`。不得自动吞掉回调失败或撤回已写入的状态。
- 对单参数 `x => expr` 和 `(a, b) => expr` 使用目标签名。块体采用普通函数体语义，非 `void` 路径显式 `return`。使用 `mut` 或 `move` 的形参也应在 Lambda 参数列表明示。`=>` 同时用于已有 `match`，`[name]` 也可能是列表，只有完整 Lambda 头后接 `=>` 才确认捕获列表。`->` 与减号、比较符需同步检查两端词法和事件协议。

## 捕获和逃逸

1. 建议捕获列表只列显式局部名或形参名。`[limit]` 只读借用，`[mut total]` 独占可写借用，无列表即不捕获。对顶层函数、类型名和模块限定名不建立捕获。首版暂缓隐式捕获 `this`、按字段自动拆分环境和嵌套捕获。
2. 有捕获的 Lambda 首版只允许直接传给借用回调形参。传入时建立借用，覆盖后续实参求值和整个被调函数，正常及错误退出后释放。被调函数可以同步调用零次、一次或多次，也可以转交给遵守同等限制的形参。禁止保存、返回、装入字段或延后执行。参数不逃逸不保证一定调用或只调用一次。
3. 视图仍需满足[来源限制](../v0.3.0/collections.md)。借用构建器期间禁止通过其他路径移交、换绑或冲突访问。视图、`<borrow T>` 和现有共享句柄限制不能通过构造闭包绕过。禁止默认把捕获变成复制、引用计数保活、隐式共享或追踪 GC。
4. 以后若需要持久回调，再讨论显式快照、所有权移交、消费式单次调用及可共享的闭包。届时以[缓冲区实验](../../experiments/queue-buffer.md)验证创建时保存的内容、执行时可用的数据、复制次数和资源清理。捕获方式和允许调用次数应分别设计。

## 自举与 AI 工具

- 复用 `TypeId` 驻留函数签名与回调约束，分开记录 Lambda 源码身份、捕获的 `SymbolId`、访问模式和每次建立的环境。两个 Lambda 即使签名一致，也有不同的代码来源。同一处 Lambda 的不同调用可以观察到不同的捕获值。
- 无捕获函数值可由代码地址表示，借用回调可以用代码入口和环境地址表示，或在目标已知时直接调用。实现策略与 ABI 待测量。要求借用环境本身无需在堆上分配，不给普通程序自动引入追踪 GC。函数体、参数和返回结果仍可能产生分配。比较重复实例、`.text` 体积和间接调用次数。
- `src/sema/calls.rs` 目前拒绝把局部变量作为函数调用。新增路径必须先解析当前局部绑定，检查它的函数签名和调用权限，失败不能回退到同名声明。接收者、环境和普通实参的检查不能重复求值。
- `lite context` 建议提供捕获来源、借用范围、调用位置、可达目标与副作用。`lite references/rename` 同时跟踪捕获列表和体内引用。回调的 I/O、GC 和失败路径随实际调用传播，区分只传递与实际调用。对未确定的函数目标标记分析缺口，`--no-gc` 不能将未知当作已证明无 GC。
- 手写验收应覆盖无捕获正例、类型不符、同名外层绑定、漏捕获、借用冲突、视图逃逸、回调错误早退、重复调用、反序比较器、带 GC 的实际目标等。要核对完整输出，不能只比较返回码和记录数量。

[泛型接口](interfaces.md) · [局部推导](inference.md) · [前置实验](../../experiments/callbacks-v0.4.0.md) · [文档索引](../../README.md)
