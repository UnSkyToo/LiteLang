# Lambda 输出、部分类型实参与目标类型

**[决策 0058](../../decisions/0058-local-lambda-and-generic-inference.md)已选定七项方向，尚未实施。** 延续[扩展调用与逐段绑定](../../decisions/0057-explicit-extension-calls.md)。现行基线为[局部双向推导](../../decisions/0034-local-type-inference.md)和[借用闭包](../../decisions/0037-functions-and-borrowed-closures.md)。[旧版实验](../../experiments/lambda-inference-v0.6.0.md)给出 24 组输入、运行记录和兼容性反例。

## 1. 已知 Lambda 输入时，从输出补齐泛型

```csharp
U Apply<T, U>(T x, borrow fn(T) -> U f) {
    return f(x);
}

int Main() {
    return Apply(b'*', x => x.ToInt());
}
```

建议允许此例。先选中唯一的 Apply 声明。由首个实参得到 T = byte，于是 Lambda 的参数 x 已经有类型。`x.ToInt()` 可以独立绑定并得到 int，所以 U = int。最后用完整的 `borrow fn(byte) -> int` 检查 Lambda 和调用。给定相同条件的具名函数和 Lambda 应选中同一泛型实例，但捕获、借用和间接入口仍须分别记录。

首批只从输入类型、参数模式和错误契约已确定的回调取输出依据。未知输入不能靠猜成员所属类型解决。若 U 已由显式实参或其他确定输入固定，就按该目标签名检查回调，不重新选择 U。只替换正在求解的形参，不能覆盖所属类型和外层泛型的同名形参。

## 2. 表达式体和块体共享已有结果合并规则

表达式体使用表达式结果。块体收集当前 Lambda 的可达正常返回，检查每条正常路径。`yield` 只参与最近的结果块，嵌套 Lambda 的 return 归自身。不可达代码仍须检查，不能作为补齐类型的依据。可恢复失败、传播和致命退出不提供普通返回值。

| 未固定输出时的依据 | 候选结论 |
| --- | --- |
| 只有 `x`，x 为 byte | byte。外层使用点若需要 int，再记录提升 |
| 同一 Lambda 的可达返回分别为 byte 与 int | 按已有分支合并得到 int，记录各分支转换 |
| `Some(42)` 与 `None`，或 `[42]` 与 `[]` | 分别得到 `int?` 或 `List<int>`，两种分支顺序一致 |
| 只有 `None`、只有 `[]`、仅抛出错误 | 缺少结果依据，需要明确输出契约 |
| `42` 与 `None`、int 与 string | 报冲突，不自动包装、不取任意公共类型 |
| 有正常路径没有给值 | 仍报缺少返回，不能用默认值修补 |

普通类型形参不能实例化为 void。已知 void 回调按原返回规则检查。单个表达式内部的分支合并，与不同实参分别为同一泛型形参提供独立证据，是两条规则。`Pick(b'*', 66)` 仍冲突，`Pick<int>(b'*', 66)` 合法。多个待推导回调独立提供不同输出时也不能靠先后次序决定类型。

## 3. 部分泛型实参使用显式占位

建议只允许在函数或方法调用的直接类型实参位置使用 `_`。给出列表时槽数须完整。显式位置固定，其余位置依照同一套局部证据求解。不提供前缀省略、命名类型实参、嵌套类型洞或公开声明中的未定类型。

```text
Apply(b'*', x => x.ToInt())               省略整组
Apply<byte, int>(b'*', x => x)            写全
Apply<_, int>(b'*', x => x)               固定 U，推导 T
Apply<byte, _>(b'*', x => x.ToInt())      固定 T，推导 U
Apply<int>(b'*', x => x)                  仍拒绝，缺少一个槽
Empty<_>()                                仍缺 T 的独立依据
```

**兼容性代价。** 旧 Rust 种子曾接受 `type _` 和名为 `_` 的类型形参，独立 checker 与 native 已经拒绝。若采纳此语法，需明确将单独的 `_` 排除在类型声明名与类型形参名之外。先扫描并报告原有声明与使用，要求显式改名。不得在同一作用域按有没有找到旧类型来切换含义。已有的模式、解构忽略和带下划线的普通名称继续保留。新语法进入用户测试时，上一版种子必须直接读取的编译器源码仍使用旧语法。

## 4. 目标类型可以补表达式，不能独自决定普通泛型实例

延续[语言整合规则](../v0.5.0/language.md)。已确定的参数、局部标注、返回位置及分支可以上下文检查 `None`、`[]`、集合元素和 Lambda。目标函数签名可以给 Lambda 提供输入与输出。普通调用自身仍要有实参、接收者、显式实参或本轮新增的 Lambda 输出依据。

- `let f: fn(byte) -> int = x => x.ToInt();` 合法。`let f = x => x.ToInt();` 仍缺少输入，不根据后面的 `f(b'*')` 倒推。
- `let xs: List<int> = [];` 合法。`let xs: List<int> = Empty();` 仍需写 `Empty<int>()`。单凭返回目标、实现者列表或后续调用不选择实例。
- `let n: int = Apply(b'*', x => x);` 建议得到 `Apply<byte, byte>`，在外层提升。`Apply<_, int>(b'*', x => x)` 取得 `Apply<byte, int>`，在 Lambda 内部提升。已有的具名函数值不能通过数值提升改变其签名。
- `let xs: List<int> = Map([b'*'], x => x);` 应先得到 `List<byte>`，再报告已有容器不兼容。显式 `Map<_, int>` 可以让 Lambda 的每次返回按 int 检查。禁止为满足赋值目标偷偷重选实例或插入集合转换。

## 5. 允许本次调用内的有限依赖，链式调用逐段完成

```text
Then<T,U,V>(T x, borrow fn(T) -> U first, borrow fn(U) -> V second) -> V
Then(b'*', x => x.ToInt(), n => n > 0)
T = byte → U = int → V = bool
```

先检查调用声明与形参数量，固定接收者、扩展块参数与显式类型实参。收集普通输入及具名函数签名的独立证据。将已知全部输入的 Lambda 放入待处理队列。对仍待推导的输出收集独立依据，按精确规则核对，不能把先遍历到的回调当作其他回调的显式目标。输出与形参模式有已知结构时只做精确分解。依赖新增确定信息时继续，无法推进就报告缺失或循环。没有候选枚举与试错回溯。最后统一检查约束、转换、返回完整性、所有权和错误契约。

保留实参从左到右的运行顺序，推导顺序可以不同。重复试探不提交借用、捕获、移交、调用边、实例或诊断。分析缓存至少区分正文、Lambda、当前代入和已知目标签名，受阻结果不能遮住补全后的有效结果。参考[现有泛型调用](../../../selfhost/src/semantics/check/call_generic.lite)和[调用检查](../../../selfhost/src/semantics/check/call.lite)。对嵌套调用记录重复求解次数，并设深度和总工作量限制。

对 `players.MapToList(p => p.Name)`，块参数来自接收者，方法参数来自已解析的 Name 成员。限定形式与点形式使用同一套替换。禁止靠链尾重新选择之前的扩展方法、接口目标或结果类型。

## 6. AI 可以省略哪些信息

函数体内的已确定类型、类型实参和允许的无损转换可由编译器给出依据。公开声明、命名函数的参数与返回、可写和移交模式、借用回调类别、捕获列表以及可恢复错误契约继续明确。不要推断隐式复制、延长借用、可写权限、堆分配策略或增加 GC 依赖来修复类型错误。

控制复杂嵌套时，工具可以建议给关键中间值或回调加标注。是否需要标注取决于信息能否完整确定，不给 AI 单独设置更宽松的语言规则。

## 7. 让推导过程可定位、可重放

建议在 `lite type --why` 和 `context --intent fix` 中列出每个类型参数的声明、来源、实际类型、期望类型、转换位置、失败依据和缺口。优先返回最小冲突集合，按预算展开。对 `Apply(42, x => x.Missing())` 保留 T = int，报告 Missing 处的成员错误，U 标记为受阻。只抑制已证明由同一缺口派生的噪声。不得掩盖独立的参数、权限或捕获错误。

回归以[24 个现有输入](../../experiments/lambda-inference-v0.6.0.md)为起点。增加同一泛型正文的不同具体实例、交换独立实参、多个 Lambda 提供相反证据、嵌套早退、缺少捕获与循环依赖。在自举项目的 `merge.Sort` 三个调用点复查已有的具名比较器和可写参数。验证从头分析、增量分析与 v2 查询在实例、转换、调用边和错误定位上相符。给工具的修复候选需要明确前后实例变化，不能用退出码相同证明语义等价。

## 参考

- C# 的[泛型方法推导](https://learn.microsoft.com/en-us/dotnet/csharp/programming-guide/generics/generic-methods)、[输出类型推导](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/language-specification/expressions#12638-output-type-inferences)与 [Lambda 自然类型](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/operators/lambda-expressions)。
- Rust 的[推导变量](https://rustc-dev-guide.rust-lang.org/type-inference.html)、[占位类型](https://doc.rust-lang.org/reference/types/inferred.html)和 [Iterator.collect](https://doc.rust-lang.org/std/iter/trait.Iterator.html#method.collect)。
- Go 的[实例化](https://go.dev/ref/spec#Instantiations)、[类型推导](https://go.dev/ref/spec#Type_inference)和[函数字面量](https://go.dev/ref/spec#Function_literals)。

[调用语法](call-syntax.md) · [文档索引](../../README.md)
