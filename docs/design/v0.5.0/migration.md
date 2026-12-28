# 从 v0.4.0 迁移到 v0.5.0

**已采纳的迁移规则。** 旧基线为 `v0.4.0@dd9983c`。本页把兼容承诺、需要有意修改的测试和新命令放在一起。目标平台继续为 Windows x64。

## 程序和工程

| 旧用法或断言 | 新版处理 |
| --- | --- |
| `lite build main.lite`、同级导入和既有 `lite.toml` | 保留文件模式与显式项目选择。新目标只加到自举工程的 `[targets]`，不要求用户工程声明 `checker` |
| `let sites = List<Site>();` | 原写法继续合法。可选 `let sites: List<Site> = [];`，不能通过后面的调用倒推无标注的 `let sites = [];` |
| `tests/identity/reparse.lite` 的 `let fn = Read(tree, decl);` | `fn` 作为上下文关键字，保留变量及 `fn.Kind` 等访问。追加一个同文件使用函数类型与旧变量名的正例 |
| `Pick(b'A', 66)` | 仍拒绝。`Pick<int>(b'A', 66)` 可提升。v2 解释冲突双方，不把第一个实参当作声明要求 |
| `b.Add(b.Count)` 旧版报 `E0204` | 对符合预留与激活条件的隐式接收者改为合法，迁移 `src/sema/lists.rs` 的旧断言。显式 `mut`、重叠移交、激活时活跃借用仍须拒绝 |
| 具体方法自带类型参数、接口自带类型参数 | v0.4.0 的部分拒绝用例转正。保留接口方法独立泛型反例，增加所属类型与方法形参重名、冲突约束和无界实例增长反例 |
| 多接口同名同契约只记录最先命中项 | 查询展示完整来源。v1 无法表达唯一声明时，使用候选和非唯一状态，禁止默选首项。实际调用边仍只计一次 |
| 错误目标内部分位置变为 `deferred` | 对仍能独立证明的事实恢复查询。保留原始错误、受阻范围和非零状态。只有确定失效的事实才能记为消失 |

## 新样例的旧版对照

[首页样例](README.md)的对照程序使用已经支持的具体接口、借用泛型函数、列表视图和显式阈值。以下在 v0.4.0 临时目录实际执行过。`lite build main.lite --no-gc --test-runtime --json` 成功，生成程序返回 42，报告 `calls=2 live=0`。只把 `var total` 改成 `let total` 后报 `E0201`。首页的新语法在旧版无法解析，须在开发后分别验证新例和旧例。

```csharp
interface Sink {
    mut void Report(int item);
}

mutable type Total : Sink {
    mut int Sum;

    pub mut void Report(int item) {
        this.Sum += item;
    }
}

void ReportTo<borrow S>(ListView<int> items, mut S sink, int limit)
    where S : Sink
{
    foreach (let item in items) {
        if (item >= limit) { sink.Report(item); }
    }
}

int Main() {
    let values = [1, 20, 22];
    let limit = 20;
    var total = Total(0);
    ReportTo(values[..], mut total, limit);
    return total.Sum;
}
```

只比较最终的 42 不足以验证 Lambda。新版还需验证谓词执行次数、顺序、捕获来源、权限、实例和错误早退。对照程序已有的两次分配不能用作所有平台和以后版本的硬性上限。

## 事件与工具协议

本版已确定以下协议版本。内部协议、公开 JSON 与修改计划各自演进。

| 对象 | 版本 | 迁移与核对 |
| --- | --- | --- |
| lexer 事件 v1 | 增加 `->` 符号，沿用原始字节区间和既有字段 | 区分 `- >`，覆盖注释、字符串、插值和错误输入，两端与独立语料同时迁移 |
| parser 事件 v2 → v3 | 保留原节点定位，显式增加局部标注、接口与方法形参、构造约束、函数类型、Lambda、捕获项和访问模式 | 旧 v2 规范和手写输入保留作投影回归。v3 的字段和角色在 M0 冻结，不默改既有角色含义 |
| resolver 名称事件 v1 | 保留现有阶段边界与字段。Lambda 沿用 `function` 作用域和 `parameter` 声明，方法和接口的类型形参沿用 `type_parameter` | 捕获列表按 `read` 或 `write` 绑定外部声明。依赖类型的成员仍为 `deferred`。捕获权限、实例和最终调用目标在检查阶段单列 |
| checker 类型事件 v1 | 新增[独立检查对照](checker.md) | 比较规范化事实和诊断，不依赖内存 ID |
| `lite` 的公开 JSON | 原有命令的 `--json` 保持 v1，新增 `--json --json-version 2`。`type / ownership / explain` 与新增的 `context --intent fix` 使用 v2 | 不带 JSON 选项时沿用既有文本或命令默认行为。保留旧字段、坐标和退出语义。新增入口明确拒绝不支持的协议版本 |
| `ChangeSet` v1 | 保留快照、原文指纹和分组编辑 | 新版诊断引用、游标和计划标识必须复核，不能跨版本复用旧授权 |

## 从一次诊断进入查询

以下示意针对[泛型冲突的 130 字节样例](../../experiments/type-queries-v0.4.0.md)，所有命令都从同一份文件和同一分析选项开始。错误输入退出 1 时仍保留可复核的 JSON。通用规则查询不读取项目。`--span`、`--offset` 和诊断引用是不同定位方式，不同时指定。

```powershell
lite explain E1002
lite type main.lite --span 94..108 --why --json --max-bytes 4096
$report = lite check main.lite --json --json-version 2 | ConvertFrom-Json
$ref = ($report.diagnostics | Where-Object { $_.code -eq 'E1002' } | Select-Object -First 1).diagnostic_ref
lite explain main.lite --diagnostic $ref --json
lite context main.lite --intent fix --diagnostic $ref --max-bytes 8192 --json
```

使用[循环移交样例](../../experiments/ownership-flow-v0.4.0.md)时，在 `main.lite` 上执行 `lite ownership main.lite --offset 163 --json`，期望获得上一轮移交、循环回边和本轮非法使用的关联。

在旧三目标副本上复查 `inputs.Add(true)` 的对照用法如下。新工程按实际源码重新定位，不能复用固定偏移或旧快照。

```powershell
lite type --project selfhost/lite.toml --all-targets --no-gc --file src/cmd/resolver/main.lite --offset 584 --why --max-bytes 4096 --json
lite context --project selfhost/lite.toml --all-targets --no-gc --file src/cmd/resolver/main.lite --offset 580 --intent inspect --max-bytes 16384 --json --json-version 2
```

### v2 最小约定

多个目标需要分别说明时，`result.by_target` 按目标名索引，各成员的 `target` 与键一致。`coverage.blocked_by_reason` 和 `blocked_by_target` 都按键给出 `total / returned / omitted`。同一缺口可能涉及多个目标，不能把目标计数相加代替全局缺口总数。每个候选在 `fixes` 中分别说明 `applicability` 和 `effects`。缺乏选择依据的候选保持 `requires_context` 和空编辑。

损坏的接口方法仍保留形参及签名，独立方法泛型由声明检查在方法名报 `E1001`。未导入或未声明的普通表达式基名如 `unknown.Size` 在 `unknown` 报 `E0103`，后续成员因缺少接收者类型受阻。真实导入失败仍在导入处报 `E0601`。

语义事件流每次上限 500 条诊断，公开 CLI 继续每文件最多 100 条、项目最多 500 条。词法和语法阶段保留各自的恢复上限。超限标记 `truncated`，不因此获得合法值。

- **查询对象。** 项目请求带协议版本、命令、快照、已选目标、选择位置、`resolution`、`coverage`、`page`、`result` 和 `diagnostics`。每个可独立使用的事实带 `known / error / blocked / unchecked` 及必要原因。保留相关文件指纹和精确位置。通用规则说明没有项目快照，不伪造分析结果。
- **错误身份。** `code` 稳定，`reason` 区分具体原因。数字 `id` 只用于本次排序，`diagnostic_ref` 绑定输入及选项。工具通过同一入口重建分析后复核。版本、清单、依赖、目标或 `--no-gc` 改变导致的陈旧引用退出 2，不能误选另一个同编号错误。
- **预算。** 默认按当前问题组织信息。受阻明细、诊断、源码、证据、输入清单和调用路径均可按需展开与续页。页内列总数或未知、省略量与可恢复的下一步。按最终序列化结果含末尾 LF 的 UTF-8 字节数计量。4 KiB 是固定用例的验收目标，任意小预算容纳不了最小状态或单项时返回明确的预算错误。
- **退出与授权。** 完整成功为 0，源码错误或所需事实不完整为 1，参数、工具故障与陈旧引用为 2。正常分页本身不视为错误。`impact --patch` 分别报告两边检查状态、诊断变化和未知差异，运行行为未测试时显式标记。查询和外部候选没有写权限。`fix --apply` 与 `rename --apply` 继续按各自原规则重算并验证完整计划。

[查询专题](type-queries.md) · [上版写入保护](../v0.4.0/context.md) · [版本首页](README.md)
