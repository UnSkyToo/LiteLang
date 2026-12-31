# 原生测试、重放、覆盖与 Benchmark

**已批准的实施范围** · [总览](README.md) · [标准库](library.md) · [质量报告](quality.md) · [M3 验收](acceptance.md)

延续 [0068](../../decisions/0068-native-testing-and-replay.md) 和 [0069](../../decisions/0069-coverage-impact-and-quality.md)。代码和命令均为候选。测试源码、专属依赖、入口、计数器与构建缓存独立。产品只能被测试依赖，不能反向导入。普通构建不因测试额外引入 GC、符号、处理器或反射表。

## 发现与编译

| 测试根内目录 | 用途与权限 |
|---|---|
| `unit/` | 清单明确关联的同模块测试可访问本模块内部成员。目录相似不能自行获得权限 |
| `integration/`、`regression/` | 默认只通过公开 API 或实际命令验证。长期反例有独立身份 |
| `diagnostics/`、`fixtures/` | 期望失败、边界输入、完整项目。源码只交给指定测试，不能被当作普通测试目标编译 |
| `corpus/`、`support/` | 已确认语料和普通辅助函数，默认只读 |
| `bench/` | 明确登记的性能工作负载，独立运行 |

建议用 `lite.test.toml` 显式指定根、目标、白盒模块映射与预算。旧工程不因文件后缀静默改变成员。新测试文件可用 `.test.lite`。发现使用绑定结果，不扫描字符串、不执行用户初始化或任意数据提供者。生成每目标原生入口和静态分发表，复用普通分析、MIR、ABI 与发射。检查测试注入后既有产品引用未改绑。

```text
import std.test as testing;

@Category("text")
case empty("", 0)
case ascii("abc", 3)
case chinese("你好", 6)
test void ByteLength(mut testing.Context t, string text, int expected) {
    t.Equal(expected, text.ByteLength);
}
```

- 入口默认私有、非泛型，返回 void，可显式 throws。首参为测试上下文的独占可变借用，不能逃逸。普通测试无其他参数，具名行对其余参数做数量与类型检查。名称重复、空数据表、字段不匹配或声明非法要报错。新增一行不能重编号旧行。
- 身份由项目、模块、测试名和可选行名组成。一次运行另有目标、配置、快照、工具链、输入、RunId 和 AttemptId。不能将临时函数编号或行号作为长期身份。`--list` 列出静态行、属性定义和语料身份。生成样本的实际输入只在运行阶段取得。
- 普通 Fixture 用函数构造。复用已核验的不可变语料和编译产物，每例重新取得 Session、临时目录和可变资源。复用 [SourceProvider](../../../selfhost/src/semantics/source/source.lite) 与 [Memory](../../../selfhost/src/semantics/source/memory.lite) 做内存工程，磁盘锁和发布仍测真实平台。交互次数只在协议承诺时断言。
- `Equal(expected, actual)` 复用 Equatable，配合 `NotEqual`、`True`、`False`、`SequenceEqual`、`Fail`、`Log`。普通断言记录后可继续。依赖长度等前提时先 `if (!t.Require(items.Count > 0)) { return; }`。失败值显示有字节上限。未处理的 throws 不能自动变为成功。

## 执行与隔离

```text
lite test --list --json
lite test --module syntax.scanner --jobs 2
lite test --exact compiler/semantics.check/RowDoesNotAffectOrdering
lite test --shuffle --order-seed 42 --input-seed 70302
lite test --property ReportOrder --cases 512 --sample 97
lite test --repeat 20 --jobs 1
lite test --report <run-id>
lite test --rerun <run-id>
lite test --replay <failure-id>
```

上例的模块与测试名须由清单登记。`--sample` 为零基编号，指定后只执行该样本。`--seed` 可派生默认用途，显式用途参数优先。`--filter`、`--exact`、`--module`、`--kind` 描述选择范围。零命中默认失败，不能把仅选部分报告成项目通过。

1. 同一目标编译一次，默认每个静态用例或数据行一个子进程。属性测试在受预算的一次属性运行内逐样本重建状态，失败样本另起新进程。包含外部副作用、陷阱或需硬隔离的样本逐例运行。程序输出与协议流分离。
2. 独立目录、输入、受控环境、输出上限、进程树和回收责任。默认上限 2，支持 `--jobs 1|2`。构建与测试共享上层预算，统计子工具实际并行度。单轮内支持独占和具名资源互斥，不承诺跨所有执行器互斥。进程隔离本身不授予读写或网络权限。
3. 默认按稳定身份排序。支持逆序、带种子排列。对稳定 ID 计算版本化顺序键并用 ID 解平局。分别记录计划、实际启动和完成顺序。固定种子保证排列，不保证操作系统交错。
4. 排队、准备、编译、执行、清理分别记时。M0 默认每例 30 秒、整轮 30 分钟、每路输出 1 MiB、取消宽限 2 秒、回收 5 秒，默认作业数为 1。取消先停止分派，通知可协作的例程，宽限期后终止对应进程树并确认回收。已发生的失败不得被取消覆盖。初始化失败也回收已取得资源。清理失败与测试失败并列，回收未确认不可通过。
5. 保留 `passed / failed / skipped / blocked / timeout / crashed / cancelled / unsupported / not_run` 及阶段。默认不重试。`--retry N` 最多额外 N 次，仅在安全可重复时使用。`--repeat N` 固定总次数。首次失败后成功标为不稳定，全部尝试保留。改变环境的诊断另列。

`--report` 只查历史，`--rerun` 用当前版本，`--replay` 核验旧输入、期望、工具链、程序和计划。缺少依赖报告受阻，不能静默换版。实际诊断类测试复用[六种文档判据](knowledge.md)。若测试程序正确退出 42，测试可以通过。

## 属性、缩减与覆盖

`property void Name(mut testing.Context t, mut testing.Generator g)` 用确定性、带版本的上下文生成值。先运行确认语料、小域穷举和边界，按明确预算补充抽样。首批整数、布尔、字节、字符串与有限列表。区分合法文本和任意字节。按尝试、接受、拒绝、重复、有判据的检查分别统计。不能过滤掉 API 有责任处理的非法输入。有效样本不足保留缺口。

- 原例先复现。整数向边界化简，序列先删块再删元素，保持输入前提和严格下降的规模。每步重新比较独立期望与被测结果。保留失败阶段、同一性质、语义位置、必要的差异方向与变异身份。超时不能顶替断言失败。记录原例、最小已知例、轨迹、预算和新进程重放。非稳定输入另列复现频率。
- `lite test --coverage` 单独构建。由类型化控制流和 MIR 在优化前映射函数、原始 UTF-8 区域、行、分支、match、短路跳过与错误传播。记录用例、目标、具体实例与探针版本。分开命中、未命中、未采集、受阻和有依据不可达。禁止把崩溃或缺报告填成零。确认有无插桩时结果、错误、求值和清理一致。
- [排序实测](../../experiments/quality-v0.6.0.md)的 14/14 仅为选定布尔结果。独立覆盖相同键和只改 Row 的正反向比较。语义义务、实例覆盖汇总、契约和选测属 X04，P0 不据此省略执行。

## 基准测量

```text
import std.bench;

bench void ParseSource(mut bench.Context b) {
    let input = PrepareSource();
    while (b.Loop()) {
        b.Consume(Parse(input));
    }
}
```

示意中的准备和解析由用例提供。一个受识别的测量循环，外部准备与清理不计入，内部重置成本必须说明。输入动态取得，结果可消费。以工作量对照、IR 或独立输出验证计算未被删除，避免为防优化增加隐式复制与资源移交。禁止把整批进程墙钟直接称为单函数延迟。

| 工作负载 | 记录与必查项 |
|---|---|
| 字节扫描、字符串、集合、分界查找 | 先逐项核对答案。固定输入规模和分布，记录操作数、吞吐、每批耗时 |
| 前端与六目标工程 | check、空构建缓存、热命中、等长正文编辑、重新构建。记录缓存、关键路径和实际读写量 |
| AI 查询 | 新进程单问、独立三问、批量三问、影响分析。记录实际字节、分析次数与工作量 |
| Native 与整版 | 首次启动、重复运行、自举、峰值工作集、EXE 节区、运行库、部署文件和 ZIP 体积分开 |

`lite bench --baseline <run-id> --json` 先核验行为，固定同机、目标、优化、并行预算、输入与迭代策略。独立 release 程序校准批量和预热，正式计时不带覆盖与分配探针，另轮记录分配、复制、持有与释放。留存原始异常样本，单独报告峰值口径和未观测项。

建议先沿用 [A33 的对照方法](../../experiments/v0.7.0-windows-x64.md)。基线 A、同版 A2、候选 B 的六种排列平衡交错，12 组起，正式复查另起一轮。逐对算 `B−A−max(绝对预算, 相对预算×A)`。12 组时取排序后第 3 和第 10 项作预设复查区间。上界不大于 0 为预算内，下界大于 0 提交超预算复查，跨线未决。同版控制不稳或条件不可比不作排名。禁止测试后改门槛或删慢样本。M0 按工作负载固定预算与独立确认要求，样本不足不报 p99。优化可以被否决，不能以放宽正确性条件换取加速。
