# S 线开发验证

## A24

从仓库根目录使用 PowerShell 7.4 或更新版本。以下路径指 G 交接的 M1 开发包，正式复验换成同一候选的实际工具和输入。编译输出以报告为准。诊断与测试命令需要新的空目录名。

```powershell
$kit = (Resolve-Path target/v08/G/m1/01/C1/install).Path
$dir = (New-Item -ItemType Directory "target/v08/S/check/$([guid]::NewGuid().ToString('N'))").FullName
Copy-Item sdk "$dir/sdk" -Recurse
& "$kit/lite.exe" build --project "$dir/sdk/lite.toml" --target codec --profile dev --linker lld --jobs 1 --no-cache --no-gc --json > "$dir/build.json"
if ($LASTEXITCODE -ne 0) { throw 'build' }
$exe = (Get-Content "$dir/build.json" -Raw | ConvertFrom-Json).output
& ./tools/v08/codec/check.ps1 -Codec $exe -Destination "$dir/judge"
& ./tools/v08/codec/private.ps1 -Lite "$kit/lite.exe" -Destination "$dir/private"
```

`check.ps1` 是独立裁判，保存可执行文件摘要、原始输入、命令参数、预期、输出和退出码。先验证版本、手写向量和预算，再运行受控计划、核对原始事件、重放并注入错误。独立计算使用 .NET 大整数和 SHA-256，种子 42 的两份字节应为 3e、50。`private.ps1` 独立核对私有构造诊断。开发实测与封板候选分别记录，不能继承通过状态。

对已有完整路由和配套 codec.exe 的 SDK，再运行 `& ./tools/v08/codec/routes.ps1 -Kit target/v08/G/pilot/sdk01/C1/install -Destination "$dir/routes"`。公开签名变更缺少许可、静态质量检查缺少行为证据时，命令应返回 1。读写响应两次后，阻塞事实和扩展字段仍需可复查。

### 原生使用

```powershell
& $exe roundtrip tests/v08/codec/result.json
& $exe run tests/v08/codec/plan.json 42 "$dir/events.jsonl"
& $exe replay tests/v08/codec/plan.json 42 "$dir/events.jsonl"
```

- `roundtrip FILE [MAX_BYTES]` 按 schema 解码并写出一个完整记录，默认 16 MiB，计末尾 LF。所有写入先在内存中完成。输出预算小一字节时拒绝并报告 bytes，stdout 为空。输入由 `std.json` 验证。未知版本、解码后重名、缺字段、错误类型和溢出分别给出错误码、JSON Pointer 和原始 UTF-8 半开区间。编码错误没有输入位置。
- `run PLAN SEED REPORT` 只接受 [演示计划](../../../tests/v08/codec/plan.json) 的语义内容。不能传入外部程序、改变测试名或授予重试。仅从 `env.ExecutablePath` 在新临时目录启动自身 echo，参数是两位小写十六进制，环境显式为空。父进程逐字节比较标准输出，要求标准错误为空、未截断、正常退出 0、进程回收与临时目录清理成功。每路上限 1 MiB，超时 30 秒。单例 ns 计进程运行调用，含启动与捕获，不含读写报告。
- 只新建文件。每次写入至多 17 字节，刷新后提交。提交失败、发布后清理失败、短写和放弃失败保持可区分。发布后再启动只读子进程逐字节读回，主进程同时按 23 字节分块读取，两者独立检查后比较汇总和原始文件摘要。读回失败不会删除已发布的证据。两份输入与运行结果后必须有唯一汇总，单行含 LF 限 4096 字节。每条重放记录携带计划原文与当前 EXE 的 SHA-256。汇总含 QPC 频率和四条事件规范字节的 SHA-256。摘要仅用于当前输入的复查，不授予执行权限。
- `replay` 按 7 字节读取，先检查程序、计划、种子、生成器、样本序号、原字节、汇总、行尾和原结果。重新派生只用于核对，执行时传入记录中保存的输入。再次核对程序输出，时间无需相同。失败返回非零，不得把缺汇总的部分记录当成功。
- 命令正常退出 0，输入不合约或演示失败返回 1，无法输出返回 2。仅内部使用 echo 和 inspect 两个固定子命令。

### 下游模块 protocol

`ReadX(json.Value)?` 和 `WriteX(X value, int maxBytes)?` 均抛出 `json.Error`。闭合记录通过静态接口 Record 直接写出，UTF-8 键升序，无空白，数组保序，转义沿用 std.json.Quote。i64/u64 均为无前导零的十进制字符串，时间单位 ns，频率 Hz，内存字节数。通用响应扩展中的数字保留原文。示例见[手写向量](../../../tests/v08/codec)。

| 类型 | 版本 | 边界 |
| --- | --- | --- |
| TestPlan | lite.test-plan/1 | 用例 ID 不重复，retrySafe 缺省 false，只有 true 时打印。空 output 仅表示没有执行文件 |
| TestResult | lite.test-result/1 | 九种状态，passed 要求回收完成。退出 42 也可以符合独立期望。stdout 和 stderr 由调用者决定为文本或受控附件引用 |
| ReplayManifest | lite.replay/1 | 程序、计划、判据都是证据身份，inputHex 为原字节，空输入与缺失有别 |
| BenchmarkResult | lite.benchmark/1 | 频率和操作数为正，样本非空，peakBytes 为 null 表示未采集 |
| QualityReport | lite.quality/1 | 读取 M 的命令、是否完成和各项规则结果，原样保留清单、策略和扩展的语义信息。quality 的缺项和 release 阻塞不可宣称通过 |
| AgentRequest | lite.task/1 | task.plan 与 task.verify 各有独立载荷，未知字段拒绝，constraints 中两个布尔量均可省略，权限由宿主重新判断 |
| AgentResponse | lite.agent/1 | 读取 AG 的共同响应头或早期失败，保留扩展和操作专属结果。不能由外部构造器恢复写入凭据 |

开放响应必须由对应 Read 函数验证，持有原始 json.Value 将保留源文档和行表。重编码需要规范化完整文档后检查字节数。不能用通用响应解码替代具体操作的身份检查。

## X06 独立实验

```powershell
$probe = & ./tools/v08/codec/probe.ps1 -C0 target/v08/BOOT/recover/01/C0 -Destination "$dir/probe"
& ./tools/v08/codec/x06.ps1 -Generator $probe -Kit $kit -StdJson target/v08/G/m1/01/input/std/json.lite -Destination "$dir/x06"
```

独立 C0 可读探针使用 metadata.RecordPlan 检查同轮快照、构造权限、名称冲突和载荷。范围仅为 model.Ticket 一份普通记录，支持公开的 string、int、bool 字段。字段顺序用于构造和 required 数组，键顺序用于输出和 Schema。生成两次并比较字节，逐项更换标准库原文、展开和类型声明检查过期，再编译真实展开，与手写读写及预先写定的 Schema 字节对照。实验依赖外部传入的可信工具和对应 std.json 原文，工具与原文的首次配对由 BOOT 的阶段凭据验证。两代复验要用各代输入分别运行。无正式派生语法、无自动注册，不进入日常构建。
