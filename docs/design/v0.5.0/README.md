# LiteLang v0.5.0 · 让编译器检查并解释自己的代码

**已批准并实现。** [Windows x64 实测](../../experiments/v0.5.0-windows-x64.md)提供复核入口。上一版为 [v0.4.0](../v0.4.0/README.md)，工程基线为 `main@dd9983c`。决策 0033–0040 和下列补充选择共同规定版本范围。[验收清单](acceptance.md)定义放行条件，前置实验只描述旧版表现。

## 交付标准

**用 LiteLang 编写独立的类型与所有权检查器，让它检查包括自己在内的四个自举目标。** AI 在错误程序中也能查到可靠的声明、推导依据、调用权限和失败路径。对每个检查结论都能追到源码或明确的内置规则。

| 路径 | 本版责任 | 怎样证明 |
| --- | --- | --- |
| LiteLang 的 `lexer.exe`、`parser.exe`、`resolver.exe` | 延续逐文件词法、语法和跨文件名称分析，覆盖新语法 | 保留旧版语料与原始位置，继续分阶段对照 |
| 新增 `checker.exe` | 从清单和源码直接完成声明、类型、接口、调用、捕获、所有权、控制流、实例与依赖分析 | 用 Rust 种子构建为 Windows x64 无追踪 GC 原生程序。移走开发工具后仍能检查整个自举工程，输出可对照的语义事实 |
| Rust 种子 `lite` | 先实现全部新规则和原生生成，继续承担默认检查、查询、重构、LLVM 与链接 | 与独立检查器分别读取同一批输入。正常、损坏和部分成功的结果均有手写期望 |
| AI 工具 | `type`、`ownership`、`explain`，增强 `context`、`impact`，统一 JSON v2，保留 v1 入口 | 复现泛型冲突、循环移交、并行修改和小预算查询。候选通过检查后另验真实行为 |

本版将[自举路线](../self-hosting.md)推进到独立语义检查。仍使用 Rust 生成可执行文件，完整编译器的无 Rust 重建、默认前端切换和后端迁移后续分别验收。

## 三个可以复核的结果

1. **检查自己。** 在固定的 v0.4.0 三目标工程上，名称阶段延后的 2,407 处使用应分别得到正确的声明或内置操作。随后给 `resolver` 入口末尾加一个不被调用、返回类型错误的函数，保留原有位置的可靠结论，同时报告 `E0104` 并拒绝错误目标构建。新四目标工程重新计数，禁止沿用旧总数。
2. **解释一次错误。** 在旧样本中把 `inputs.Add(arg)` 改成 `inputs.Add(true)`。4 KiB 的查询预算内应能知道 `inputs` 是 `ListBuilder<string>`、哪里推导出 `string`、实际实参是 `bool`、转换为什么失败、还有哪些范围未分析完。v0.4.0 的相应 `context` 实测从 714 字节扩大到 167,820 字节，详见[体积实验](../../experiments/type-queries-v0.4.0.md)。
3. **验证一次修改。** 对 `Pick(b'A', 66)`，两种改法都能返回 65，但分别选择 `Pick<int>` 和 `Pick<byte>`。应列明两个实参各自提供的证据和候选差异，不自动决定数据类型。对循环移交还需指出上一轮、回边和本轮使用，不能通过丢掉一次迭代消除错误。

## 一个贯穿语言、原生、查询与自举的验收程序

以下为 v0.5.0 验收样例。它把通用的批量处理方法、带参数的接口和只读捕获用在同一次调用中。以 `main.lite`、UTF-8、无 BOM、LF、含末尾换行固定为测试输入。

```csharp
interface Sink<T> {
    mut void Report(T item);
}

mutable type Total : Sink<int> {
    mut int Sum;

    pub mut void Report(int item) {
        this.Sum += item;
    }
}

type Batch<T> {
    List<T> Items;

    void ReportTo<borrow S>(mut S sink, borrow fn(T) -> bool include)
        where S : Sink<T>
    {
        foreach (let item in this.Items) {
            if (include(item)) {
                sink.Report(item);
            }
        }
    }
}

int Main() {
    let values: List<int> = [1, 20, 22];
    let limit = 20;
    let batch = Batch<int>(values);
    var total = Total(0);
    batch.ReportTo(mut total, [limit] (x) => x >= limit);
    return total.Sum;
}
```

期望用 `--no-gc` 构建并返回 **42**。列表保存 1、20、22，只有 20 和 22 参与累加。查看调用点应能分别还原 `T = int`、`S = Total`、`Sink<int>.Report` 和 `Total.Report`，并说明 `limit` 为只读捕获、`total` 在调用期间独占可写。创建列表允许分配，借用闭包环境不应为自身申请堆存储。

| 只改一处 | 期望结果 |
| --- | --- |
| `var total` 改为 `let total` | 拒绝可写借用，关联调用点和只读声明，仍可解释所需的 `Sink<int>` |
| 删除 `[limit]`，保留体内使用 | 拒绝未声明的捕获，定位外部绑定，不自动添加捕获 |
| 把谓词改为 `x > limit` | 仍能编译，结果改为 22。行为测试须暴露差异 |
| 改用只实现 `Sink<string>` 的接收者 | 给出所需及实际接口实参，不猜测字符串转换 |

[旧版对照与迁移](migration.md)保留可运行的 v0.4.0 写法。它只为结果和权限提供基线，不能代替新语法的端到端验证。

## 设计地图

| 主题 | 已选方向 | 评审依据 |
| --- | --- | --- |
| 类型身份 | 名义身份、`TypeId` 和 `TypeArgsId`、按快照驻留 | [0033](../../decisions/0033-type-identity-and-interning.md) · [类型池](type-identity.md) |
| 推导与转换 | 局部双向推导、泛型精确匹配、`let/var name: Type`、转换白名单 | [0034](../../decisions/0034-local-type-inference.md) · [推导](inference.md) |
| 成员与实例 | 简洁接收者、保留多契约来源、独立方法泛型、按需单态化 | [0035](../../decisions/0035-members-and-instances.md) · [成员](members.md) |
| 泛型接口 | 显式实现、每个接收者对同一接口定义只有一组实参、小接口组合、约束负责验证 | [0036](../../decisions/0036-generic-interfaces.md) · [接口](interfaces.md) |
| 函数与闭包 | `fn`、`=>`、显式捕获、`borrow fn` 和 `borrow mut fn`，借用闭包不逃逸 | [0037](../../decisions/0037-functions-and-borrowed-closures.md) · [函数](functions.md) |
| 检查器 | 不可变 AST、按 `BodyId` 保存独立事实、按需生成 Typed IR 和轻量控制流图 | [0038](../../decisions/0038-body-type-facts-and-ir.md) · [语义与 IR](typed-ir.md) |
| 资源安全 | 整体移交、字段借用、循环合流、受限两阶段借用、按退出边清理 | [0039](../../decisions/0039-ownership-and-flow.md) · [所有权](ownership-flow.md) |
| AI 工具 | 语义依据、快照绑定的诊断引用、按预算分页、候选影响和写入保护 | [0040](../../decisions/0040-type-queries-and-diagnostics.md) · [类型查询与解释](type-queries.md) |

## 已采纳的补充选择

| 主题 | 决定 |
| --- | --- |
| 产品边界 | 新增 `cmd.checker` 和测试专用 `checker-reference.exe`。独立检查器直接复用 LiteLang 模块。默认 CLI 复用 Rust 种子的分析结果。测试逐项比对两端的语义结论。详见[检查器与对照协议](checker.md) |
| 推导与函数值细节 | 支持有明确依据的 `None` 对称比较和结果补全。`fn` 在函数类型位置生效。普通无捕获函数可传递、局部绑定和返回。捕获列表首版只支持直接传给借用参数，具体范围见[语言整合规则](language.md) |
| 兼容与协议 | 保留词法事件 v1 的框架、名称事件 v1 的阶段边界，解析事件升至 v3，检查事件从 v1 开始。新语义命令默认 JSON v2，旧命令保留默认 v1，显式选择 v2。见[迁移与命令](migration.md) |
| 证据与预算 | 以 `inputs.Add(true)` 的 4 KiB 首屏为验收目标。诊断和受阻详情可续查，不能漏报覆盖缺口。八组独立 AI 任务先看行为，再比代价 |
| 发布验证 | 保留现有 Windows x64 工具链和全部旧包。产出新版开发包、八程序样例包、计量与逐项记录。Git 提交、标签与推送另行安排 |

## 工程顺序

`M0` 固定基线与手写期望 → `M1` 两端语法与名称 → `M2` 类型、约束与部分结果 → `M3` 控制流和原生种子 → `M4` 独立检查器与 `M5` 查询、修复、AI 实验并行合验 → `M6` 干净构建和交付。

先跑通一个可解释的 `Box<byte>.Get()`，再集成上面的批量处理样例，最后验证整个工程。详细职责与依赖见[实施计划](implementation.md)，通过条件见[验收清单](acceptance.md)。

**暂缓**　动态接口值、接口方法独立泛型、返回借用、拥有式或异步闭包、字段部分移动、自定义析构与 `defer`、用户函数重载、自定义隐式转换、完整 SSA 优化器、持久增量数据库、常驻服务、LSP/MCP 和编译器内置 AI 模型。现有 `Shared<T>` 继续按需启用追踪 GC。

[文档索引](../../README.md) · [上一版验收](../../experiments/v0.4.0-windows-x64.md)
