# 检查器的独立手写样例

输入取自[版本首页](../../../docs/design/v0.5.0/README.md)、[语言规则](../../../docs/design/v0.5.0/language.md)、[类型事实](../../../docs/experiments/type-facts-v0.4.0.md)、[错误早退](../../../docs/experiments/ownership-flow-v0.4.0.md)等已评审样例和独立变体。期望依据规则编写。禁止用任一程序的输出刷新期望。旧程序仅用于复现差距。

## 从仓库根复查

```powershell
python -I tools/checker_hand.py --self-test
python -I tools/checker_hand.py --list --tag A13
python -I tools/checker_hand.py --old target/v05/old/lite.exe
python -I tools/checker_hand.py --case box --events tests/checker/hand/box/expected.jsonl
```

最后一条只演示部分字段的匹配。离线检查也会注入缺项、重复、错序、越界、切开 UTF-8、伪造成功、残留绑定、错误提升、漏打输出和资源泄漏。以下是与待测程序联调的独立入口，均需预先准备对应程序。

```powershell
python -I tools/checker_hand.py --case box_other --case box_args --checker selfhost/.lite/checker/checker.exe --reference target/debug/checker-reference.exe
python -I tools/checker_hand.py --tag A15 --lite target/debug/lite.exe
python -I tools/checker_hand.py --tag A16 --lite target/debug/lite.exe --native
```

- `--case` 和 `--tag` 均可重复，各自取并集，两组之间取交集。省略筛选时跑全部。只给 `--events` 时要选定单例。直接传二进制以保留标准流的原始字节。
- `--old` 只跑旧的 `check`、库的 `api` 和有指定差距的 `definition`，验证历史结果。它与新版入口互斥。旧版因语法失败不能证实新版应有的类型错误。
- `--checker` 和 `--reference` 分别从独立副本读取源码，复核明细、仅汇总、标准流和退出码。默认跑两次，调换文件创建顺序并比较原始输出。`--repeat N` 可改变次数。文件模式下不能强迫底层文件系统改变枚举顺序。
- `--lite` 比较 CLI v1 的 `check` 输出。加 `--native` 才运行 `build --test-runtime` 及成功产物。默认传 `--no-gc`，标明 `gc: true` 时省略。反例要求构建失败且不留下可执行文件和 LLVM IR。无入口库 `gc_unknown` 按[库分析入口](../../../docs/design/v0.2.0/implementation.md)运行 `lite api main.lite --no-gc --json`，两个 checker 的文件模式另传 `--library`，不构建该库。
- 每次调用程序都在 `target/v05/checker_hand/` 下新建目录，保留输入、命令参数、标准流和退出码。遇到首个差异即停止并写 `difference.txt`，可用同一命令和 `--case` 单独复查。

## 比较范围

[cases.jsonl](cases.jsonl) 每行对应一个目录。`main.lite` 是入口，位置为未规范化 UTF-8 字节、左闭右开。目录内的 `expected.jsonl` 是[类型事件 v1](../../../docs/design/v0.5.0/checker.md)的手写字段断言。每行必须恰好命中一次，不能多个断言共用一行。对象递归比较所列字段，布尔值与数字分开。数组按顺序精确比较，诊断的 `related` 要求包含列出的相关位置。汇总唯一且在末尾，实际错误计数须等于诊断行数。

| 字段 | 如何解释 |
| --- | --- |
| `absent`、`ordered` | 禁止出现的事件子集、需保持相对次序的事件族。预留早于激活或撤销，忽略的资源按字段声明逆序清理 |
| `$execution: true` | 用在禁止执行的 `CallEdge` 上。仅排除明确标为 `kind=address` 的取址边。实际调用和缺失种类的同目标边均使检查失败 |
| `cause`、`$within` | 前者是给人复核的失败原因。已有稳定编号和精确位置时直接断言。新规则未规定唯一编号时，要求源码诊断和给定定位。标有 `$within: true` 时，主区间须包含在给定语法片段内。语义反例不能凭语法错误通过 |
| `gap` | 只给旧版使用。记录语法、错误码、旧定义定位状态或仅选首个契约的行为 |
| `run` | 正例的执行约定，缺省代表源码错误。检查退出码、标准输出原始字节、测试运行库 stderr、分配和存活数。可另指定 GC 探针、文件输入、链接对象、I/O、效果和 IR 正则 |
| `allocation_control` | 同条件构建独立手写对照，要求分配次数不超过对照。没有列表的重复借用另测零分配。总次数不能证明单个对象的存储位置、复制量或逐资源释放次序 |

这些断言只覆盖手写观察点。完整字段见[类型事件协议](../protocol.md)。`box` 的调用与转换沿用协议示例。调用用 `type_arguments` 表示方法自身实参，`receiver_type` 保留所属类型实参，`contracts` 保留按声明位置排列的契约。`reader_explicit` 在同一处 `reader.Read()` 上分别核对 `Call` 的接口声明和 `CallEdge` 的实际实现。`batch` 中第一个形参的模式为 `mut`，相应的 `Access.mode` 为 `borrow_mut`。

捕获的 `declaration` 指向外部绑定。循环移交在 `Access` 保留布尔值 `backedge`。清理以 `owner`、`path`、`exit` 区分责任、来源和出口。不同失败分支的静态清理计划可以同时存在，实际走到的分支由各自的运行输出复核。`Summary.blocked` 只统计未解决的 `Binding` 行。`gc_unknown` 的间接目标未知由 `Effects.status=blocked` 和 `E0501` 体现，该库没有未解决的成员绑定。

完整事件格式和两端全量对照、类型池内部哈希碰撞与跨池下标拒用、冻结工程和真正隔离的留出测试仍须单独验证。公开的 `holdout` 样例可反复回归，不能据此宣称完成未公开的盲测。
