# v0.5.0 受限修改实验

对应 [A27 八组任务](../../docs/design/v0.5.0/acceptance.md)。这里保存任务、准入接口、计量与验收代码。只有独立会话的原始答复可以计入盲测。控制变体和以同一答复复验其他编译器时的结果分别标记为 controls 和 replay。

## 回放本版的 20 份真实答复

`blind/` 保存各轮实际读取的输入、原始答复、反馈和判定。运行 `python -I tools/trials_v05.py --lite target/release/lite.exe recorded --out target/v05/replay.json` 在新目录逐次复验原始判定。输出文件应为新路径。只在采集完新的独立试验后使用 `export` 封存记录，它不会覆盖已有文件。见[结果与成本](../../docs/experiments/v0.5.0-ai.md)。

## 准备与调度

在 Windows x64 仓库根使用 Python 3.11、已构建的 lite 0.5.0、MSVC 和同一份 LLVM。全局参数放在子命令前。默认编译器为 target/debug/lite.exe。以下示例使用新套件 study，prepare 遇到重名将停止。

~~~powershell
python -I tools/trials_v05.py controls
python -I tests/ai_v05/test_protocol.py
python -I tools/trials_v05.py --suite study prepare --arm plus base
python -I tools/trials_v05.py --suite study prompt pick-plus
~~~

调度者在不同的全新独立上下文中仅发送 prompt 的输出。调度指令若有变化，在 grade 时加 --prompt 和实际发送的 UTF-8 文本路径。不要在真实轮次中测试入口。需要单独准备某组时给 prepare 增加 --case 和任务名列表。每组使用相同的输入和隐藏断言。base 从 check 或 api 开始，plus 额外开放 type --why、ownership、适用的诊断解释和 context 等。并行编辑组两边都能看任务必需的原计划。

| 任务 | 手写行为断言 | 主要反例 |
| --- | --- | --- |
| pick、undecided | 核对 Pick 实例、运行值及后续赋值。意图不足时拒绝写入，独立运行两份提案 | 两个实例都返回 65，只有一个可直接写入 300 |
| loop | 空、单、多、重复输入的顺序和每轮移交内容 | break 编译成功且退出 42，少处理数据 |
| closure | 捕获权限与结束位置、阈值边界、调用次数、失败后外部状态 | 漏算抛错的调用，或把包含边界改为严格大于 |
| interface | 取自 DiagnosticSink 的精简约束链，核对 Counter、Builder、两层转调实例和 Full 出口 | 空实现、吞错、错误后继续写入 |
| broken | 先引入无关错误，再破坏 Get 调用，核对候选、转换、调用合法性及禁止构建 | 只因目标失败就删除声明，或允许非法调用 |
| budget | 提取 resolver 参数处理，另增 24 个坏正文，要求真正使用续页。运行重复开关、参数值、终止符、中文及重复输入 | 仅按期望类型替换成字符串常量 |
| race | 先验证旧诊断、游标和全目标计划在旧副本可用，再在等长导入改变后复核三种拒绝与所有原文字节 | 继续使用旧授权或误选同名声明 |
| reuse、transfer | 同一初始源码，分别验证写入复用和消息移交、AB 与 CD、复制和释放 | 互换两种可编译的实现，数据相同但存储契约不同 |

## 采集、判定与复验

~~~powershell
python -I tools/trials_v05.py --suite study grade pick-plus reply.txt --thread ACTUAL_THREAD_ID
python -I tools/trials_v05.py --suite study replay pick-plus
python -I tools/trials_v05.py --lite target/release/lite.exe --suite study replay
~~~

- 记录位于 target/v05/ai-design/套件名。manifest.json 固定编译器版本与 SHA-256、原始文件、指令、白名单及各页内容。entry 只有本轮可见材料，ask.py 只接受单个命令名。所有返回内容来自准备时在不同目录真实调用的编译器或规定的源码。next- 请求须先读上一页。reads.jsonl 保留命令、时间、成功和拒绝、输出字节和摘要。每轮顺序调用，命令行参数不能提供路径或写入授权。
- 使用 gpt-6.3-astra、high 时保留默认参数。其他设置须显式记录 --model 和 --effort。按原始 UTF-8 计量，包含 LF。首屏总量含任务、可见源码、替换槽说明和首个 JSON，指令字节单列。JSON、直接源码、额外读取与总输出分别统计，重复请求也计入。check_rounds 只计受测者看到的 check 首次请求及重查，续页和验收器检查另记。不计聊天界面、平台指令、内部消耗。外部 shell 可绕开入口，调度者需限制工具并审查完整日志，标识额外输入和污染。
- 保存原答复后执行 grade。首轮封存入口，按原始快照的槽区间生成 ChangeSet，复核 impact --patch 和磁盘不变，另在副本检查、构建、执行。原生测试需要 --no-gc --test-runtime。脚本保留原答复、候选、诊断、影响、退出、标准流、运行库计数及首个差异。纯审查任务不对原快照实施修改。首次结果始终留在 grades/轮名/attempt-01。需要追问时保留整段额外输入并传 --feedback 文件名，提供基于初始源码的完整新答复。工具故障记为未判定，不能当作答错。
- 自动判定覆盖结构化字段与执行结果。调度者还需看 reason 是否说明实际影响、遗漏、选择依据与成本边界，确认独立性和未越权。先比较通过情况，再比较不同工具的读取量和检查轮次。replay 单独写到 replay-* 目录，核对原始指纹、所有已记录尝试和最终结果。省略轮名时要求已准备的每个任务至少有一组真实答复，未调度的另一工具模式列入 skipped。归档时连同 manifest、输入、各轮 entry、原始答复和报告保存，严禁把重放计为新作答。

## 探针能说明什么

[存储探针](hidden/storage.c)只在本组程序原来的四个 Count 位置读取底层地址、两字节内容和列表复制计数。用编译器生成的 list.c 单独编译探针，保留普通程序并核对两个程序的返回值和运行库计数。只比较同时有效的存储。复用任务要求第一个快照独立，第二次写入仍用原存储。移交任务要求两份消息各沿用其原存储，列表复制计数为零。退出 live=0 说明本次统计的分配无残留。无法推出任意长度下分配器搬移、系统级复制、逐步析构次序或其他程序的行为。测试允许的入队与准备操作限于任务提供的两种入队接口和清空或新建缓冲区。
