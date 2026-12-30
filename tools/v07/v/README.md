# V 线独立验收

在仓库根运行，要求 Windows x64、Python 3.11+、MSVC 14.52.37025、SDK 10.0.26100.0。完整回归还需要 Git 的 df1bae6 对象、离线 Cargo 依赖、Rust 与五个参考程序。它们只用于测试。编译器构建、自举和用户安装均不得调用本目录。不要将留出样例、答案、测试工具或测试输出复制进阶段源码。

## 运行

先将 G 冻结的 5593cf4 Git ZIP 放在默认位置 target/v07/G/baseline/0001/5593cf4.zip，或用 --archive 指定副本。核对提交号、解压成员顺序与内容摘要、两份 v0.6.0 包、旧报告及手写输入。baseline 使用旧包的原件独立重放，记录的旧锁只作观察，不给启动链制锁。

~~~powershell
python -I -B tools/v07/v/run.py baseline
python -I -B tools/v07/v/run.py controls
python -I -B tools/v07/v/run.py full --bin $C2 --source $S --reference target/release --toolchain target/toolchain
python -I -B tools/v07/v/run.py full --bin $C3 --source $S --reference target/release --toolchain target/toolchain
python -I -B tools/v07/v/run.py compare --pair $C2BuildJson $C3BuildJson
~~~

$C2 和 $C3 各指向一个独立目录，包含 lite、native、lexer、parser、resolver、checker 六个 exe。$S 包含 selfhost/lite.toml、selfhost/src 和 std，含本阶段从原文生成的标准库表。reference 指向测试侧 Rust lite.exe 和四个 *-reference.exe。上面命令假设共享目录已冻结。并行开发时请将 reference 和 toolchain 指向各自核验过的独立副本，防止构建期间被替换。compare 的参数是两次正式全目标构建的 v2 标准输出文件，运行时需保留其中所指的文件。逐目标复核原始产物和报告摘要，map、PDB 差异另列。仅 G 负责阶段来源、依赖隔离、顺序、目录变化、正式归档、链路恢复与切换。

可把 full 换成下列单项。每次在 target/v07/V/模式/运行号/ 下创建新目录。report.json 记录选项、首次差异、工具身份、原始命令和各步状态。raw 保存两个流和退出状态，子套件还在各自工作目录保存细节。通过只对本次输入和运行范围成立。中断、unsupported、未完成、工具身份变化及旧包比较均不能放行。执行中不要更新裁判代码或工具。

| 模式 | 检查内容 |
| --- | --- |
| smoke | 快速联调。验证两处未改动的编译器探针、只在 lite 入口注入错误、两入口各 26 个 dev 探针构建。保留默认 MSVC 及原目录深度，检查长路径上的实际链接出口 |
| history | 用所选工具复查旧五目标全部绑定、汇总和四阶段历史回归。语法 v3 使用已发布的 v2 投影，保留 borrow-on-method 的历史原文 |
| protocol | 冻结当前六目标副本，逐目标与合并工程对照独立参考、模块可达性、逐项投影和延后绑定。只在 lite 入口注入错误。包含 minima |
| minima | 单独复查 fast/01 的两份 checker 反例。对照最小整数的操作数期望和 with 更新传播失败时的临时值清理，保留两端明细与汇总 |
| old-clients | 不传 --bin，使用核验过的两个旧包、随包工具链和冻结的十组原始 Rust 客户端，核对全部 269 个测试名 |
| clients | 在冻结副本只替换十组 Rust 客户端中定位 lite 的编译期变量，执行原断言和 ignored 原生用例。Cargo 和测试产物均在本次目录 |
| equivalent | 另取原源码副本，独立重跑 269 项，保留原样失败和第二组对照结果。详见[逐项映射和运行条件](clients.md)。full 包含两条候选记录 |
| language | 两入口分别跑 dev、release、size，普通运行含旧留出题，探针另跑。核对原始流、文件、移交与释放、GC、调用和诊断。完整入口的批量外壳先单独验证，再调用旧的单目标裁判 |
| numeric | 逐入口核对整数诊断、原因、阶段和 UTF-8 位置。保持独立 checker 与最小 native 的旧码，检查完整 CLI 的 E0301、E0302。另测动态算术的正常路径、七条陷阱及 65536 种标志组合 |
| abi | 在私有副本以 CoreInput 接通旧图和布局探针。验证非法 MIR、借用、清理、错误槽、捕获、C 与 LLVM 布局、错误偏移及实际执行。直接复查两入口的控制流、表达式和 MIR 查询 |
| edits | 在新建副本复查 batch 的三处改名、impact、同尺寸同时间戳改动、过期应用拒绝、恢复后重新授权与行为。另验两文件 fix。旧包单项仅用于开发对照 |
| maintenance | 包含 edits 和已存 16 份历史答案的重放。第 2–5 题让候选重新构建保存答案对应的旧编译器。第 7 题保留原 Rust SSA 名称，第 6、8 题在原 Rust 工程离线重放。不能算作新模型首答或新版缓存正确性的证据 |
| diff | 两入口分别对照 Rust 和手写预期。固定种子 60000–60023，补 70301、70302，每个都比较短路和嵌套写法。包含人工 IR 故障、缩减和重放 |
| witness | 只跑候选的 IR 故障实验。区别显式比较与 foreach 的回边比较，找不到唯一候选时停止。注入只改测试侧 IR，独立校验正常组及故障组的行为与资源 |

拒绝用例必须以源码错误退出，保持未发布，不能调用生成工具或遗留产物。批处理会在分析前分配临时代号，因此对非空 generation 还要检查清单路径属于本次目录、指针未发布、暂存代已清理，以及逐目标与顶层结论一致。旧版 v1 出错时不能新建 .lite 的断言保留在 clients。过期改名的拒绝和磁盘保护先核对，再单列 v1 诊断兼容性。即使后者失败，也独立验证恢复后的新计划。

history 在 5593cf4 原件上核对 driver 调用 semantics.check.Generate。protocol 与 full 的六目标名称测试单独复制并核验当前 tests/v04_protocol/protocol.py，按每条 call 的真实声明位置和目标检查 native 调用 driver.Run 及 backend.Generate、lite 调用 driver.BuildProject 及进程内的 Analyze、RequireCheckedTarget、Lower 和 Emit。解析器、名称解析器和检查器不能引入 backend。外层运行脚本沿用冻结副本。

## 变体与重放

G 在两份独立的 S 副本里分别改动 backend/mir_emit_ops.lite 中的一个映射并重建。first 把有符号小于 slt 改为 sle。second 把有符号大于 sgt 改为 sge。两个探针都运行零、一、两个参数，只有对应探针的一参数输出可变化。所有进程退出 42 且 stderr 为空。应用后只核对该变体，恢复后重建并再次校验 none。错误变体不交接到下一阶段。

~~~powershell
python -I -B tools/v07/v/run.py variant --bin $C2 --mutation none
python -I -B tools/v07/v/run.py variant --bin $First --mutation first
python -I -B tools/v07/v/run.py variant --bin $Second --mutation second
python -I -B tools/v07/v/run.py variant --bin $Restored --mutation none
python -I -B tools/v07/v/run.py witness --bin $C2
python -I -B tools/v07/v/run.py reduce --bin $C2 --case $Failure
python -I -B tools/v07/v/run.py replay --bin $C2 --case $Reduced
~~~

$Failure 和 $Reduced 分别是原失败和缩减记录的目录，含 case.json、main.lite、result.json。只接受旧生成器可重造的有限输入，禁止重放记录内的任意命令。可在 variant、witness、reduce、replay 上加 --compiler native 选择最小入口。人工故障重放必须再次产生指定错误，其他真实分歧继续报告为失败。

手写判据在 tests/v07/oracle。numeric.lite 逐字提取自数值边界实验的第一段 LiteLang 源码。numeric.json 的拒绝行依次为名称、语句、公开错误码与起止、原因、独立阶段的起止。byte 行的 type_mismatch 类别要求具体原因 initializer_type_mismatch。整数范围在完整 CLI 归入 integer_overflow。动态错误行指定标准输入、退出码、stdout 和位置及原因，测试再补运行库的文件前缀和 CRLF。旧的 127 份工程源码、135 份合并输入和 16964 处补全只绑定 5593cf4。
