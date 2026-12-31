# LiteLang 0.8.0 · Windows x64 开发包

本页说明开发候选的启动和交接。通过状态以同一 S、V 的独立验收为准。请先校验发行清单、开发包摘要、包内 SHA256SUMS 和操作脚本。所有安装与锁迁移演练都使用项目副本和独立目录。

## 开发包

完整解压，保留六入口、runner、bench、codec、三份配对文件、knowledge、docs、examples、std、sdk 和 toolchain 的相对位置。查询与学习可以直接使用完整入口。链接还需要本机 MSVC 14.52.37025 和 Windows SDK 10.0.26100.0 的 x64 库。使用 x64 PowerShell 7，从开发包根运行。

~~~powershell
.\lite.exe --version
.\lite.exe learn --topic first-program --json
.\lite.exe learn --index --json
.\lite.exe check examples/batch.lite --no-gc --json
.\lite.exe deps --project selfhost/lite.toml --all-targets --json --json-version 2
~~~

在包根记录完整入口的绝对路径，复制 examples/add.lite 到新目录，再在该目录制锁。编译成功后使用构建报告的 output，预期程序退出码 42。已有旧锁时，先通过 toolchain show 复核差异。仅对独立副本显式使用 toolchain lock --upgrade，保存原锁和整包供回退。

~~~powershell
$kit = $PWD.Path
$lite = Join-Path $kit 'lite.exe'
$work = (New-Item -ItemType Directory -Path (Join-Path $env:TEMP ('lite-' + [guid]::NewGuid()))).FullName
Copy-Item -LiteralPath ./examples/add.lite -Destination $work
Set-Location -LiteralPath $work
& $lite toolchain lock --linker lld --json
if ($LASTEXITCODE) { throw "lock failed" }
$report = & $lite build add.lite --profile release --optimize speed --debug none --linker lld --locked --no-cache --no-gc --reproducible --json --json-version 2 | ConvertFrom-Json
if ($LASTEXITCODE -or !$report.ok -or $report.publication -ne "published") { throw "build failed" }
& $report.output
if ($LASTEXITCODE -ne 42) { throw "unexpected result" }
Set-Location -LiteralPath $kit
~~~

## 运行目录和证据

测试和候选验证会在当前目录生成工作副本。路径长度按 Windows 的 UTF-16 单元计算。补充平面字符占两个单元。测试计划只在新的生成目录内使用缩短的私有构建路径，仍保留完整的运行标识、生成版本、配置、锁核验和发布检查。普通工程的构建目录规则不变。

运行器在构建前核对预计的程序路径，含末尾 NUL 最多 260 个单元。超过时先切换到较短且明确授权的工作目录，再传入绝对工程清单。不要删改既有运行目录或用旧报告代替新验证。长可执行文件名与长工作目录是两个独立条件。运行库可以为长文件名传入 Windows 的扩展路径，LiteLang 仍返回普通路径，外部程序直接查询系统映像名可能看见扩展前缀。不会替调用者重定向工作目录。实测工作目录超过 258 个单元时，系统可能拒绝创建进程。

文档程序使用可复现链接。受信示例须复核运行前的输入、工具和实际产物摘要。不同运行中的临时路径可以不同，PE 时间戳和其他字节差异不能作为同一产物接受。仅检查代码的示例不会启动程序。

## 复核编译器工程

沿用上一步的 $kit、$lite 和 $work。保留 selfhost 下的三个配置文件 lite.test.toml、lite.arch.toml、lite.quality.toml，以及 tests 下清单注册的原文。测试数据在用例和 std/generator.lite 中。列举测试也会在工作目录留下日志，因此在包外运行。最后一条以原件对照自身，用于确认两侧策略摘要一致。比较改动时将 --project 指向修改后的工程副本，--compare 仍指向原件。

~~~powershell
$project = Join-Path $kit 'selfhost/lite.toml'
Push-Location -LiteralPath $work
try {
    & $lite test --project $project --list --json
    & $lite fmt --project $project --check --json
    & $lite lint --project $project --json
    & $lite arch --project $project --check --json
    & $lite quality --project $project --compare $project --json
} finally { Pop-Location }
~~~

列出用例不执行测试。需要运行时，在可写的工程副本中执行 `& $lite test --project lite.toml --jobs 1 --json`，保留 .lite 中的运行记录。fmt 与 lint 遇到待处理项可返回 1。quality 只给出静态对照，遇到未验证的行为、覆盖或性能会列出 gaps、标记 release 为 blocked 并返回 1。退出 2 时先查看 unanalysed 和错误信息。系统生成的 sources.lite 不应手动修复。

## 离线核对运行库

toolchain/bin 中已含 LLVM 20.1.8 的 opt、llc、lld-link 及两个辅助程序。许可和第三方声明见 toolchain/licenses/LLVM.txt、LLD.txt、THIRD-PARTY.txt。工具与运行库的身份分别记录在 toolchain/bin/llvm.txt 和 toolchain/lib/runtime.txt。使用现成归档无需 C 编译器。另行复建时需预装上述版本的 x64 MSVC 工具、CRT 和 SDK，加载开发者环境或提供本机 Visual Studio Installer 的 vswhere。下面的命令在包根启动，在包外 $work 中创建全新输出，不覆盖原版运行库。

~~~powershell
& ./tools/setup-runtime.ps1 -Isolated -Destination "$work/runtime"
foreach ($name in 'runtime.txt','lite_rt.lib','lite_gc.lib','lite_rt_test.lib','lite_gc_test.lib') {
    if ((Get-FileHash "$work/runtime/lib/$name").Hash -ne (Get-FileHash "./toolchain/lib/$name").Hash) {
        throw "runtime mismatch $name"
    }
}
~~~

## 工具目录很长时

随包 LLVM 20.1.8 的 opt、llc 和 lld-link 在 Windows 上可能成功启动，随后因自身程序路径过长退出 1。建议把整包解压到较短的本地路径。工具程序路径达到 260 个 UTF-16 单元时，驱动只对与本包固定名称和摘要完全一致的这三项使用独立临时副本。参数、运行库和工作目录不变。构建阶段记录 `source_executable`、实际的 `executable` 和 `sha256`。不切换到别的工具。

这条路径会逐项读入和写出原程序，再核对摘要。单份读入上限 128 MiB，三个工具各复制一次合计约 181 MiB 数据，另有校验读取和回收成本。短路径没有这项复制。临时目录在工程的 .lite 内。若临时程序名仍过长、原件被替换或无法核实清理，构建报告会标明失败。保留报告和首差，再换用较短的工作目录或工具包位置。

## 在本代工具上验证编译器

仅在独立开发包副本中操作，先为其中的 selfhost 工程准备与该套件配对的临时锁。使用 `lite verify --bootstrap --stage full --project selfhost/lite.toml --locked --json --json-version 2` 比较六个编译器目标的两轮构建。证据目录须在工程之外。每轮都重新编译准备器，从 std 原文按 bootstrap/modules.txt 指定的次序生成表。原工程缺表时可以继续，若有旧表则在输入阶段拒绝。源工程保持不变。

只选 `--stage lexer` 时验证词法器和箭头变体。`verify --repro --all-targets` 比较已有工程输入的两个构建。这些命令使用当前工具，不证明已从前版独立换代，不包含外部审计或发行包复验。语法事件各版本的离线说明见包根目录下的 `docs/design/v0.8.0/language.md`。

## 从上版启动

只接受 v0.7.0 标签 00e5a13 对应的正式开发 ZIP，SHA-256 为 c50b19c3844293471aba67fbb52465d7f761bd7d7ca325560ed539de56abc435。bootstrap/L0-v08.txt 是本轮起始锁，摘要为 2e680c7ec581b542ffc9d68ba903ed3cea4ee2d7c80cdfe31de6f732ada8a1d6。C0.native 按 format 2 读取配对的 lite.exe 摘要。只有 C0.native 执行首轮编译，使用原包自带的标准库和运行库。缺少 lite.exe 或拿旧 format 1 锁构建都会在工具链阶段被拒绝。避免把用户锁和阶段锁混用。

从包根运行。$work 指向包外新建的空目录，$oldKit 指向上版正式 ZIP，$approvedSourceHash 来自独立复核的清单。进入下一轮前复核上轮 record.json、日志、产物和摘要。-Audit 用于另备独立观察器的验收环境。日常离线复建无需 Python、Cargo 或 Rust。

~~~powershell
$cfg = @{ Source=$PWD.Path; Manifest="./bootstrap/source.json"; ManifestHash=$approvedSourceHash }
$c1 = & ./bootstrap/rebuild.ps1 @cfg -Stage C1 -Destination "$work/C1" -Kit $oldKit -Runtime "./toolchain/lib"
$c2 = & ./bootstrap/rebuild.ps1 @cfg -Stage C2 -Destination "$work/C2" -Parent $c1.record -ParentHash $c1.sha256
$c3 = & ./bootstrap/rebuild.ps1 @cfg -Stage C3 -Destination "$work/C3" -Parent $c2.record -ParentHash $c2.sha256 -Reverse -Jobs 2
~~~

每代从 bootstrap/embed.lite 单独编译准备器。bootstrap/modules.txt 以 ASCII 顺序逐行列出可导入模块，option 隐式提供并单独核验。准备器只读取原始 UTF-8，单文件上限 1 MiB，内存中保留拼接、转义和返回字符串。它在新位置生成模块名列表与原文字面量，锁按同一顺序逐份记录摘要。删除预生成的 sources.lite 仍可重建，现存但字节不同的表会被拒绝。新增模块须同步清单与开发表。C0 不解析含新语法的子代标准库。新工具使用当代配对程序、新标准库和按 runtime.txt 核验的四份目标运行库。每代真实构建并运行 std.json 与 i64 探针，再编译 sdk/lite.toml。-CoreOnly、-PrepareOnly 仅限开发，不能用于封包。

bootstrap/switch.ps1 可在专用本地目录中分别 Install 两个核准整包，再显式 Select 和 Resolve。0.8.0 安装时传 ZIP 摘要，选择时传安装回执的 ManifestSha256。0.7.0 回退固定为旧正式包。切换只更改专用目录的 current.txt，不处理用户源码、锁或全局 PATH。失败记录和不完整目录保留以供复查，下一轮换新路径。
