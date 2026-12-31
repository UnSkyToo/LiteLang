# Windows x64 首次启动与工程锁

本目录提供 v0.6.0 到 v0.7.0 的启动输入和准备步骤。先用独立核准的源树清单核实本目录。工具版本字符串、同目录的摘要和一次命令成功都不能代替发行物核验。阶段控制器另行负责交接顺序、实际进程与文件访问审计。

## 上一版启动

在 PowerShell 7 x64 的项目根使用一个全新目录。外部前提为 MSVC 14.52.37025 和 Windows SDK 10.0.26100.0 的 x64 库。非默认安装位置可用 `-Vc` 指向含 `lib/x64` 的版本目录，`-Sdk` 指向含 `ucrt/x64` 与 `um/x64` 的 SDK Lib 版本目录。CRT 和 SDK 由本机提供。

```powershell
$p = & ./bootstrap/prepare.ps1 -Kit ./dist/lite-0.6.0-windows-x64.zip -Std ./std -Destination ./target/v07/B/manual/01/C0
```

| 受核验的旧输入 | 原始 SHA-256 |
| --- | --- |
| Windows x64 开发包 | `f0fc2e008a704a830c91d7ff44cb5e1b344743d8218255e95b2f6fb86a33287c` |
| 包内 native.exe | `65b4d4d68762fb3b725f04997d3386511bf11d1cb1889204aa9a2e83011f92d1` |
| L0.txt，format 1，1,480 字节 | `c69b223c68569e80f45b28b8099dae7837dc8ba8841055f8a8828333e3b7eeab` |

L0 按上一版启动演练的 A 锁复原。保留历史制锁者的 seed 字段。准备程序只提取 native、LLVM 20.1.8、LLD、元数据、许可及四份运行库，逐项核实原始标准库后复制九份源码。不会提取旧 lite.exe 或调用任何编译器。固定的外部库按 LIB 首次命中顺序核实。失败目录只能作诊断证据，下次换新目录。

控制器只在准备成功后接收 `$p.Native`、`$p.Toolchain`、`$p.Lib`、`$p.Std`、`$p.Lock`。子进程仅传 SystemRoot、指向 System32 的 PATH、独立的 TEMP 和 TMP、`LIB=$p.Lib`、`LITE_TOOLCHAIN=$p.Toolchain`。脚本不修改父进程环境。每次调用前重验构建者与冻结输入。把阶段锁复制成隔离工程清单或单文件旁的 `lite.toolchain.lock`。不要在用户工程或原始源码树上执行这些写入。

在空的准备工程中把 `embed.lite` 复制为 `main.lite`。第一轮由 C0 的 native.exe 执行，后续轮次由核准的父代 lite.exe 在各自新目录执行同样的构建参数。

```text
build main.lite --profile release --optimize speed --debug none --linker lld --no-cache --no-gc --reproducible --locked --json --json-version 2
```

只在退出 0、成功发布且核实当轮产物后，执行返回的 output，按顺序传入标准库目录和未存在的 sources.lite 路径。只接受退出 0 和完整输出。准备程序验证成员、UTF-8、转义、隐式 option 及两个冻结摘要。它在内存中保存原文拼接及转义表，最后以 CreateNew 一次发布。原有文件永不覆盖。首行保留上版生成注释以维持字节兼容。程序不读取旧表，也不执行注释中的脚本。

| 生成判据 | 原始 SHA-256 |
| --- | --- |
| 八份原文直接拼接 | `401f6a97f7e9c155754ae94c8c07becee0b036a073609d6b10286463e16eefcc` |
| sources.lite，含头注释 | `34d30b63fc72262b4a4a70107e267590be0149c3e58aa4a7ac63f2f11655835b` |

## 阶段锁复算

在本版冻结环境下，LLD 的 format 2 锁按下列规则复算。构建者从上一轮经审计、成功且经过探针验证的输出取得。先独立复核，再安装到同一个新目录。临时锁只用于本轮。禁止从目录中发现任意程序就签发阶段锁。

1. 取已核实的 L0 键值，移除 seed。令 format 为 2，version 为 0.7.0，target 为 x86_64-pc-windows-msvc，llvm 为 20.1.8。保留 ABI lite-win64-6 和所有未变的输入。
2. lite 与 native 分别取父代两个程序的原始 SHA-256。若使用调度辅助，加入 jobs，取已核准的 toolchain/bin/lite-jobs.exe 摘要。串行启动可不带该项。
3. 按 ascii、binary、env、fs、identity、io、path、process 核对拼接摘要 std。每个 `std.<名称>.lite` 键的值为十进制字节数、一个冒号与小写 SHA-256。option.lite 单列在准备记录中。
4. 按键的 UTF-8 字节升序输出 `key=value`，UTF-8 无 BOM，每行含末尾 LF。无调度辅助时本配置共 2,209 字节。目标、工具或生成规则发生变化时需要新的独立基线。

## 用户工程

```powershell
lite toolchain show --project lite.toml --linker lld --json --json-version 2
lite toolchain lock --project lite.toml --linker lld --json
lite build --project lite.toml --target main --linker lld --locked
```

示例假定工程有 main 目标。省略项目时，show 和 lock 使用当前目录。默认链接器为 MSVC。show 只读，报告实际文件、选择来源、配置和迁移差异。JSON 分页默认 4,096 字节含末尾 LF，通过 `--cursor` 续查。显式工具路径优先，缺文件、元数据不符或不支持的 ABI 会失败。发现时检查 PE 和 native 版本标记，锁定时再按实际摘要核对。此标记无法认证发行来源。

新建锁会记录所有运行库，构建只检查所选变体。普通 lock 遇到不同锁退出 2。核对 show 的 migration 后，明确执行 `lite toolchain lock --project lite.toml --linker lld --upgrade`，原件保存为 `lite.toolchain.lock.<旧摘要>.bak`。备份冲突或旧锁在发布前变化时拒绝替换。回退时使用保留的完整旧版和核实过的旧锁。举例来说，同版本的另一份 native.exe 摘要不同，原锁下的构建会在工具链阶段终止。锁不包含本机路径或环境值。
