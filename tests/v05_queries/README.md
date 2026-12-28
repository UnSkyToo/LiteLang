# A22–26 查询与写入保护黑盒验收

从仓库根目录运行。使用 Windows x64、Python 3.11、候选版 lite 和项目已有的 LLVM 工具链。所有修改、链接和小程序构建均在新建的测试副本中完成。

```powershell
python -I tools/query_trials_v05.py --lite target/v05/seed-c.exe --out target/v05/queries-independent/run
python -I tools/query_trials_v05.py --lite target/v05/seed-c.exe --out target/v05/queries-independent/recheck --case A24_conflict_pages
```

`--out` 可指定证据目录或汇总 JSON 路径。每轮保留独立目录、二进制摘要、原始输入、命令、退出码和两个标准流。失败时查看该轮 first-difference.json 及用例目录的 failure.txt、repro 和编号输出。带诊断引用、游标或计划的请求应按顺序重放，使用新进程计算的引用。并发和硬链接用例需通过 --case 重建环境。缺少硬链接权限或未观察到预期回滚均计失败。退出 0 表示所选用例通过，退出 1 表示存在差异或程序在运行期间发生变化。

| 范围 | 依据和独立判定 |
| --- | --- |
| A22–23 | [查询契约](../../docs/design/v0.5.0/type-queries.md)和[语言规则](../../docs/design/v0.5.0/language.md)。手写原始字节区间、类型、转换、契约来源、目标实例、权限与回边。分别核对文本、JSON 和相关命令 |
| A24 | [旧工程](../fixtures/v04/README.md)三目标副本的错误实参。按 stdout 原始字节含 LF 计量。另测 96 个独立错误、分析上限、续页、单项过大、过时与重复冲突 |
| A25 | [迁移规则](../../docs/design/v0.5.0/migration.md)及[候选实验](../../docs/experiments/type-queries-v0.4.0.md)。内存比较后，独立构建运行 Pick、循环、输出反例，并检查后续写入 300、处理输入数和退出存活块 |
| A26 | [修改保护](../../docs/design/v0.4.0/context.md)和[回滚](../../docs/design/v0.3.0/fix.md)。观察首个分号落盘后并发新增目录成员，要求拒绝提交、撤销已写内容并保留新文件。覆盖独占打开失败和最终复核失败。CLI 未提供底层读错误注入，单次回读 I/O 异常需另用事务测试验证 |

v2 的多目标类型查询核对 `by_target` 的键、记录内的 `target` 和各目标实际实例。每页含终页都按受阻明细重新统计 `blocked_by_reason`、`blocked_by_target` 的返回数，检查返回数与省略数之和等于该组总数。逐条检查语义修法的适用级别和影响。E1002 须提示调用者选择，不能给出编辑。

测试只调用公开 CLI 和当前副本生成的程序。结果中仅复用分析快照、输入指纹、引用、游标、计划等请求参数。分页与不限预算结果还要分别满足手写语义要求。此组不替代独立检查器对照、Rust 内部测试或 A27 盲测。
