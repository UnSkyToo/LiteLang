# 从 v0.6.0 迁入 v0.7.0

**Windows x64 的六个入口已实现。** 上版最小入口已能从源码构建六个程序，新版完整入口也已重建这六个程序。切换前请核对[交接记录](../../experiments/v0.7.0-windows-x64.md)与同一份源码和工具链的[整版验收](acceptance.md)结果。先保留旧开发包、原项目锁及工作区副本。

## 安装和选择

开发包中的 `lite.exe` 是 LiteLang 编写的完整入口。最小 `native.exe` 只负责单目标原生构建和 MIR。另有四个独立前端。它们不能补全一次失败的完整构建。不要把 Cargo 输出目录中的同名参考程序放到这套工具里。

在 x64 开发者 PowerShell 7 中使用独立目录测试安装。先从经复核的交付记录取得 ZIP 摘要，独立核对切换脚本。示例的 `$zip`、`$approved` 和 `$root` 分别是开发包路径、核准的完整 SHA-256 和专用安装根。安装后再选择，单次操作保留一次解析得到的版本。

```powershell
$switcher = ".\tools\v07\b\switch.ps1"
$new = & $switcher -Action Install -Version 0.7.0 -Root $root -Source $zip -Sha256 $approved
& $switcher -Action Select -Version 0.7.0 -Root $root -Sha256 $new.ManifestSha256
$current = & $switcher -Action Resolve -Version 0.7.0 -Root $root -Sha256 $new.ManifestSha256
& $current.Lite --version
```

安装目录只读使用。需要编译自举项目时先将源码目录复制到独立工作区。用户工程仍可沿用旧文件和 `lite.toml`。自举项目新增 `lite = "cmd.lite"`，按清单选择目标。使用发布包附带的 LLVM 20.1.8 与 LLD，或显式选择同环境的 MSVC 链接器。受验环境使用 MSVC 14.52.37025 的 x64 CRT 和 Windows SDK 10.0.26100.0。平台库由本机提供。

## 升级工具与升级工程锁

先在工程副本里查看。已有 v1 锁的工程执行 `--locked` 时应得到迁移提示并保持原锁。核对工具和平台依赖后显式升级。

```powershell
& $current.Lite toolchain show --project lite.toml --linker lld --json
& $current.Lite toolchain lock --project lite.toml --linker lld --upgrade --json
if ($LASTEXITCODE) { throw "lock upgrade failed" }
& $current.Lite build --project lite.toml --all-targets --locked --linker lld --json --json-version 2
```

新工程首次制锁可省略 `--upgrade`。升级保留原锁的摘要备份。format 2 区分完整入口、最小入口、八个标准库成员、平台 ABI 和工具链。并发或计时使用额外的平台进程辅助程序，锁定时也要核对其摘要。不要把上版启动锁、自举过程的临时锁或他人的工程锁当作新项目锁。

省略 `--backend` 使用完整入口。显式 `--backend selfhost` 仍委托同版最小入口，限单目标。未锁定时使用安装目录的 `builders.txt` 核对两份程序，锁定时使用当前工程锁。`--backend seed` 退出 2。重放上版需要显式选择保留的 v0.6.0 整包。

## 查询与修改

旧查询 `--json` 保留 v1 顶层字段，可选 `--json-version 2`。新增的 `query --batch`、`type`、`ownership`、`explain` 与 `context --intent fix` 用 v2。一个批次使用同一输入、目标选择和语义选项，各问题有独立 ID。文件模式给出相对路径 `entry`，工程模式给出 `project` 与 `target` 或非空 `targets` 列表。批量文档最多 1 MiB、1 至 256 个问题，仅支持 definition、type、ownership。文件路径相对于当前工作目录，工程内的 `file` 相对于清单。不能用请求文档跳到上级目录、其他盘或重解析点。

返回的 `work` 记录实际载入和分析次数。按问题顺序查看 `results`，分页保留每个 ID、定位状态和可靠性。续页保持原请求和字节预算不变，传入上次的 `page.next_cursor`。把同一 ID 的有序数组分段依次拼接，其他字段逐项收集。页内展示量不改变项目覆盖。生成 JSON、保存事实和分页会分配字符串、索引与列表。预算只限制发出的 UTF-8 字节，包含结尾 LF。

v1 的旧快照字段仅供旧客户端关联结果。应用前重新读取目标、输入、物理文件身份和实际执行者。换工具、同长度编辑或增删模块后须重新预览。改公开声明另需显式许可。分页结果、诊断引用和外部补丁均不授予写入权。`impact --patch` 通过检查后仍需独立运行修改后的程序。多文件写入按文件提交并在可行时逆序恢复，失败后检查每个文件，不能假定断电时仍具整体原子性。

## 诊断与验证

`let x = 2147483647; return x + 1;` 和 `let n = 2 - 2; return 1 / n;` 在新版前端分别按 E0301 和 E0302 拒绝。独立阶段事件仍保留旧码及其原因。普通变量或实参的动态错误仍由实际执行路径报告。不要根据 E0007 一个编号猜测溢出或除零。

`verify --mir` 和 `verify --repro` 由新入口处理。`verify --bootstrap` 必须选择 `--stage lexer` 或 `--stage full`。前者只测词法器。后者复建六个目标，独立进程、文件访问审计及整包回退仍由外部验收侧复核。旧 `--diff`、`--random`、`--replay` 和 `--reduce` 在新入口给出迁移说明并退出 2。开发仓库的隔离验证工具使用 Python 和 Rust 参考实现，用户命令不会自动安装它们。

## 回退与再次前进

用相同切换脚本，给 `Install` 传 `-Version 0.6.0` 和核准的原 ZIP，再以该版本和对应的清单摘要调用 `Select`、`Resolve`。恢复工程锁须单独核对原始备份。首次回退的完整入口由 Rust 编写。不要复用新版改名计划或缓存，也不要撤销用户源码。再次选择 0.7.0 时重新核验项目锁、分析全部相关目标并生成新预览。

[整合契约](integration.md) · [验证清单](acceptance.md) · [文档索引](../../README.md)
