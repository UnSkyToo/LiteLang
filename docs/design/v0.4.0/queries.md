# v0.4.0 · 语义查询与 CLI

**已批准并实现。** [决策 0027](../../decisions/0027-semantic-queries.md)已确定统一的底层语义查询接口与简洁的外层命令。[决策 0028](../../decisions/0028-context-impact-and-changes.md)补充组合查询与修改边界。以下命令使用 v1 查询协议。

关于组合查询、改动前后影响和改名计划的讨论，见[上下文与重命名](context.md)。其中用 `scanner.Next` 在两个真实入口的调用说明查询范围为什么要随结果返回。

## 先验证一次往返查询

以下三个文件使用免配置模式，UTF-8、无 BOM、LF 换行。两个模块各有一个同名函数。期望程序返回 42。

**math.lite**

```csharp
pub int Sum(int a, int b) { return a + b; }
```

**other.lite**

```csharp
pub int Sum(int a, int b) { return a + b; }
```

**main.lite**

```csharp
import math;
import other;
int Main() {
    let x = math.Sum(10, 12);
    return math.Sum(x, other.Sum(8, 12));
}
```

CLI 默认在入口文件定位。项目模式还要能指定构建目标和要查询的文件，入口与查询位置可以分属不同文件。

```powershell
lite definition main.lite --offset 57 --json
lite references main.lite --offset 57 --json
```

| 请求 | 手工期望，原始 UTF-8 字节区间左闭右开 |
| --- | --- |
| 在 `main.lite` 的 57 或 86 查询定义 | 两次均命中 `math.lite` 的 [8,11) |
| 从这两处中的任一处查询引用 | 按位置返回 `main.lite` 的 [57,60)、[86,89)。声明单列，不重复计入引用 |
| 在 `main.lite` 的 99 查询定义与引用 | 命中 `other.lite` 的 [8,11)，只有 [99,102) 这一处引用 |

**v0.3.0 实测对照。** 在 Windows x64 的 `b9da20f` 上以 `--no-gc` 构建上例，运行返回 42。在独立副本里把 `math.lite` 的 `pub ` 换成四个空格，`check --json` 返回两条 `E0604`，恰好指向 57 和 86。恢复该文件并对 `other.lite` 做同样的改动，只在 99 报错。三条诊断的关联位置均为各自模块的 [8,11)。这验证了已有权限检查的绑定与坐标。v0.4.0 已用上述字节位置核对这两条命令。

空引用集合、未找到符号和暂时无法完成绑定是三个不同的结果。建议将查询目标是否已解析和结果是否完整分开表示。例如已知声明在一个合法文件中，但另一份依赖有语法错误时，可以返回已确认的引用及受阻原因，不能承诺引用已经列全。

## 接口分工

1. **建立分析快照。** 复用[项目加载](modules.md)和[作用域解析](resolution.md)。同一次分析保留模块图、声明位置、每个名字使用处的绑定结果、诊断与版本信息。独立的 CLI 调用可以重建快照。
2. **按位置定位。** 候选操作 `ResolveAt(file, offset)` 先找准确的标识符区间，再查该位置的绑定。`math.Sum` 中的限定名和成员分别定位。点击声明本身也可取得其符号。注释和字符串正文不参与按名称匹配。
3. **按身份查询。** `Definition(symbol)` 返回声明，`References(symbol)` 返回指向同一声明的使用位置。两条命令共用 `ResolveAt`。先实现正确性，再衡量是否按需建立反向索引及其内存成本。
4. **渲染与复用。** 文本与 JSON 格式化同一份结果。建议保留查询种类、快照、入口或构建目标、目标状态、完整性、声明和命中位置。按相对文件路径及源码区间稳定排序。若结果缺失、不可见、有歧义或需要接收者类型才能确认，给出对应状态和原因。

可以从现有 Rust 的 `check_sources`、`check_project` 和 `report` 分层演进。需要保留有错误时仍可确认的语义信息。LiteLang 自举解析与 Rust 对照可分别实现同一契约，测试仍须独立核对两端结果。

## 同一份快照上的九个命令

| 命令 | 返回什么 |
| --- | --- |
| `definition`、`references` | 声明位置、引用位置与读、写、调用、类型使用等角色。声明与引用分开 |
| `symbols` | 在选定范围列出可导航声明，支持按名字筛选，保留不同模块的同名项 |
| `deps` | 模块成员、带位置的直接导入边、传递依赖与反向可达目标 |
| `implementations` | 接口到显式实现的关系和实现位置。某次调用的具体实例另列 |
| `resolve` | 解释指定位置的查找路径、采用的声明或拒绝原因。与独立 `resolver.exe` 的整项目事件区分 |
| `context` | 围绕意图组合契约、关系和证据，可设置深度和预算 |
| `impact` | 查询潜在影响或对候选修改做内存差异分析 |
| `rename` | 产生受限改名计划，默认只预览。显式应用交给[变更流程](context.md) |

文件入口继续用位置参数，项目选择见[清单](modules.md)。用 `--file <相对路径> --offset <字节>` 指定精确标识符，单文件模式省略 `--file` 时默认入口。也可用 `--symbol <限定名>` 选择具名声明。两种选择互斥，局部变量优先按位置，不能在空白或注释中吸附最近的同名词。多义时列候选。`symbols`、`deps` 及补丁分析不强制选中一个符号。

## CLI 查询 JSON v1

以下是上例 `lite references main.lite --offset 57 --json` 的手写期望，`snapshot` 为占位符。`--json` 每次给一个完整对象，文本视图使用相同事实。`check/api/fix` 的现有 JSON 和[独立程序的事件流](resolver.md)各自维护版本。

```json
{
  "version": 1,
  "query": "references",
  "snapshot": "<project-fingerprint>",
  "inputs": [
    { "file": "main.lite", "fingerprint": "<file-fingerprint>" },
    { "file": "math.lite", "fingerprint": "<math-fingerprint>" }
  ],
  "resolution": "resolved",
  "coverage": { "scope": "entry", "targets": ["main.lite"], "complete": true, "blocked": [] },
  "page": { "total": 2, "returned": 2, "truncated": false },
  "symbol": {
    "module": "math", "name": "Sum", "kind": "function",
    "definition": { "file": "math.lite", "start": 8, "end": 11 }
  },
  "references": [
    { "file": "main.lite", "start": 57, "end": 60, "role": "call" },
    { "file": "main.lite", "start": 86, "end": 89, "role": "call" }
  ],
  "diagnostics": []
}
```

| 字段 | 能推出什么 | 不能推出什么 |
| --- | --- | --- |
| `resolution` | 单一目标为 `resolved / missing / ambiguous / inaccessible / deferred / error`。无单一目标的请求省略 | 找到声明不保证所有调用者都已扫描 |
| `coverage` | `entry / target / project`、实际目标、相关事实在该范围内是否完备、受阻的位置与原因 | 一个目标的 `complete=true` 不能外推到同项目其他目标或外部仓库 |
| `page` | 已返回数、已知总数或 `null`、是否截断，后续结果用 `next_cursor` | 只展示一页不能据此规划写入，`truncated=false` 也不保证分析完备 |

`inputs` 列出本页涉及的可编辑文件和指纹，供构造 `ChangeSet` 使用。`snapshot` 覆盖本次完整分析的输入，包括本页未显示的 `other.lite`。引用为空时，仅在唯一定位、所需范围完整且未省略结果的条件下，才可报告该范围内无引用。局部错误与依赖故障通过 `diagnostics` 和 `blocked` 标明，保留已确认事实。多个目标相同位置、角色和声明的记录可合并，附目标列表。结果按模块、根相对路径、原始字节区间、角色和目标稳定排序。

只读查询在成功取得所请求的事实时退出 0，含明确空集及正常分页。未能选定唯一符号、所需分析不完整、源码错误或候选引入编译错误时退出 1 并保留可用证据。非法参数、过期游标或计划、输入输出及工具故障退出 2。已有命令继续遵循原退出契约。所有查询均可在没有 LLVM 的环境离线执行，不能运行项目代码。

## 校验顺序

- **先做定义与引用。** 用上面的往返关系验证位置、符号和反向查询。结合已有 `lite api` 和模块图再提供模块依赖、反向依赖与符号检索。
- **按已掌握的信息扩展。** 接口实现查询区分显式实现与某个泛型调用最终选中的方法。解释查找过程时按需提供作用域路径，避免每次查询都输出整个项目。
- **分开验证修改操作。** 影响分析与重命名需要覆盖范围检查、[快照复核](identity.md)、编辑冲突检测及修改后重新绑定。单次构建目标内零引用不能推出整个项目中没有调用方。任何只读查询都不应直接修改源码。

## 反例

把 `import first as math;` 改为等长的 `import other as math;`，两个目标都公开 `Sum`。调用处原文和偏移可保持不变。新查询须切换目标，旧引用集合不能继续驱动编辑。另测删除依赖、私有成员、部分恢复的文件、待类型检查的成员和同一源码被多个目标引用。对比文本、JSON 与内部接口的身份和区间，不能只对比名字。

[版本首页](README.md) · [变更流程](context.md) · [文档索引](../../README.md) · [编译器与工具接口](../../architecture/compiler.md)
