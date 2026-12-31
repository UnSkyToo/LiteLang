# 测试运行器的独立检查

此工程登记 15 项，包含故意失败和不退出的用例。请在 Windows x64、PowerShell 7 和已准备平台工具的环境中，从仓库根用已核对的开发 SDK 运行。脚本只修改 `target/v08/TR/verify` 下本次新建的副本。

```powershell
& ./tools/v08/runner/verify.ps1 -Kit $kit -Coverage
```

`-Compiler` 另编译并执行真实编译器的测试工程。开发期按集成负责人安排串行执行该项。脚本保存原始参数、输出、退出状态、首差和每轮归档。独立检查读取子程序写出的起止时刻，确认双作业有重叠、单作业及同名资源无重叠。检查还包括工作目录隔离、嵌套进程超时、取消、输出截断、失败后的重试和重复、缩减与重放。时钟跳变会使区间检查失效，应保留现场复查。

## 单独复查

```powershell
$lite = Join-Path $kit 'lite.exe'
$project = 'tests/v08/runner/lite.toml'
& $lite test --project $project --list --json
& $lite test --project $project --filter Parallel --jobs 2 --json
& $lite test --project $project --filter FailOnce --retry 2 --json
& $lite test --project $project --property Counterexample --cases 3 --sample 1 --json
```

`FailOnce` 获得清单中的安全重试授权。第一次断言失败、第二次通过，整轮仍失败并标记不稳定。换成未授权的 `Assertion` 应拒绝重试。`Counterexample` 的原例为 20，最小已知失败输入为 1。候选 0 在定义域外，不能替代原失败。

```powershell
& $lite test --report $runId --json
& $lite test --rerun $runId --json
& $lite test --replay "$runId.1" --json
```

从原工作目录查询。运行 ID 见 `runId`，尝试编号从 1 开始。`--report` 只读历史汇总，返回当时的成败。`--rerun` 用当前项目重新执行原参数。`--replay` 仅接受失败尝试，先从当前项目重新构建，再核对保存的输入、生成入口、工具链、程序和原例。原输入或旧证据缺失会受阻。成功复现断言失败仍返回 1，结果中 `unstable` 为假。返回 2 表示参数、计划或证据校验等操作失败。不要从不可信项目加载记录或运行测试。

单例 30 秒、整轮 30 分钟，`--timeout-ms` 和 `--budget-ms` 只能调低上限。每路捕获 1 MiB，原字节分文件保存。默认一个作业，最多两个。双作业成对启动，独占资源及同名资源串行，属性样本逐个隔离。传入 `--cancel-file FILE` 后创建该文件可请求停止分派，工作进程可检查 `LITE_TEST_CANCEL` 指向的文件。宽限 2 秒后强制终止，平台最多用 5 秒确认回收。进程隔离不提供安全沙箱。

归档位于当前目录的 `.lite/test-runs/<runId>`。每轮保存原始构建与输入副本、每次尝试的结果、输出、重放清单及可用的属性和覆盖记录。大工程反复运行时请预留磁盘空间。报告需要完整写出并回读，默认解析上限为 16 MiB 和 262144 个 JSON 值。归档摘要可用于发现不一致，不能代替来自可信来源的发布签名。
