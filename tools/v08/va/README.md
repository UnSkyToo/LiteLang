# VA-2 · Windows x64 构建审计

供 v0.8.0 独立验收使用。运行环境为 Windows x64、PowerShell x64 7.2 以上和本地 NTFS。沿用 [VA-1 的进程观察器](../../v07/va/Trace.cs)，策略、入口和复核脚本在本目录。观察器只跟踪自己创建的进程树，无需管理员或全局跟踪。请在隔离的空工作目录运行，修改观察器后换新 PowerShell 进程。

## 接入

[阶段控制器](../../../bootstrap/stage.ps1)先依据发布清单和上代凭据核准工具与源码。每条命令使用新的 Log，输入路径使用本地绝对路径。以下变量由控制器提供。

```powershell
$text = & ./tools/v08/va/audit.ps1 @params -Inputs $files -PlatformInputs $platformInputs `
    -BuildCount 1 -RequireRead $entry,$lock -VsSetupSha256 $spec.platform.setup
$record = & ./tools/v08/va/check.ps1 -Log $params.Log -AuditSha256 $indexedHash
```

- `@params` 沿用 Exe、Argv、Cwd、Log、Vars、Expected、Timeout 和 InputText。只传列明变量。每条命令独立构造 PATH、TEMP、TMP 和严格 UTF-8 标准输入。返回原程序的标准输出。出现拒绝或未完成时抛出异常。
- `-Inputs` 和 `-PlatformInputs` 都是路径到 SHA-256 的字典。验证前保持只读句柄直到整个观察结束。禁止扫描目录后自动信任文件。构建时 Inputs 含同目录的 lite.exe 与 native.exe、项目自己的 lite.toolchain.lock、入口及本次核准的 .lite 和 lite.toml。不同副本即使字节一致也要独立核准。每次读取阶段锁和自身后，只准驱动或工作进程打开一次配对程序，读取字节总数须等于该文件长度。读取权限不能用于启动它。
- 构建时 `Vars.LITE_TOOLCHAIN` 指向该代编译器目录中的 toolchain，`Vars.LIB` 列明平台库路径。PlatformInputs 提供 LLVM/LLD、工具元数据、该代四份运行库、锁内的 jobs 及 LIB 首命中的系统库。VS Setup DLL 可用原参数或字典核准，仅供 LLD 使用。完整清单中的许可证和 lite-legacy.exe 只验摘要，不授予访问权。校验格式 2 锁与可执行文件、工具和库的对应关系。C0 由 BOOT 固定为正式 v0.7.0 和 L0-v08，新代使用各自的锁与运行库。
- 正式构建指定 build、--locked、--no-cache 及[整合契约](../../../docs/design/v0.8.0/integration.md)中的配置。控制器另核对完整配置和产物。`-BuildCount` 指明目标数，`-Jobs` 取 1 或 2。每目标要求 opt、llc、lld-link 按序读取同轮文件，链接普通运行库并写 map，驱动读回同一链接器生成的程序。各代准备器运行、六入口探针和下游程序执行用默认构建数 0，只给本次输入，禁止启动非控制台子进程。
- `-RequireRead` 要求驱动或工作进程实际完成非空同步读取。空文件、映射读取和仅成功打开不能作此证据。`-WriteRoot` 仅追加输出目录。Cwd、Log/tmp 及追加目录内也拒绝未核准的旧文件与缓存。新文件按本轮创建事件及文件 ID 跟踪。

## SDK 知识资料

仅对 SDK 根的 lite.exe、构建数 0 和精确命令 `learn --export --json`、`learn --index --json` 开放文档读集。按独立清单在 Inputs 逐份核准可执行文件、knowledge/bootstrap.md、docs/spec 下的 README.md 和 rules.json、docs/guide/README.md、docs/examples/manifest.json、std/binary.lite、knowledge/examples 和 examples/docs 直接包含的 .lite、examples/docs/boundary.txt。RequireRead 指定必读资料。导出时不接受旧索引。调用方独立核对导出字节并保存 knowledge/manifest.json，索引检查时另行提供该文件及摘要，审计要求实际读取。禁止被观察进程写入这些资料。

定向测试中 [client.lite](../../../tests/v08/va/client.lite) 仅在独立副本模拟这两组文件读取，未验证真实索引内容。C2/C3 的导出、复核及比较由集成方另验。

## 复核与边界

audit.json 的 code 0、1、2 依次表示通过、拒绝、未完成。拒绝保留首差和已有事件，启动前失败可能没有进程输出。command.json 记录环境、命令、观察器源码摘要及退出值，policy.json 记录输入与声明。stdin、stdout、stderr 和 events.jsonl 保留原始证据。复核时用独立索引中的 audit.json 摘要，核对六份证据、事件与进程顺序、必要读取、工具次数及并行交接。外部索引还应绑定运行号、候选、判据和执行器版本。

只观察普通 Win64 进程的加载、成功打开和同步读取。未覆盖全部路径探测、映射页访问、直接系统调用、网络、注册表、外部服务或恶意程序。中止前文件可能已创建或截断。离线环境、阶段来源、锁的生成、发布资格、变体预期和恢复比较由调用方另验。调试用时不作性能证据。

## 定向重放

在仓库根运行 `pwsh -NoProfile -File tests/v08/va/test.ps1`，默认读取 BOOT 交接的 C0，也可用 `-Kit` 指向已解包的同版 SDK。复用[上版控制程序原文](../../v07/va/control.lite)，核验固定摘要。独立目录下分别观察 C0.native 单文件构建、C0.lite 工程构建与下游退出 42。反例覆盖错代、错锁、缓存、旧启动器、未核准平台工具、文件和证据篡改。每次结果在 target/v08/VA/controls 的新运行号下。两条 C0 路径只证明观察器兼容性，C1–C3 仍需另验。
