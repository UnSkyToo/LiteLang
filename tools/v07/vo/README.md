# VO · 日常命令的隔离兼容测试

本目录只用于外部验收。Windows x64、Python 3.11、MSVC 14.52.37025 和 SDK 10.0.26100.0。测试从仓库根执行，依赖 G 保存的原始 `target/v07/G/baseline/0001/5593cf4.zip` 及 `dist` 下两个 v0.6.0 ZIP。测试先验证三个文件的固定 SHA-256、源归档版本、五目标清单、开发包中的源码和 batch 原文。把旧编译器、native、std 与 toolchain 解到新建的运行目录。不会从工作树编译旧版或改动包内原件。

```powershell
python -I -B tools/v07/vo/run.py baseline
python -I -B tools/v07/vo/run.py candidate --bin $C2 --source $S --baseline $oldRun
python -I -B tools/v07/vo/run.py candidate --bin $C3 --source $S --baseline $oldRun
```

`$oldRun` 是第一行打印的已通过目录，保留其内容。修改判据后须重新运行第一行。`$C2`、`$C3` 分别指向本代 lite.exe 和 native.exe 所在目录，旁边放本代 toolchain 及发布所需的身份文件。工具目录也可用 `--toolchain DIR` 指定。`$S` 为冻结源码根，包含 selfhost/lite.toml 和 selfhost/src。测试只读取指定安装和源码，将每个用例的输入另存到新目录。不要在持续编辑的源树上作正式判定。运行超时默认每条 180 秒，旧试验脚本和重建命令分别放宽到 8 倍及 10 倍，可用 `--timeout` 调整。

## 判据与行为迁移

下表的旧行为是 Windows 旧包的实测。新版列是重放要求，须用同一份冻结源码分别验证 C2 和 C3。命令选项、原始字节和目标明细以运行目录记录为准。

| 入口 | 旧包调用与观察 | 新版判据和对照用例 |
| --- | --- | --- |
| `--version`、`--help`、`check` | 文本成功走 stdout，E0104 走 stderr。默认 JSON v1，显式 v2 带覆盖和引用 | 版本 0.7.0。中英文、补充平面字符与 CRLF 前缀下，按原始字节定位。退出 0、1、2 分别检查成功、源码错误、请求错误 |
| 参数错误 | 重复 `--offset`、`--json-version` 拒绝。重复 `--json`、`--no-gc` 在旧包成功 | 依据 A08 对新版统一要求拒绝重复参数。另测未知参数、非法版本、文件与工程混用、只读接口携带写入选项 |
| `api`、工程 `check`、`deps` | 文件与工程的 v1、v2。旧五目标并集 135 份输入，24 个模块，146 处导入 | 各目标和并集分别检查，按文件摘要和所属目标合并，比对效果、错误和接口。新六目标重算，新增错误只应影响对应目标及其合并范围 |
| `definition`、`references`、`resolve` | 两个模块的同名调用分别位于 57、86 和 99。私有函数与未公开构造受阻，缺模块仍有可靠命中 | 逐条检查绑定、调用角色、位置和覆盖，禁止从缺失或多义推断唯一声明 |
| `symbols`、`implementations` | limit 的声明在 [518,523)，Sink 的具体调用指向 Total.Report | 核对过滤、实例、同签名契约来源、实际分派，保留 v1 顶层字段 |
| `type`、`ownership`、`explain`、`context` | 前三项及 fix 意图默认 v2。其他意图默认 v1，支持显式 v2 | 实参、捕获、借用到释放、原因、失效引用与预算。单测 inspect、change-signature、rename、extend 和 fix |
| `query --batch` | 旧包没有此命令，只录制三个独立问题 | 新版核对问题顺序、重排、单问缺失、重复 ID、越权路径、禁止写入、工作量计数、完整答案和含 LF 的 4096 字节逐页重组 |
| `impact`、`impact --patch` | v1 与 v2 分别验证。候选报告未执行，比较符改动检查通过。等长替换导入后未编辑的 [47,51) 调用改绑 | 禁止外部补丁写入。另编译运行，比较符改动后退出 22，导入改绑前后分别退出 42 和 41 |
| `fix`、`rename` | 预览只读。仅按本次复查结果修分号。局部完整计划可改三处，跨文件公开改名还需明确许可 | 逐文件核对精确字节。部分目标、分页、错误权限、硬链接、过期计划等须拒绝。冻结客户端另测并发新增文件后的回滚 |
| 普通 `build --json` | 默认 v1 在顶层给出 output 和 instances，显式 v2 放入 result | 继续运行相同脚本并检查泛型实参，执行本轮 main.exe，退出 42 且两流均空 |
| 带构建选项的 `build` | 带 `--linker lld --no-cache` 走驱动 v2，默认 seed，显式 selfhost 可单目标构建，显式 seed 可运行 | 默认自举，显式 selfhost 仍验证产物。显式 seed 返回 2 并提示迁移。另核对全目标计划、jobs、错误上限及发布状态 |
| `mir`、`verify --mir` | 默认 v2，显式 v2。旧包能校验 MIR | 核对 Invoke、参数权限、所有分页、错误表达式阻塞及陈旧游标。verify 要求校验成功 |
| `toolchain show/lock` | v2，show 只读。显式制锁为 format 1，锁中有 seed、native | 对照真实文件、来源及摘要。拒绝旧锁静默升级，检查迁移差异、显式升级备份及 format 2 的 lite、native，复测锁定构建 |
| `verify --diff/--random/--replay/--reduce` | 用户开发 ZIP 缺少 v06_diff.py，四条真实调用均退出 2 | 新版指明外部参考依赖，明确未验证。测试侧算法单独由 V 验证 |
| `verify --repro`、`verify --bootstrap --stage lexer` | 用户开发 ZIP 缺少 v06_repro.py 和 v06_bootstrap.py，均退出 2 | 新版使用隔离工程、当代新锁和本代工具执行。核对目标、比较明细和报告，不据此宣称整套自举 |

## 证据与限制

每轮独占 `target/v07/VO/<模式>/<运行号>/`。查看 report.json 的 state、first_difference、cases、commands、legacy。普通命令的 id 加 .stdout 或 .stderr 就是原始流。before 和 after 是相对路径到摘要的映射，输入原件按摘要置于 inputs。每个失败用例有 failure.txt。legacy/legacy.json 对应冻结的 tools/query_trials_v05.py 全部 34 项原测试，含逐次 argv、预期出口、运行目录、独立输入版本及首差异。原脚本的 A22–A26 编号属于 v0.5.0。续页、计划与诊断引用由当轮进程获取，负例会刻意传入旧凭据。

compare 为真的命令按旧客户端实际可见的字段逐项复核。保留数组顺序、字段类型和缺失字段的错误，允许新增对象字段。快照、诊断引用、计划标识按非空及后续使用结果验证，标准库版本按新版本验证。其他调用按源码位置、行为、预算、输出文件或拒绝原因独立判定。原始流始终保留。

退出 0 只说明本线调用通过。解释器只在验收侧启动。工具的实际进程树、文件访问、阶段来源、六目标事件协议全量比对、断电及底层回滚失败注入、完整重建、CI、历史维护任务全集和发布裁决仍由相关工作线另行给证。本线不修改清单、答卷、用户工程和版本选择。
