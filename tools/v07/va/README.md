# VA · Windows x64 离线构建的外部审计

仅供验收方选用。普通构建走原控制器，启用外部观测时用 `audit.ps1` 启动相同命令。观察器只向调用方返回被测程序的标准输出，绝不准备候选的锁、源码、语义或下一代许可。需要 Windows x64、x64 PowerShell 7.2+、允许本地 Add-Type 和调试自己创建的子进程。修改观察器后换新 PowerShell 进程。无需管理员、全局跟踪、Python 或旧前端。

## 调用

在仓库根的集成控制器内，`$params` 取与 `Invoke-Lite07Process` 相同的 Exe、Argv、Cwd、Log、Vars、Expected、InputText、Timeout。输入、工具链和 LIB 目录用绝对本地路径。Log 是每条命令独占的新目录。下例观察一次 C0 编译，输入摘要由独立清单和已核准的阶段产物提供。

```powershell
$text = & ./tools/v07/va/audit.ps1 @params -Inputs $frozenHashes -BuildCount 1 `
    -RequireRead $manifest,$temporaryLock,$entry -VsSetupSha256 $approvedVsHash
# 把 audit.json 的摘要与运行号、输入清单、候选和命令共同存入外部索引。
$record = & ./tools/v07/va/check.ps1 -Log $params.Log -AuditSha256 $indexedHash
```

- `-Inputs` 为路径到 SHA-256 十六进制的映射。包括根程序、需要读取的同版 native.exe、批准的 .lite、lite.toml、lite.toolchain.lock。标准库嵌入命令提供本轮准备程序和九份原文。生成的 sources.lite 在下一条命令中须有本轮来源及核验过的摘要。不要扫描目录后自动信任。观察期间对这些输入持有只读共享句柄。
- InputText 用严格 UTF-8 原样编码，保留换行。启动前按内存字节摘要核验独占新建的 stdin，只将只读句柄交给根程序。读取事件中的 stdin 为 true 时，观察器已通过 CompareObjectHandles 确认同一内核对象。重新按路径打开或读其他同名文件仍会拒绝。结束后再次核对 command.json 中的 stdinSha256 与实际输入。
- `-RequireRead` 要求驱动或工作进程存在成功、非空的同步读取。映射文件只校验读取权限的打开，不能作为此参数的证据。空文件也不指定。只需要运行程序、准备表或观察预期拒绝时，`-BuildCount 0` 禁止除系统控制台外的子进程。指定 `-Expected` 校验预期的根退出值。
- 正常构建用 release、speed、LLD、无调试、无 GC、锁定、禁用缓存、可复现配置。调用方核对完整 argv 和配置。每个目标要求独立的 opt、llc、lld-link 顺序、父子关系、实际 IR 和对象文件交接、运行库、map 写入及驱动读回同一链接器产生的 EXE。全工程指定 `-BuildCount 6`。串行默认 `-Jobs 1`，两个工作进程指定 `-Jobs 2` 并核对 peakWorkers。实际调度和并发计时另验。
- `Vars` 通常仅传 LITE_TOOLCHAIN 和 LIB。另可传 LITE_NATIVE、LITE_LLC、LITE_OPT、LITE_LINK、LITE_LLD，路径覆盖不会扩大准许范围。系统目录、临时目录和 PATH 单独构造。LLD 模式固定 L0 平台库、工具链、附属元数据和可选的并发助手。若平台的 LLD 使用 Visual Studio Setup，须额外核准 CommonApplicationData 下的 `Microsoft\VisualStudio\Setup\x64\Microsoft.VisualStudio.Setup.Configuration.Native.dll` 并显式提供 `-VsSetupSha256`。只允许链接器读取或映射该 DLL。不得用实测摘要自动授权。
- 除 Cwd 和 Log/tmp 外的新输出目录用 `-WriteRoot` 指定。只允许访问已核准的文件或这次观察到新建的文件，拒绝共享缓存和未声明的旧文件。不要重复使用产物目录。审计能在成功打开后中止本轮，文件此时可能已创建或截断，须在隔离副本上运行。
- `audit.json` 中 code 为 0 表示 passed，1 表示 rejected，2 表示 incomplete。失败时脚本抛出异常，`pwsh -File` 的未捕获异常进程退出 1。缺报告、失败、超时都不可放行。编译器退出码单独记在 command.json，必要时为 null。policy.json 保留核准输入、构建数和额外目录，stdin、stdout、stderr 是原始字节。events.jsonl 按 seq 记录时间刻度、进程、线程、命令、加载映像、打开、同步读及退出。open.result 是 NT 打开结果，2 表示新建。read.result 是读取字节数。check.ps1 验证外部摘要、六份文件、顺序、进程配对及退出结果，不能用同目录内临时计算的摘要替代外部索引。
- 与 v0.6 wintrace 同样仅观察普通 Win64 代码。对自身创建的 DEBUG_PROCESS 树使用线程硬件断点，观察 NtCreateFile、NtOpenFile、NtReadFile 和 Windows 加载事件。依赖正常系统 DLL 与本地 NTFS 文件身份。未覆盖失败的路径探测、直接系统调用、已有映射页的每次访问、注册表、网络、跨进程服务或对抗性代码。新建文件来源跟踪不等于逐字节验证写入。离线环境、候选身份、源码冻结、输出比较和阶段隔离由控制器另验。调试计时不作性能样本。

复核并行日志时，check.ps1 检查调度助手没有执行文件写入，并按本轮创建的文件 ID 核对每份 task-N.json。工作进程可先写临时文件再改名，协调程序必须读取对应工作进程生成的同一份文件。

## 局部重放

`pwsh -NoProfile -File tools/v07/va/test.ps1` 从固定历史包准备 C0，在 target/v07/VA/controls 的新目录编译 control.lite，核对正常读写、跨轮文件、缓存、改名程序、只读程序被执行、错误摘要、退出和证据篡改。套件的 VS 摘要仅用于本机实验。controls.json、evidence.json 和各命令原始记录供复核。不得把测试程序带入候选目录。
