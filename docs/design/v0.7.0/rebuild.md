# Windows x64 离线重建

这是 v0.7.0 的交接步骤。使用独立的 PowerShell 7 x64 工作目录，路径尽量短。每个阶段只接受新的输出目录，重试时另取目录。不要在原工程或旧版安装目录中重建。保留未通过的构建目录及其中的原始记录。

## 固定输入

- 审查源码、清单、[标准库准备程序](../../../bootstrap/embed.lite)及启动脚本。原版来自 `5593cf467698a181062b552895796ebcf121ed67`，保留 v0.6.0 包及原始项目锁。旧开发包 SHA-256 为 `f0fc2e008a704a830c91d7ff44cb5e1b344743d8218255e95b2f6fb86a33287c`。历史 native 由 Rust 构建，摘要为 `65b4d4d68762fb3b725f04997d3386511bf11d1cb1889204aa9a2e83011f92d1`。
- [L0](../../../bootstrap/L0.txt) 固定 Windows x64、x86-64 基线、`lite-win64-6`、LLVM 20.1.8、LLD、四份运行库和八份平台库。旧 `seed` 字段只记录历史身份，不启动它。L0 的 SHA-256 为 `c69b223c68569e80f45b28b8099dae7837dc8ba8841055f8a8828333e3b7eeab`。安装路径和许可要求见[迁移手册](migration.md)。默认安装根为 Program Files (x86) 下的 Visual Studio 18 BuildTools 和 Windows Kits 10。平台归档不可缺失或被本地搜索结果替换。
- 八个可导入模块按 ascii、binary、env、fs、identity、io、path、process 排列，隐式 option 单列。每代先从独立的 `main.lite` 编出准备程序，再读标准库原文生成新的 `sources.lite`，核对原文字节、成员、顺序和 ABI。可以移除源码包里的预生成表。保留该表时也会复查原有内容。
- `lite-jobs.exe` 是 [Windows 进程辅助程序](../../../bootstrap/jobs/jobs.c)。由 LiteLang 决定工程、目标、参数、发布资格和清理责任。辅助程序只负责受限的并发、等待、进程回收和计时。已核准二进制的 SHA-256 为 `8ca6a0b67658c0280190c44abd49c869fd183c3c1783645b1a2cfdd99f0ed522`。可从已验证的开发包取出，或按下面的命令用 MSVC 14.52.37025、SDK 10.0.26100.0 的 x64 开发者命令行重建。二者均须符合固定摘要。

```powershell
$work = (New-Item -ItemType Directory -Path .\rebuild-07).FullName
$helper = Join-Path $work "lite-jobs.exe"
cl.exe /nologo /O2 /MT /W4 /WX /Brepro bootstrap/jobs/jobs.c "/Fe:$helper" "/Fo:$work/jobs.obj" /link /Brepro
if ($LASTEXITCODE) { throw "jobs helper build failed" }
cl.exe /nologo /O2 /MT /W4 /WX /Brepro bootstrap/jobs/legacy.c "/Fe:$work/lite-legacy.exe" "/Fo:$work/legacy.obj" /link /Brepro
if ($LASTEXITCODE) { throw "legacy sidecar helper build failed" }
```

`lite-legacy.exe` 位于 `lite-jobs.exe` 同一目录，SHA-256 为 `ff97b567c8500fb3214bd59583ab6c940498e7bc493a1472f153062b072a74f8`。上版文件接口不能重命名已有文件。兼容构建在切换附件或恢复失败发布时通过[这个辅助程序](../../../bootstrap/jobs/legacy.c)核对指定文件身份并保留旧字节。附件操作只接受固定名。另一个用途是 MSVC 私有临时目录。运行库已消费临时句柄却报告目录非空时，只能针对原目录名和原文件 ID 有限重试。只移除空目录，不枚举或删除目录内新增的文件，也不跟随重解析点。LLD 六目标自举不会运行该程序。发行工具包须包含二者。

## 按阶段构建

从含 `selfhost`、`bootstrap`、`std` 的源码根目录运行。将已核验的上版开发包路径存入 `$oldKit`。以经过独立复核的源码清单及其摘要为准。新修改的源码可用 `bootstrap/inputs.ps1 -Destination "$work/input.json"` 生成新清单，输出的是待核对的摘要。不要用待验目录里某个未知程序的散列直接授权运行。

```powershell
$cfg = @{
    Source = (Get-Location).Path
    Manifest = ".\bootstrap\source.json"
    ManifestHash = $approvedSourceHash
}
$c1 = & .\bootstrap\rebuild.ps1 @cfg -Stage C1 -Destination "$work/C1" -Kit $oldKit -Helper $helper
$c2 = & .\bootstrap\rebuild.ps1 @cfg -Stage C2 -Destination "$work/C2" -Parent $c1.record -ParentHash $c1.sha256
$c3 = & .\bootstrap\rebuild.ps1 @cfg -Stage C3 -Destination "$work/C3" -Parent $c2.record -ParentHash $c2.sha256
& "$($c2.install)\lite.exe" --version
```

第一轮只解出核准的旧 native、必要工具、库和标准库原文。C0 逐目标构建。之后每轮只复制经核验的上代完整入口、最小入口、工具与平台辅助程序，独立生成临时 format 2 锁。完整入口一次调用构建六个目标。C2 和 C3 的正式参数为 release、speed、LLD、debug none、no-gc、locked、reproducible、no-cache。构建后重新核验输入、输出和六个入口各自的行为。任一步失败都不生成可交接的成功记录。

`record.json` 记录父代与各产物，`log/` 包含命令、标准流和退出状态，`install/` 是该阶段工具目录。仅以核验成功的当轮记录授权下一轮。额外执行 `-Stage Replay -Jobs 2 -Reverse` 时仍以上述 C2 作为父代，使用全新的目的目录。

## 验证侧

普通重建不需要 Python、Rust、Cargo 或旧前端。正式审计在仓库内给每轮增加 `-Audit`，调用独立的 Windows 观察器。记录进程、映像加载、普通文件访问、工具调用与输入身份。该观察器验证约定的 Win32 构建路径，不能证明任意外部程序的全部系统调用都可见。比较器、历史客户端、参考编译器、打包和压缩校验在受验进程树外运行。

比较原始 IR、对象、实例表及可复现 EXE，单列 map、PDB 和符号配对。再按相同顺序、时间戳与压缩设置生成两套 ZIP。只有源码、编译者、协议实测、行为探针、变体及恢复、解包验证和回退演练全部属于同一候选，才可按[验收清单](acceptance.md)复核。合成的下一版修改只能证明当前的升级流程。

[整合与兼容](integration.md) · [版本范围](scope.md) · [文档索引](../../README.md)
