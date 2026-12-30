# 编译器核心、工作区、会话与公共 API

**[决策 0053](../../decisions/0053-compiler-core-and-views.md)已选定六项方向。** [实施范围](scope.md)以决策 0078 为准，文中的候选 API 和后续设想另行验证。 [决策 0052](../../decisions/0052-bootstrap-handoff-and-default.md)确定了两个入口与整套工具链切换。名称和接口仍为候选。[前置实验](../../experiments/compiler-core-v0.6.0.md)包括真实依赖、查询与一次小型原型。

## 1. 模块按依赖拆分

建议用一个问题判断模块边界。**修改这个文件时，哪些入口确实应当重新检查和构建？** 用目录模块表达真实依赖，保留独立工具作为测试和恢复入口。

```text
cmd.lite    → 工作区、查询、修改、构建调度、单目标驱动
cmd.native  → 单目标驱动、MIR 查看与验证
cmd.checker → 项目加载、分析、类型事件输出
查询与修改   → 语义视图、项目快照
原生生成     → 已检查目标、实例、MIR、布局和 ABI → LLVM 文本
```

编译器核心提供输入、语义和阶段产物等小接口。语言服务与原生生成都依赖这些接口。基础分析层不导入 LLVM、链接驱动、发布、CLI 或修改器。关联一个 `BodyId` 所需的基础控制流可留在公共层，具体布局、根展开和 LLVM 发射只在相应请求中加载。防止两个模块通过复用彼此的私有状态形成导入环。

v0.6.0 的 [checker 入口](../../../selfhost/src/cmd/checker/main.lite)导入 `semantics.check`，而 [LLVM 比较发射](../../../selfhost/src/backend/mir_emit_ops.lite)曾在同一个目录模块。v0.7.0 将 MIR 和发射代码移到 `backend`，通过受控接口读取检查结果。不要直接把所有 `World` 字段改成 `pub`。首个放行反例是只破坏 LLVM 发射模块时，checker 和 resolver 仍然可构建，生成器与要求全目标成功的工程报告失败。改动公共类型契约时，受影响的消费者仍应被检查。

## 2. Compiler Core 接受显式输入并返回有类型的结果

[现有 Analyze](../../../selfhost/src/semantics/check/driver.lite)负责声明、正文、控制流与实例。现有 [Generate](../../../selfhost/src/backend/mir_pipeline.lite)自己调用 Analyze，且结果包含若干文本字段。逐步拆出以下接口。箭头表示数据依赖，未规定具体语法。

```text
FrozenInputs + SemanticOptions + TargetSelection
    → Analyze → Analysis + Diagnostics + Coverage
    → 选中一个目标并验证全部前提 → CheckedTarget
CheckedTarget + LoweringOptions → VerifiedMir
VerifiedMir + Layout + FnAbi + EmitOptions → ModuleOutput
```

允许独立语言模块生成 LLVM 文本。文件操作、调用工具、链接和发布在宿主层。通过受控输入或输出接口支持内存与流式写出。避免让分析函数解释命令行、直接打印诊断或主动查找 SDK。`CheckedTarget` 和 `VerifiedMir` 由验证方受控构造。部分结果、跨目标对象、被截断的必要分析和旧 JSON 都不能代替它们。源码错误保留分析结果，读取输入失败、取消和内部不变量失败分别报告。

## 3. Workspace 管理变化，快照固定可见输入

把 [SourceProvider](../../../selfhost/src/semantics/source/source.lite) 和[内存输入](../../../selfhost/src/semantics/source/memory.lite)作为接入点。工作区掌握清单、目录成员、未找到的依赖、逻辑路径、物理身份、标准库和内存覆盖。单文件使用同一输入契约，无需清单。对于缺失、空文件、无效编码和删除分别保留证据。

一次冻结得到一份不可变快照。在 A 上试改文件只产生候选 B，真实工作区和仍被读者使用的 A 均不变。新快照可共享已证明相同的原始内容和语法树。不能仅以文件时间、内容相同或文件夹未变沿用位置、授权与目标覆盖。发现目标、加载和发布之间发生变化时重新确认。

区分源快照、所选目标与分析选项、实际工具链身份、一次内存分析的所有者。输入相同且内容可复用时，跨进程只允许重新解析有依据的外部引用，不直接沿用表下标。保留现有[修改保护](../v0.4.0/context.md)。同版本不同编译器、并行修改或不完整覆盖都可能要求重新出具方案。

## 4. 编译会话明确拥有资源

| 对象 | 提供的保证 | 生命周期 |
| --- | --- | --- |
| Workspace | 可观察和装载多个工程状态 | 宿主决定，命令行可只开一次 |
| Snapshot | 这一份输入的确切内容和成员关系 | 最后一位使用者释放为止 |
| CompilationSession | 本次分析使用的工具、选项、预算、取消状态、临时表和缓存 | 一次请求或一批相关只读问题 |
| Compilation | 单个目标在指定输入与策略下的逻辑结论 | 对外只读，内部可按需计算 |
| SemanticModel | 对文件、正文、位置及实例的受限查询视图 | 在所属分析有效时使用 |

一份快照可以覆盖多个入口，单目标分析保留独立的实例、效果、GC 结论和生成资格。工程查询按目标合并同源同义事实并保留覆盖，避免复制五份完整分析。项目分析与独立目标的底层表可以共享，逻辑视图不要求复制整份 `World`。

用 [World](../../../selfhost/src/semantics/check/model.lite) 的现有独占所有者、模块私有字段、只读参数、短期回调和有界结果起步。先用在所属编译对象上查询的方式实现 SemanticModel，避免存放会逃逸的借用。只要持有者存活，可以反复问多个问题。跨会话引用必须拒绝。当前 `ast.Session` 管理语法树身份，不能独自承担整个编译会话的责任。

v0.7.0 先做单请求内分阶段复用。测量源码读取、语法树和正文构建次数、缓存命中、保留内存、取消和清理。退出一个进程后不承诺内存复用。跨次构建沿用已有的[动作与产物缓存](../v0.6.0/build.md)。持久查询数据库和常驻服务在测量后另议。

## 5. 一个语义模型提供多类查询

延续[按正文记录事实](../../decisions/0038-body-type-facts-and-ir.md)与[按需解释](../../decisions/0040-type-queries-and-diagnostics.md)。底层保留专用表，统一回答声明、类型、转换、调用、权限、清理、诊断、依赖及 MIR 来源。将源码位置解析成带所属关系的引用，再查询相关事实。同一泛型正文可对应多个实例，不能用文件加偏移表示唯一执行目标。

```text
定位       命中了什么，存在歧义吗
事实       known / error / blocked / unchecked，附规则和来源
覆盖       哪些目标、正文或实例已检查，缺了什么
展示       本次返回了多少，是否有后续页
```

旧引用身份不匹配是请求失效，区别于合法查询没有结果。报错后保留独立事实，只有依赖失败的结论受阻。沿用原始 UTF-8 半开区间，不能从行号重新猜偏移。例子见[三份 Box 源码](../../experiments/compiler-core-v0.6.0.md)。A 与 B 的 `Get` 都有依据，C 应撤销绑定。B 的可查询事实不能授权完整生成或改写。

## 6. 先开放小型源码 API 与版本化外部协议

建议提供首批进程内操作，命名只演示意图。先在自举源码和独立外部测试项目中使用。公共查询返回只读值、带检查的引用或有界结果，宿主可决定怎样展示。跨版本兼容边界放在公开接口和协议上。首版不承诺编译器内部结构布局、插件 ABI、任意 AST 修改或加载第三方插件。

```text
Open / WithChanges / Analyze
Locate / GetDefinition / GetTypeInfo / GetCallInfo
GetOwnership / GetDiagnostics / Explain
PlanRename / CheckCandidate
RequireCheckedTarget / Lower / Emit
```

`lite api` 仍用于查询程序的公开声明。进程内编译器 API 面向工具开发者。CLI 及未来编辑器适配器共享实现。旧命令继续兼容 JSON v1，新查询沿用 v2 的诊断引用、覆盖和预算。建议增加同一快照上的只读批量查询，先打开一次工程，按各问题分别给出状态。读操作不能隐式写源码、执行程序或选择另一工具链。候选变更的验证和正式应用仍分开授权。

## 先验证什么

1. 把现有的 `Box<byte>.Get()`、[泛型接口与捕获](../../../examples/batch.lite) 和 `scanner.Next` 变成三个 API 调用方。对照库调用与 CLI，单次批量查询不能重复装载相同源码、重做同一目标的相同正文检查。
2. 改坏无关函数，再改坏接收者。检查原声明、实际类型、期望类型、转换和受阻原因。用 4 KiB 首屏查同一处，执行验证另计。重复问答、取消和跨所有者查询不能留下失效结果。
3. 调整目录依赖后重新测各目标输入数和构建成本。只读查询不得启动 LLVM。构建必须验证完整目标和资源责任。用同一文件的多个实例、不同目标和切换工具链后的修改预览检查错误合并。
4. 用上一版种子构建两个入口和外部样例，验证 `--no-gc` 兼容。先有可测的收益，再扩大缓存和公开接口范围。

## 实现参考

- Roslyn 的 [Workspace](https://learn.microsoft.com/en-us/dotnet/csharp/roslyn-sdk/work-with-workspace)、[Compilation](https://learn.microsoft.com/en-us/dotnet/api/microsoft.codeanalysis.compilation) 和 [SemanticModel](https://learn.microsoft.com/en-us/dotnet/api/microsoft.codeanalysis.semanticmodel)。
- rustc 的[驱动与接口](https://rustc-dev-guide.rust-lang.org/rustc-driver/intro.html)、[按需查询](https://rustc-dev-guide.rust-lang.org/query.html)及 [rust-analyzer 的独立分析架构](https://rust-analyzer.github.io/book/contributing/architecture.html)。
- Go 的 [go/packages](https://pkg.go.dev/golang.org/x/tools/go/packages)、[go/types.Info](https://pkg.go.dev/go/types#Info)、[编译器内部表示](https://go.dev/src/cmd/compile/README)及 [gopls 快照](https://github.com/golang/tools/blob/master/gopls/internal/cache/snapshot.go)。

[自举设计](bootstrap.md) · [前置实验](../../experiments/compiler-core-v0.6.0.md) · [文档索引](../../README.md)
