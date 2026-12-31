# 基准运行与独立复核

本目录的 Python 代码只在外部验收环境执行。日常入口由 SDK 的 LiteLang 程序实现。先按 [测试约定](../../../docs/design/v0.8.0/testing.md)登记基准。可在空工作目录中使用已安装的同版 SDK 和 [五项小负载](../../../tests/v08/bench/project/lite.toml)。

~~~powershell
$first = & $lite bench --project $manifest --input abcXYZ019-12345 --json | ConvertFrom-Json
& $lite bench --project $manifest --input abcXYZ019-12345 --baseline $first.runId --json
~~~

按需加 `--target NAME` 或 `--exact perf/loads/Scan/ascii`。基线和本轮必须选择相同的项目、目标、行、资源与输入。`--baseline` 只用于本人信任的本地运行，会重新执行保存的程序。不要运行外来目录或导入的报告。当前工作目录下 .lite/bench-runs 每次新建一份，保留计划、原始构建记录、程序、每个子进程的输出、退出状态和成功报告。失败不发布 result.json。宿主、内容、摘要与配置核验不能替代宿主的执行授权。

## 调用约定

- 测量入口接收 mut bench.Context，参数行用 case。准备工作在循环外。每次 Loop 返回 true 后须 Consume 一个 int，答案在同一批内保持不变。重置、循环与消费在计时内，外层启动、构建和清理在计时外。提前退出、漏消费、重复消费或输入状态污染导致答案变化会失败。隐藏的状态变化仍需额外判据。
- 用例通过 b.Input() 取得非空字符串。扫描操作每次轮换起点，拼接与集合在循环内创建新容器，分界查找包含重复等值点。任意用例的恒定返回值本身不能证明计算没有被删除。正式小负载有单独手算结果、原生消费与实例证据，须结合实现及生成代码复核。
- 基线、同版副本、候选分别是 0、1、2。未指定历史运行时三路均为本轮程序，供保存基线和观察同版波动。三路先验证一次，0 从 1 次倍增到 10 ms，最多 1,048,576 次，三路统一迭代数并各预热一批。每批独立进程，标准输出只允许测量记录，标准错误必须为空。每路捕获 1 MiB，单进程 30 秒，整轮 30 分钟，顺序执行。
- 结果中的 operations 是每批操作数，每秒操作数可按 operations × 10⁹ / samplesNs[i] 取精确比值。verified 仅证明程序消费、操作数、答案一致和运行器校验。峰值是报告前根进程工作集峰值字节，含准备。分配、复制、持有与释放由独立探针轮采集，探针的耗时不入普通序列。
- [冻结策略](plan.json)按逐对预算差的第 3、10 顺位给出区间，分母 4。控制双向都在预算内才解释候选。within 表示在预算内，excess、uncertain、unstable_control 均须在新目录独立重跑整轮，跨线和不稳不排名。无 p99 或自动放行结论。

## 开发验证

在独立工程复制 sdk/src/measurement、sdk/src/protocol 并将 [smoke.lite](../../../tests/v08/bench/smoke.lite) 放入入口模块，用同版 native 的 dev、LLD、jobs 1、无 GC、无缓存构建。然后运行以下独立检查。$c0 指向批准的 v0.7.0 正式 SDK，$smoke 是上述测试程序。

~~~powershell
python -I tests/v08/bench/verify.py --kit $c0 --smoke $smoke
python -I tests/v08/bench/verify.py --report $runDirectory
python -I tools/v08/bench/archive.py "$c0/toolchain/lib"
~~~

校准输入另见[负载清单](workload.json)。旧 16 项分界查找在开发预演中达到迭代上限仍可能短于 10 ms。新版在原表末尾依次追加 101 到 4180，合计 4,096 项。构造在计时外，查找值来自输入的 UTF-8 字节长度。缺省长度 15 的第一个等值下标为 4。两种输入必须分别归档，不能互作基线。预算、样本顺序和判据沿用原策略。

两次独立校准完成后，可对本人信任的两个本地运行目录执行以下检查。它重读原始记录及构建产物，并实际调用第二次的程序检查动态输入。$firstDirectory 和 $secondDirectory 对应一次无历史基线运行与引用它的重跑。$evidence 是尚不存在的目录。

~~~powershell
python -I tools/v08/bench/preflight.py $firstDirectory $secondDirectory $evidence
~~~

X05 对实际库单独对比两轮各读两次和各读一次，分别记录读取、摘要、成员检查。发布前再打开并复核，拒绝换库、变字节和摘要一致的格式损坏。热构建记录中的实例数、表大小、可执行文件节区与构建阶段另外保存。原型未接入生产编译器，读取量变化不能换算成热构建收益。

## 正式执行

限 G 排他窗口，已初始化 x64 MSVC 和 SDK 的 LIB。按已批准的策略、脚本与输入摘要核验 V，使用独立解包目录与两个版本各自的开发包、样例包。$empty 指向尚不存在的证据目录。独立确认沿用完全相同参数，另换新目录，保留首轮。

~~~powershell
python -I tools/v08/bench/release.py --exclusive --old $c0 --new $candidate --directory $empty --old-zips $oldKit $oldSamples --new-zips $newKit $newSamples
~~~

共同负载用冻结 B0 的六目标、batch.lite、独立三问、批量三问、影响与等长编辑。每次新进程 QPC 墙钟包含启动，串行三问取时间和、峰值最大值。进程 I/O 计数只属于命名进程，其他子进程和系统缓存成本未单独归因。新增基准单列，不能拿 v0.7.0 缺失的能力排名。整版阶段、自举、解包复建与独立异常处置由 G 汇总。开发验证和正式报告分开，完整运行以 complete.json 及全部原始记录为准。
