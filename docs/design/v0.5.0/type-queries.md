# v0.5.0 · AI 类型查询、解释和诊断

**[决策 0040](../../decisions/0040-type-queries-and-diagnostics.md)已采纳。** 复用[统一查询](../../decisions/0027-semantic-queries.md)、[修改计划](../../decisions/0028-context-impact-and-changes.md)、[按正文保存的语义事实](../../decisions/0038-body-type-facts-and-ir.md)和[所有权分析](../../decisions/0039-ownership-and-flow.md)。[v0.4.0 前置实验](../../experiments/type-queries-v0.4.0.md)记录真实的输入、返回大小、诊断与修改结果。以下具体选项、字段和预算门槛见[版本范围](README.md)。

## 从一次错误调用出发

把自举工程里 `inputs.Add(arg)` 的实参换成 `true`。对 `true` 的查询应保留这些可以分别验证的事实。

| 事实 | 证据 |
| --- | --- |
| 实际类型是 `bool` | 实参 `true` 的原始字节区间 [584,588) |
| 接收者是 `ListBuilder<string>` | `inputs` 初始化式 [328,349) |
| 声明要求元素类型 `T` | 内置 `ListBuilder<T>.Add(T)` 的形参 0 |
| 在这次调用中要求 `string` | 接收者的 `T = string`，代入形参 |
| 没有允许的转换 | `bool → string` 不在白名单。不存在转换后的合法值 |
| 调用不合法 | `E0104`。保留有依据的声明和实参事实，不生成可执行调用 |

当前源文件为 `src/cmd/resolver/main.lite`，路径相对于 `selfhost/lite.toml` 所在目录。原来的 `arg` 可以作为候选线索，但编译器无法单凭类型决定用户想追加哪个字符串。

## 一份分析结果，几个短入口

| 候选入口 | 回答的问题 |
| --- | --- |
| `lite type` | 这个位置是什么类型，实际发生了什么转换 |
| `lite type --why` | 结论从哪些声明、实参、类型替换、约束或合流规则得到 |
| `lite ownership` | 这个程序点能否读取、修改或移交，哪条借用或控制流路径限制了访问 |
| `lite explain E1002` | 这个通用规则是什么意思，展示最小正反例和可能代价，不读取项目 |
| `lite explain main.lite --diagnostic <ref>` | 当前快照中这次失败的根因、相关位置和可选处理方向 |
| `lite context --intent fix` | 围绕指定诊断组合必要签名、调用者、类型依据和相关片段，按预算展开 |

沿用 `--project`、目标选择、`--file`、`--offset`、`--json`、`--max-bytes` 及 `--cursor`。普通查询不运行被检查程序、不写盘、不要求安装 LLVM 或连接模型。`resolve` 继续解释名称查找，`impact --patch` 负责内存候选对比，`fix` 保留原有自动规则和应用资格。

```powershell
lite type --project selfhost/lite.toml --all-targets --no-gc --file src/cmd/resolver/main.lite --offset 584 --why --max-bytes 4096 --json
lite type main.lite --span 94..108 --why --json
lite ownership main.lite --offset 163 --json
lite explain E1002
```

以上命令分别使用错误调用、[泛型冲突](../../experiments/type-queries-v0.4.0.md)与[循环反例](../../experiments/ownership-flow-v0.4.0.md)的输入。用户可以查询正确代码的类型依据，无需先制造错误。

### 选中什么

- `--offset` 使用原始 UTF-8 字节偏移。优先选真正命中的标识符、字面量或运算符。点击成员名时给出声明身份及所属调用，点击实参时给出实参类型和该位置的要求。不得在空白或注释中就近吸附。
- 新增候选 `--span start..end` 精确指定表达式，区间左闭右开，不切开 Unicode 标量。若需要从子表达式跳到外层调用，返回父表达式的真实区间。遇到多个合法解释，明确列出角色和可重查位置。
- 泛型声明、具体替换、接口契约与实际调用边分开。多目标或多实例的结果若不同，按目标及实例分别列出。签名相同的闭包仍须保留各自的捕获位置。
- 已知的表达式类型、语义是否合法、请求范围是否完整、本页是否截断分别返回。`known`、`error`、`blocked`、`unchecked` 属于具体事实。`resolution` 表示是否选中目标，`coverage` 表示分析覆盖，`page` 表示展示量。不能从局部已知的类型推出整个目标检查通过。

### 解释依据

建议为每个类型检查结果保存可追溯的来源。默认只返回结论，`--why` 展开最短的必要证据，引用已有语义记录，不保存每次内部试探。每一步包含稳定规则名、相关源码或内置接口、输入事实和结论。共同依赖只展开一次，递归和循环通过带标签的引用或回边表达。文本与 JSON 渲染相同的证据。

以下为 `inputs.Add(true)` 的候选响应节选，省略快照、目标、分页与文件名。`expected` 是当前位置真实的形参要求，`converted` 仅在存在合法结果时提供。

```json
{
  "selected": { "start": 584, "end": 588, "role": "argument" },
  "actual": { "status": "known", "type": "bool" },
  "expected": { "status": "known", "type": "string" },
  "conversion": { "status": "error", "reason": "no_implicit_conversion" },
  "call": { "member": "ListBuilder<string>.Add", "valid": false },
  "evidence": [
    { "rule": "initializer", "start": 328, "end": 349, "type": "ListBuilder<string>" },
    { "rule": "receiver_substitution", "parameter": "T", "type": "string" },
    { "rule": "parameter_type", "index": 0, "type": "string" }
  ],
  "diagnostic": { "code": "E0104", "reason": "argument_type_mismatch" }
}
```

对 `Box<byte>.Get()` 另测合法的 `byte → int` 提升。`None` 和 `[]` 是从上下文取得类型，不能虚构一个原始具体类型或数值转换。未调用的泛型体只能给出符号形参和已证明的约束，不能猜测具体实现。

## 诊断与修复边界

1. **规则与实例。** `code` 表示通用规则，`reason` 表示这次具体原因。旧的数字 `id` 只用于当前结果排序。新增 `diagnostic_ref`，绑定工具与协议版本、输入快照、分析选项、选择范围和诊断身份。独立进程复核后才能继续查询。旧引用或游标失效时明确返回过期，禁止自动转到同序号或同文本的其他错误。
2. **保留冲突双方。** `E1002` 的“推导证据冲突”和“缺少证据”应有不同原因。前者列出泛型形参声明和每个实参的推导位置，不将第一项推导误报为预先声明的要求。后者指出缺少哪个形参及可显式指定的位置。`E1501/E1502` 沿字段或接口实参给出未满足原因。
3. **保留局部可靠性。** 对错误调用分别记录候选签名、确认程度和失败原因。`E0204` 给出访问路径、借用阶段与结束点。`E0205` 可以报告“上一轮移交 → 循环回边 → 本轮使用”。依赖失败只引用根因，不生成一串猜测性误报。独立错误各自保留。
4. **建议与写入分开。** 沿用 `automatic / suggested / requires_context` 及空修复列表。表达形式、是否可机械应用、是否仍需选择业务含义、是否经过候选复查和是否验证运行行为是不同信息。改变 `move`、`mut`、复制、GC、错误出口、类型实例或输入数据的改法不能仅凭编译通过自动采用。
5. **比较候选。** `impact --patch` 在内存中应用带基准的 `ChangeSet`。独立报告前后检查状态、是否消除目标诊断、新增诊断、可确认的类型与契约变化、无法比较的部分和待复测行为。不能把失败基线缺失的类型信息当成空集。现有 `fix --apply` 与 `rename --apply` 继续执行各自的完整复验。

## 预算与兼容性

- 采用统一 JSON v2 并保留 v1 入口。建议旧命令先保留 v1 默认行为，可用 `--json-version 2` 选择新版。新查询使用同一套 v2 语义对象。单文件与项目检查均须返回可核验的快照和诊断引用。语法、名称及独立类型检查器的对照事件各自版本化。
- 首页面向当前问题，优先保留目标、核心结论、直接根因、关键来源位置及范围状态。`coverage.blocked`、关联诊断和证据详情都可以分页。按原因与目标汇总总数、已展示数和省略数，若计数未知则明确标明。不能把所有受阻项无条件塞进每一页。
- 完整快照指纹始终覆盖全部依赖，只按需携带本页引用的文件指纹。不同明细续页绑定原查询、选项、快照和排序位置。按最终 UTF-8 编码字节计预算。必要状态或单项仍放不下时返回最小所需预算，禁止拆碎 JSON 或默默隐藏缺口。
- 兼容旧退出约定。源码错误或所需事实不完整时仍可在退出 1 的结果中读取已知事实。参数、输入输出、陈旧快照等工具失败退出 2。限制展示或用户只读取一页不能改变完整性、检查结论和写入权限。

## 验收建议

- 同一用例从 Rust 种子、独立 LiteLang 类型检查器与 CLI 分别取得规范事实，比较位置、结论、证据关系和受阻原因。对内置操作与隐式转换保留人工期望，不逐字比较自然语言消息或内部编号。
- 在固定的 `inputs.Add(true)` 反例中，目标为 4 KiB 内可见实际类型、形参要求、接收者来源、主诊断及覆盖摘要。16 KiB 请求不应因其他文件的延后位置而只得到工具错误。缺口明细可以续查，字节数需要在实际实现后重新测量。
- 交换 `Pick` 的实参、在不改变位置的情况下添加无关错误、替换等长导入，分别验证冲突的对称性和旧诊断拒用。对同一源码运行两个目标，单独核对各自的覆盖和实例。
- 复用 `b.Add(b.Count)`、显式可写实参冲突、闭包逃逸、错误早退、`--no-gc` 未确定回调等真实任务。比较只给 `check` 和补充按需解释的独立 AI 试验，记录首次正确率、查询次数、读取字节数、额外源码读取和原生行为。实测见[八组 AI 实验](../../experiments/v0.5.0-ai.md)。

[检查器与中间表示](typed-ir.md) · [所有权与控制流](ownership-flow.md) · [v0.4.0 语义查询](../v0.4.0/queries.md) · [文档索引](../../README.md)
