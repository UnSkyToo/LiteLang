# A59 双代兼容审计

外部独立验证，Windows x64，Python 3.11+ 和 Git。只在可信、已核准的本地阶段目录运行。自举和用户命令不调用本目录。先看[迁移判据](../../../tests/v08/compat/README.md)与[原裁判](../verify/README.md)。

~~~powershell
python -I -B tests/v08/compat/test_compat.py -v
python -I -B tests/v08/compat/test_provider.py -v
python -I -B tools/v08/compat/pair.py $Chain --subject $S --records $R2 $R3 --reference $C0Archive --suffix E0015 integer_suffix
~~~

- `$Chain` 含 BOOT 的 input.json、C2/、C3/。S、R2、R3 分别为独立核准的 input.json 和两份 record.json 的 SHA-256。先验证完整阶段、实际 EXE、父记录、父子锁、同一标准库原文、构建参数和顺序变化。来源审计仍须由 BOOT 与 VA 独立复验。
- `$C0Archive` 是[旧版核准的私有正常归档](../../../tests/v08/oracle/README.md)。只读旧工程的历史对照，不从 C0 填补缺失的本轮调用。缺省值使用本机原始归档。只含核心的开发链必须显式加 `--development`。
- `--suffix` 默认读取[已核准的判据](../../../tests/v08/compat/policy.json)。显式值必须一致，不能从命令行替换预期。首次未配置时取得的受阻记录另存。
- 每次生成新的 `target/v08/V/compat/<运行号>`。plan.json 固定判据摘要和输入。每代的 original.zip、original.json 保留原 169 次实跑和原判定，probes.json 记录额外探针，compat.json 分列旧警告、迁移、受阻与不兼容。完整汇总在 result.json。两代均满足独立判据且探针和工作量一致才返回 0。原版失败不会被覆盖。无汇总、非零退出或开发试跑均不得放行。
- 原始双流、私有程序、阶段记录和宿主路径仅供受控复核。公开报告仅引用摘要。整合方仍需复验 ABI、原生运行和优化、资源、当前工程、全部交付工具与新协议。

## A60 封闭接口

[封闭调度脚本](variant/closed.py)仅交给独立保管方使用。开发树不装载留出、变体补丁或裁判源码。只在授权的封闭环境运行以下命令。准备和复核使用各自新的空目录。

~~~powershell
python -I -B tools/v08/compat/variant/closed.py $PrivatePlan $ApprovedPlanSha256 $EmptyDirectory
~~~

私有计划是 JSON。所有路径使用绝对路径。source、criteria、lock、provider、kit_manifest 均为带 path、sha256 的对象。source 为 S 清单，criteria 为 V 清单，lock 为用于三次独立重建的同一父锁。kit 是工具链目录，kit_manifest 按相对路径列出工具摘要。executor 和 sealed 为已核准的留出执行器与判据摘要。custody.executor 和 custody.sealed 为授权批次内相应材料的绝对路径。provider 固定指向[本目录的适配器](variant/provider.py)，由调度器用当前 Python 的隔离模式启动。请在核准计划前从独立副本核对调度器和适配器。

1. mode 为 prepare 时还需 copy，指向仅含冻结源的独立副本。调度器核对全部输入，向保管方请求准备单点变体，复核原件未变。补丁仅在封闭环境交给重建方。
2. 重建方在相互独立的空目录从同一父代分别重建原版、单点变体和还原版。mode 为 verify 时，prepared 提供准备阶段 prepare.out 指向的 proof.json 绝对路径 path 及核准摘要 sha256。保持原证据相对结构，以便检查原始文件。runs 按 base、changed、restored 给出三份记录。各项含 path、sha256、subject、manifest、install，依次为阶段凭据、凭据摘要、对应输入摘要、输入清单和安装根。只允许准备记录指定的一个编译器源码成员改变。还原版必须从原输入重建。两入口逐一核对受审计凭据和生成物，拒绝复用相同文件。
3. provider 命令行依次为请求 JSON 路径、prepare 和输入根，或请求 JSON 路径、base 或 changed、EXE、独立摘要、工具链根。还原版使用 base 判据。请求绑定一次性编号、输入、程序及阶段。成功需退出 0、stderr 空、stdout 为单一 JSON，含原样 request、cleanup 为 true、status 为 prepared 或 passed、evidence 为本次私有目录中的相对文件名和 sha256。未确认清理、陈旧回执、缺失材料均中断。

每次调用在独立目录复核执行器及判据摘要，临时副本在调用后清理。原始日志、准备产物、运行文件、请求与回执都留在受控目录。使用者须单独提供进程及文件隔离，Python 隔离模式只限制模块搜索等解释器行为。只对外给出汇总与获准摘要。合成测试用公开的模拟执行器运行实际子进程，不构成真实变体验收。
