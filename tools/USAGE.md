# LiteLang 0.7.0 for Windows x64

完整解压开发包 `lite-0.7.0-windows-x64.zip`。在含 `lite.exe`、`native.exe`、`toolchain/`、`examples/` 和 `selfhost/` 的根目录打开 PowerShell 7。下列命令无需联网、Python、Rust 或 Cargo。`SHA256SUMS` 列出包内文件的 SHA-256。另一个包 `lite-samples-0.7.0-windows-x64.zip` 含九个原生程序，包含第五个自举工具 `native.exe`。样例包能直接运行程序，编译源码还需要开发包的工具和运行库。

使用安装切换脚本登记的目录保持只读。要重建包中的程序，请复制整包到可写的临时工作区操作。开发包中的 `builders.txt` 将完整入口与最小入口配对。安装、显式升级用户锁及整版回退见[迁移手册](../docs/design/v0.7.0/migration.md)。

[六目标复建步骤](../docs/design/v0.7.0/rebuild.md)给出上一版输入、两个 C 平台辅助程序、每代的锁和命令。比较基线固定为 release、speed、LLD，禁用缓存、追踪 GC 和调试信息。

## 先查一次调用

```powershell
.\lite.exe --version
.\lite.exe query --batch examples/questions.json --json --json-version 2 --max-bytes 4096
.\lite.exe check examples/batch.lite --no-gc --json
.\lite.exe type examples/batch.lite --span 596..648 --why --max-bytes 4096 --json
.\lite.exe ownership examples/batch.lite --offset 615 --json
.\lite.exe fix examples/batch.lite --json
```

`check`、`api`、查询与修改预览只需 `lite.exe` 和相应输入。`batch.lite` 用 `Batch<int>` 的方法 `ReportTo<borrow S>` 遍历列表。`type --why` 选中整个调用，查 `T = int`、`S = Total` 和 `Sink<int>` 约束。`ownership` 选中 `total`，核对调用期间的独占写借用及 `limit` 的只读捕获。改为 `let total` 应报 `E0201`，删除 `[limit]` 并保留使用应报 `E1702`。检查与预览不会运行程序。

坐标按未改动的 UTF-8 原始字节从 0 数，换行是 LF。`--span` 的右端不包含在内，与 `--offset` 二选一。文件入口不搜索清单。项目查询需显式指定 `--project`，定位时的 `--file` 相对于清单目录。

## 从失败的检查继续查询

```powershell
.\lite.exe explain E0501
$report = .\lite.exe check examples/cycle.lite --no-gc --json --json-version 2 | ConvertFrom-Json
if ($LASTEXITCODE -ne 1 -or $report.diagnostics[0].code -ne "E0501") { throw "expected E0501" }
$ref = $report.diagnostics[0].diagnostic_ref
.\lite.exe explain examples/cycle.lite --no-gc --diagnostic $ref --json
.\lite.exe context examples/cycle.lite --no-gc --intent fix --diagnostic $ref --max-bytes 8192 --json
```

通用规则查询不读取项目。其余三条命令都针对禁用追踪 GC 的共享环，预期退出 1，保留可确认的事实。`diagnostic_ref` 绑定版本、快照、目标和分析选项。换文件、改依赖、改变目标或去掉 `--no-gc` 后重新检查。数字 `id` 只在本次报告中有效。

- `type`、`ownership`、`explain`、`context --intent fix` 的 JSON 使用 [v2](../docs/design/v0.5.0/type-queries.md)。旧命令的 `--json` 默认 v1，另加 `--json-version 2` 切换。新入口拒绝 v1。
- 分别看 `resolution` 是否命中、`coverage` 分析了哪些目标、事实是 `known / error / blocked / unchecked` 中哪一种，以及 `page` 展示了多少。`--max-bytes` 计算 UTF-8 输出，包含末尾 LF。看到 `page.next_cursor` 可在相同命令上加 `--cursor` 和该值，保留原预算。正常分页不改变检查结果。
- 完整成功退出 0，源码错误或所需事实不完整退出 1，工具或参数错误、陈旧引用、无效游标和预算不足退出 2。预算过小时按 `required_bytes` 调大预算并重新查询。

例如，按每页 4 KiB 读取 `total` 的权限证据。只要返回新游标就继续，页数随证据量变化。

```powershell
$query = @("ownership", "examples/batch.lite", "--offset", "615", "--max-bytes", "4096", "--json")
$next = @()
do {
    $reply = .\lite.exe @query @next | ConvertFrom-Json
    if ($LASTEXITCODE -or !$reply.page.returned) { throw "ownership query failed" }
    $reply.result.accesses
    $next = @("--cursor", $reply.page.next_cursor)
} while ($reply.page.next_cursor)
```

## 审查修改

```powershell
$plan = .\lite.exe rename examples/batch.lite --offset 518 --to minimum --json | ConvertFrom-Json
if ($LASTEXITCODE -or !$plan.changeset) { throw "preview failed" }
$plan.changeset.files
$patch = New-TemporaryFile
try {
    $plan.changeset | ConvertTo-Json -Depth 20 | Set-Content -LiteralPath $patch.FullName -Encoding utf8NoBOM
    .\lite.exe impact examples/batch.lite --patch $patch.FullName --json --json-version 2
} finally {
    Remove-Item -LiteralPath $patch.FullName
}
```

预览应同时改名 `limit` 的声明、捕获项和回调体引用。此例只把 ChangeSet v1 写入临时文件。`impact --patch` 在内存中比较两侧检查状态、诊断、类型、权限、成本和未知差异。`result.behavior_verified=false` 时仍须实测行为。

```powershell
.\lite.exe check --project selfhost/lite.toml --all-targets --no-gc --json
.\lite.exe api --project selfhost/lite.toml --target parser --json
.\lite.exe definition --project selfhost/lite.toml --target lexer --file src/cmd/lexer/main.lite --offset 4479 --json
.\lite.exe references --project selfhost/lite.toml --all-targets --symbol syntax.scanner.Next --json
.\lite.exe context --project selfhost/lite.toml --all-targets --symbol syntax.scanner.Next --intent change-signature --json
.\lite.exe rename --project selfhost/lite.toml --all-targets --symbol syntax.scanner.Next --to Advance --json
```

`Next` 改名预览要覆盖六个目标、声明和所有调用，留意新增的名称查询、类型查询和改名模块。只选 lexer 仅有 1 个调用点。项目写入前复核全部目标、完整编辑及外部调用者。`rename` 应用时在原命令上追加 `--apply --plan-id` 及同版预览标识，公开函数还需 `--allow-public`。`fix` 默认预览，`--apply` 只应用重新验证过的自动修复。分页和外部候选不能授权写入。见[变更流程](../docs/design/v0.4.0/context.md)和[修复与回滚](../docs/design/v0.3.0/fix.md)。

## 从源工程重建与复验

原生构建需要 MSVC x64 Build Tools、CRT 和 Windows SDK。在 x64 开发者 PowerShell 中执行，确保 `link.exe` 和 `LIB` 对应同一安装。`toolchain/bin` 提供固定的 LLVM 20.1.8 和备用 LLD。`toolchain/lib` 包含预编译的普通库、探针库和单独的追踪 GC 库。检查与类型查询无需上述工具。日常构建不调用 Python，也不编译 C 文件。

```powershell
.\native.exe --version
.\lite.exe toolchain show --json
.\lite.exe toolchain lock --project selfhost/lite.toml
if ($LASTEXITCODE) { throw "toolchain lock failed" }
$result = .\native.exe build --project selfhost/lite.toml --target lexer --no-gc --profile release --locked --reproducible --no-cache --json --json-version 2 | ConvertFrom-Json
if ($LASTEXITCODE -or !$result.ok) { throw $result.message }
$result.output
.\lite.exe mir --project selfhost/lite.toml --target lexer --file src/cmd/lexer/main.lite --offset 2305 --why --max-bytes 4096 --json
.\lite.exe verify --mir --json
```

`toolchain lock` 写入清单旁的 `lite.toolchain.lock`。`--locked` 在执行前核对所选端及其需要的工具、库和 SDK。工具版本或内容有变更时，先核对来源再更新锁。`--backend selfhost` 委托同版 `native.exe` 处理单目标。遇到不支持的能力会报告失败。不带此选项的完整 `lite` 支持单目标与工程构建。旧 `--backend seed` 在新入口退出 2。默认路径不会回退。

```powershell
.\lite.exe build --project selfhost/lite.toml --all-targets --jobs 2 --profile dev --plan --why --json
.\lite.exe build examples/batch.lite --no-gc --profile release --optimize size --timings --why --json
.\lite.exe build --backend selfhost examples/add.lite --emit mir --no-gc --json
```

`--plan` 只读。显式配置的构建在 `.lite` 下分代发布，请取本次成功报告的 `output` 或 `outputs`。`--emit llvm-ir` 和 `--emit obj` 在相应阶段停止。`dev` 默认不加模块优化，机器等级 0。`release` 使用 O2 和机器等级 2，`size` 改用 Oz。`--debug lines` 另产出匹配的 PDB。`--no-cache` 禁止产物缓存读写，`--reproducible` 要求可复现的链接。写入失败后先查 `publication` 和 `cleanup`，避免误用旧代。开发用的差分、随机、缩减及外部审计需要单独的验证环境。正常重建由 `lite` 调度。

若要在独立的工作区副本用 LLD 验证全部目标，先查看原锁并明确选择链接器。下列命令在没有项目锁的干净副本中执行。已有不同锁时按迁移手册处理。

```powershell
.\lite.exe toolchain lock --project selfhost/lite.toml --linker lld --json
if ($LASTEXITCODE) { throw "lock failed" }
.\lite.exe verify --repro --project selfhost/lite.toml --all-targets --locked --json
.\lite.exe verify --bootstrap --stage full --project selfhost/lite.toml --locked --json
```

## 构建与运行六个自举工具

沿用不带新配置的兼容调用时，单文件在源文件旁生成同名 exe，项目在清单旁的 `.lite/<目标名>/` 生成 exe。构建失败时不要运行上次留下的旧产物。

```powershell
foreach ($name in "lexer","parser","resolver","checker","native","lite") {
    .\lite.exe build --project selfhost/lite.toml --target $name --no-gc
    if ($LASTEXITCODE) { throw "$name build failed" }
}
.\selfhost\.lite\resolver\resolver.exe --project selfhost/lite.toml --all-targets --count-only
$checker = ".\selfhost\.lite\checker\checker.exe"
& $checker examples/batch.lite --no-gc
& $checker --project selfhost/lite.toml --target checker --no-gc --count-only
& $checker --project selfhost/lite.toml --all-targets --no-gc --count-only
cmd.exe /d /c "selfhost\.lite\parser\parser.exe < selfhost\src\cmd\parser\main.lite > parser.jsonl"
Get-Content parser.jsonl -Tail 1
cmd.exe /d /c "selfhost\.lite\lexer\lexer.exe < selfhost\src\cmd\lexer\main.lite > lexer.jsonl"
$LASTEXITCODE
Get-Content lexer.jsonl -Tail 1
```

`parser` 和 `lexer` 从管道或重定向文件读取最多 64 MiB 的原始 UTF-8 字节。成功返回 0，源码错误返回 1，命令、读写、刷新或容量故障返回 2。解析器从 v2 升至 v3，以 `Summary` 结束。词法器 v1 成功时以 `Eof` 结束，源码错误时以 `Error` 结束。避免用会改动换行或字符编码的文本管道测试。

`resolver` 和 `checker` 从文件或项目清单读取源码。前者输出[名称事件 v1](../docs/design/v0.4.0/events.md)，损坏字节所在文件不提供绑定，依赖类型的成员保留 `deferred`。后者输出[类型事件 v1](../docs/design/v0.5.0/checker.md)，检查类型、权限、控制流与实例。两者默认输出 UTF-8 JSON Lines，`--count-only` 仅输出最后的 `Summary`。工具故障时丢弃未完成的输出。

四个前端程序运行时无需编译器、Python、LLVM、其他前端或预生成的结果。`checker` 使用同版内嵌标准库。文件模式可加 `--library` 检查没有 `Main` 的公开库，项目模式不接受此选项。构建检查器时禁用 GC，运行它时仍可检查使用 GC 的程序。运行时指定 `--no-gc` 才限制被检查的程序。完整 `lite` 使用 LiteLang 编写的检查与构建模块，查询不启动其他前端。开发对照用的 `checker-reference.exe` 不随包提供。

## 泛型方法、键与静态接口

三个程序均应静默返回 42。`batch` 只累加 20、22。将谓词 `>=` 换为 `>` 后应返回 22。列表可分配内存，借用回调不能逃逸，环境本身无需堆分配。`lookup` 验证有序字典的重复键处理，`report` 验证同一借用泛型函数对独占构建器和计数器的写入。

```powershell
foreach ($name in "batch","lookup","report") {
    .\lite.exe build examples/$name.lite --no-gc
    if ($LASTEXITCODE) { throw "build failed" }
    & ".\examples\$name.exe"
    $LASTEXITCODE
}
```

从 v0.4.0 [迁移](../docs/design/v0.5.0/migration.md)时，用户工程不用添加 `checker`。新写法 `let xs: List<int> = [];` 在声明处确定元素类型，不能从后续语句倒推。稳定的隐式可写接收者允许 `b.Add(b.Count)`，显式 `mut` 借用后仍禁止读取重叠位置。详见[语言规则](../docs/design/v0.5.0/language.md)及早期[传播与访问权限迁移](../docs/design/v0.3.0/migration.md)。

包内 `std/` 提供匹配此编译器的标准库源码，修改副本不会替换内嵌实现。`selfhost/` 中的自举模块可直接修改和重建。更多协议细节见[事件定义](../docs/design/v0.2.0/lexer.md)。

## 泛型与集合示例

```powershell
.\lite.exe build examples\tree\main.lite --no-gc
if ($LASTEXITCODE) { throw "tree build failed" }
.\examples\tree\main.exe
.\lite.exe build examples\tree\sum.lite --no-gc
if ($LASTEXITCODE) { throw "sum build failed" }
.\examples\tree\sum.exe
```

第一个程序打印 `42`。将 `ids[1..]` 改成 `ids[2..]` 后，空视图触发显式回退，输出变为 `40`。第二个程序打印 `42 4`。独占构建器完成移交后，原绑定不可再使用。切片是借用，长期保存需显式复制。

## 首版兼容示例

```powershell
.\lite.exe check examples\player.lite --json
.\lite.exe api examples\player.lite --json
.\lite.exe build examples\player.lite --no-gc
if ($LASTEXITCODE) { throw "player build failed" }
.\examples\player.exe
.\lite.exe build examples\cycle.lite
if ($LASTEXITCODE) { throw "cycle build failed" }
.\examples\cycle.exe
```

构建成功后程序可单独复制运行。`.lite/<源文件名>/` 保存 LLVM IR、对象和链接映射。

玩家示例输出 `阿青 100 -> 90`。环示例静默退出。给环示例加上 `--no-gc` 应得到 E0501，它指出从入口到共享分配的路径。`--test-runtime` 仅供测试，强制回收并在标准错误输出存活数和分配次数。

语言规则见[接口与键](../docs/design/v0.4.0/language.md)、[集合](../docs/design/v0.4.0/collections.md)、[模块](../docs/design/v0.4.0/modules.md)和[迁移清单](../docs/design/v0.4.0/migration.md)。跨函数返回视图或传递共享句柄以及其他平台仍在本版范围之外。
