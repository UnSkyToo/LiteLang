# v0.6.0 原生行为对照

从仓库根目录运行 [v06_oracle.py](../../../tools/v06_oracle.py)。无参数只做语料与判定器自测。Windows x64 运行测试需要可用的 LLVM 工具、运行库、MSVC 与 SDK。使用独立 native 时，先在 x64 开发环境设置 `LIB`、`LITE_LINK` 和 `LITE_TOOLCHAIN`。下面假定两份可执行文件位于当前目录。

```powershell
python -I tools/v06_oracle.py
python -I tools/v06_oracle.py --lite .\lite.exe --native .\native.exe --work target/v06/oracle --case boundary
python -I tools/v06_oracle.py --lite .\lite.exe --native .\native.exe --work target/v06/oracle --probe
python -I tools/v06_oracle.py --native .\native.exe --work target/v06/oracle --mir-opt off --case layout --case gc
```

- 默认 dev。用 `--profile release`、`--profile size` 单独切换到 O2、Oz。探针单独用 `--probe`，只给产物进程设置列表与文本计数环境变量。`--mir-opt on|off` 仅传给 native。保持其余变量相同，逐项重跑。
- 仅提供一个程序时记录单端结果。给历史种子加 `--legacy` 使用 JSON v1。这不会改变手写标准，原版没有新驱动库，E0203 和 E0501 的旧行为也应暴露差异。可用 `--case` 指定组或单例，重名时选整组。
- `--holdout FILE` 在揭示留出输入时加入独立冻结的 JSON 变体。每项指定基例、唯一替换锚点、新文本、退出码和完整输出，可带文件名、参数、输入、列表计数和文件十六进制内容。仅对可信的源程序启用，驱动将实际执行成功构建的程序。
- stdout 为一个 JSON 对象。退出 0 表示所选范围通过，1 表示失败或分歧，2 表示参数或工具问题、超时、尚未支持或无法完成验证。自测与单端结果不计双端验收。

## 手写依据和边界

[程序表](oracle_cases.py)独立写出退出码、原始流、文件、诊断字节区间、关联与资源责任。每次先读源文件并展开变体，两端各自在新目录编译同一组字节。语料复用 [examples](../../../examples) 和 [checker 手写源码](../../checker/hand)，不读它们的输出记录。期望与证据在构建目录外。禁止把新输出灌回期望。

| 组 | 会暴露的错误 |
| --- | --- |
| add、boundary | 固定返回 42，漏查未调用函数，短路时多调用 Step，失败时进入 Add，移交后继续使用 b |
| flow、resources | 改变副作用顺序，错误退出循环，混淆两层 Option，提前回退，错误交接、覆盖、部分构造与快照 |
| diag | 四项裁定及中文、补充字符、CRLF 变体。CLI 核对拒绝、主区间和关联，受阻状态另用类型事件验证 |
| layout、batch | 空元素、尾填充、数组步长、失败前写入丢失、静态分派或取址漏实例、借用环境逃逸 |
| gc | 空句柄误链接，嵌套临时根丢失，堆字段清扫错误，回边漏弹根，优化绕过禁用 GC |
| scanner、lexer | 真实模块的成功和失败游标、无转义早退、错误转义、Unicode、递归插值、非法输入、写管道失败 |
| driver | 二进制读写、短前缀、同名冲突、撤销、消费后重用、用自身回显参数和双流、超时前的就绪消息 |

普通运行完整比较 stdout、stderr 和退出码。关闭匿名管道读端的写入失败要求单条 Windows 错误。探针另验 CRT 输出的有序 CRLF 记录、计数范围、释放后存活量和指定用例的逐项计数。不同后端的分配次数允许不同。进程例在空环境运行同一 exe 的子命令，探针版子程序的分配报告也须完整。程序工作目录独立，检查预期文件名和全部字节，禁止多余文件。

## 逐边应当看到的行为

自测还对首页输入和互换谓词的查找程序做有限求值，独立复核手写次序与退出码。下列责任需要结合 MIR 与探针复核。

| 路径 | 顺序与清理者 |
| --- | --- |
| boundary 无参数、一个参数、两个参数 | 空输入跳过 Visit 和 Step，From 接管 b，空列表不取下标。一个参数先预留 b，Step 失败后撤销，Compute 清理 b，不进 Add。两个参数激活写入，From 接管 b，先保存返回值再释放 values |
| cleanup-0、cleanup-1、cleanup-2 | 先移出 b 至 Run 的待交接位置，再调用 Step。仅第二例由 Run 在实参失败时清理。另两例 Take 在进入时接管，分别在返回与抛错时清理 |
| partial、jump | Make(2) 失败只清理已完成的第一个元素与部分列表，不调 Make(3)。循环每轮先结束 b，continue 才能推进，break 后再释放外围临时列表 |
| snapshot、bind、self-assign | 独立快照先释放 xs 再释放 b 的存储。共享绑定先结束 ys 再结束 xs。自赋值先保留右侧句柄，再释放旧值，退出时释放新句柄 |
| nested、heap、roots | 第二次分配时保护首个 Leaf，构造 Pair 时保护两个 Leaf。环中分开追踪 Next 与释放 Label、Values。为 Link 右侧分配时保护 cell，continue 与普通回边均结束当前轮的根 |
| lexer 写失败 | 成功构造临时字符串后由调用方借给 io.Write。写错误边先结束临时值，再逐层传播 Output。已移交的构建器不再持有同一缓冲区 |

`summary.json` 与 stdout 同形。`plan.json` 记录编译器摘要、配置及命令。每个样例的 `expected.json` 记录来源摘要、手写条件和操作说明，stdin 和文件内容按十六进制保存。每端 `build/` 保留源码及实际产物，`compiler/`、`run-N/` 留存原始输入、两路输出和命令，`cwd-N/` 保留外部文件，`result.json` 给出最先发现的差异。字节序和两路输出分别判定，不推断跨流时间顺序。

[验收清单](../../../docs/design/v0.6.0/acceptance.md)中的逐边责任、根栈、平台 ABI 双向读写、进程树回收、拒绝时工具未启动和隔离复建各需专门证据。`path` 是手写的控制流和清理责任，运行时探针只能验证可见后果。这里不执行非法 MIR，不以退出码、存活总数或编译器自报通过代替这些检查。
