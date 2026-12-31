# LiteLang 0.8.0 公开规则子集

适用于 Windows x64 的独立可执行文件。每行是一条可检验的规范，正文和独立的期望在 [rules.json](rules.json)。以 `lite spec 规则ID --json` 取回完整前提、允许项、禁止项、迁移代价、两份原文及其预期。实现冲突须保留版本、输入、预期及首次差异。该子集不覆盖每个主题的全部行为。

| 主题 | 规则 ID | 核心要求 | 示例 | 对照 |
|---|---|---|---|---|
| 词法 | `lexical.byte-literal` | 书写单字节字面量时，可打印 ASCII 可直写，其他字节用两位十六进制转义。 | [lexical](../../knowledge/examples/lexical.lite) | [E0010](../../knowledge/examples/lexical.fail.lite) |
| 程序结构 | `program.entry` | 检查独立可执行文件时，提供一个非泛型 int Main() 或 int Main(List<string> args)，返回进程退出码。 | [first-program](../../knowledge/examples/first-program.lite) | [E0102](../../knowledge/examples/first-program.fail.lite) |
| 变量与可变性 | `bindings.write` | 将局部记录作为 mut 实参时，用 var 建立可写绑定，并在调用处授权 mut。 | [mutability](../../knowledge/examples/mutability.lite) | [E0201](../../knowledge/examples/mutability.fail.lite) |
| 数值 | `numbers.divisor` | 对 int 常量做整数除法时，除数须非零，商向零截断。 | [numbers](../../knowledge/examples/numbers.lite) | [E0302](../../knowledge/examples/numbers.fail.lite) |
| 字符串与 Unicode | `strings.bytes` | 访问字符串中的 UTF-8 数据时，ByteLength 计字节，ByteAt 按零基字节偏移读取。 | [unicode](../../knowledge/examples/unicode.lite) | [E0008](../../knowledge/examples/unicode.fail.lite) |
| 记录与枚举 | `records.field` | 读取记录字段时，字段名称必须存在，枚举值也可以作为字段的类型。 | [records](../../knowledge/examples/records.lite) | [E0108](../../knowledge/examples/records.fail.lite) |
| 函数与方法 | `functions.argument` | 调用接收 int 的函数时，按声明顺序提供类型相容的实参。 | [functions](../../knowledge/examples/functions.lite) | [E0104](../../knowledge/examples/functions.fail.lite) |
| 控制流 | `loops.break` | 提前离开循环时，break 结束当前最内层循环。 | [control-flow](../../knowledge/examples/control-flow.lite) | [E1303](../../knowledge/examples/control-flow.fail.lite) |
| 模式匹配 | `match.exhaustive` | 用 match 表达式处理枚举时，逐个覆盖所有变体，所有结果须相容。 | [matching](../../knowledge/examples/matching.lite) | [E0701](../../knowledge/examples/matching.fail.lite) |
| 可选值 | `options.none` | 绑定缺失值时，用 T? 指明 None 的具体可选类型，?? 在缺失时才求右值。 | [options](../../knowledge/examples/options.lite) | [E1101](../../knowledge/examples/options.fail.lite) |
| 错误 | `errors.unhandled-call` | 调用声明了 throws 的函数时，用 match 覆盖 Ok 与 Err，或在具有相容 throws 的函数中用 ? 传播。 | [errors](../../knowledge/examples/errors.lite) | [E0801](../../knowledge/examples/errors.fail.lite) |
| 所有权与借用 | `ownership.moved` | 用 string.From(move b) 移交独占构建器时，在移交前追加数据，移交后使用所得字符串。 | [ownership](../../knowledge/examples/ownership.lite) | [E0205](../../knowledge/examples/ownership.fail.lite) |
| 集合 | `lists.index` | 用常量下标读取列表字面量时，零基下标 i 必须满足 0 <= i 且 i < Count。 | [collections](../../knowledge/examples/collections.lite) | [E1302](../../knowledge/examples/collections.fail.lite) |
| 泛型与接口 | `interfaces.method` | 具体记录声明实现泛型接口时，代入类型实参后，方法的接收者、参数、返回值及错误契约须匹配。 | [generics](../../knowledge/examples/generics.lite) | [E1502](../../knowledge/examples/generics.fail.lite) |
| 模块与可见性 | `visibility.signature` | 公开模块函数的签名时，返回类型也应公开，使其他模块能够命名它。 | [modules](../../knowledge/examples/modules.lite) | [E0604](../../knowledge/examples/modules.fail.lite) |
| 内存与 GC | `memory.tracing` | 在 --no-gc 下检查可达分配时，可使用普通列表，禁用追踪 GC 仍可能分配内存。 | [memory](../../knowledge/examples/memory.lite) | [E0501](../../knowledge/examples/memory.fail.lite) |
| 测试 | `testing.product` | 用普通 check 检查产品源码时，产品可以声明普通辅助函数。测试声明要交给独立测试计划。 | [testing](../../knowledge/examples/testing.lite) | [E1801](../../knowledge/examples/testing.fail.lite) |
| 标准库 | `library.read-u16` | import std.binary 后调用 binary.ReadU16LE(ListView<byte> data, int offset) 时，从视图起点按零基字节偏移读取小端双字节，返回 int，范围 0 到 65535。 | [binary-io](../../knowledge/examples/binary-io.lite) | [E0801](../../knowledge/examples/binary-io.fail.lite) |

## 判定与检索

- 正例先用 `lite check FILE.lite --no-gc --json --json-version 2` 核对完整检查，再按[教程](../guide/README.md)构建、运行，逐字节比较 rule.positive 指定的退出码与两路 UTF-8 输出。反例用同一检查命令，应退出 1，且唯一诊断的 phase、code、reason 和原始文件 UTF-8 半开字节区间完全符合 rule.negative。测试主题只验证产品与测试声明的隔离，测试发现和执行另验。
- `lite learn --id E0801 --json` 返回全部关联条目。可精确查询规则、主题、标识符、诊断代码、原因、示例、迁移与验证来源。规则 R 的后两类身份为 `migration.R` 与 `evidence.R`，正反例为 `R.ok` 与 `R.fail`。示例中的局部名称仅限对应文件。文档用例另按清单 ID 查，例如 `binary.read-u16`、`binary.subview`、`binary.unhandled`、`ast.cross-tree`，对应验证来源用 `evidence.ID`。
- `lite learn --search 借用 --json` 按区分大小写的 UTF-8 子串查摘要及序列化正文，只给身份。用 `--id` 继续。所有命令默认机器输出，接受显式 `--json`。退出 0 表示所请求的资料完整，1 表示无匹配或预算不足，2 表示参数、工具或资料错误。`--max-bytes N` 限制标准输出，正整数，含末尾 LF。预算不足时按 required 加大预算或用 next 指定的 ID 查首条。小到放不下错误时标准输出为空，错误流报告 budget_exceeded。
- [随包入口](../../knowledge/bootstrap.md)与索引由相同 SDK 提供。索引的 entries 摘要覆盖对应记录正文的原始 UTF-8 JSON，不含外层包裹与末尾 LF。manifest_sha256 覆盖完整索引含 LF。每次读取核对同包文件和二进制，缺失、冲突、过期或摘要不符均拒绝返回旧答案。检索需要先核验 SDK 的发行清单，单独的本地摘要不能认证发行来源。
- verification 为 unverified 表示仅提供独立期望，执行证据须由同一候选另行提供。用 `lite learn --id status.experimental --json` 单独查看范围说明。另支持 status.historical、status.unsupported、status.unverified、status.conflict、status.stale。历史发布物、实验、未支持的能力不加入当前规则。文档中 illustrative 仅供展示。X10 资料对比只衡量传输字节和检索命中，不推断首次作答成功率。
