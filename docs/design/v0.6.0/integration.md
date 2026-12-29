# 交付范围、调用契约与迁移

**已批准并实现，放行结果见[验收记录](../../experiments/v0.6.0-windows-x64.md)。** 以[十项决策](README.md)为基础，下面给出 v0.6.0 的具体选择。保留 [v0.5.0 语言](../v0.5.0/language.md)及[迁移规则](../v0.5.0/migration.md)。本页没有引入新的源码关键字、用户可写的底层指令或公开二进制接口。以下新命令是本版实施目标，旧版不能执行。

## 1. 哪条路径负责哪件事

| 操作 | 对外入口 | 具体责任 |
| --- | --- | --- |
| 现有检查、查询、修复和改名 | `lite` | 沿用 Rust 分析，保持部分工程、诊断引用、预算、快照、跨目标和写入保护。不要求原生工具可用 |
| 完整语言构建和多入口调度 | `lite build`，默认 `seed` | Rust 继续独立分析和生成，引入新原生工具、预编译库、构建图和发布机制。覆盖现有语言、扩展标准库及五个入口 |
| 新后端单目标构建 | `native.exe build` | 直接读取源码，使用 LiteLang 的检查、MIR、布局、发射和单目标驱动。新路径最小能力见下表。无需 `lite.exe` 代为检查、计划、发布或查找旧结果 |
| 从统一 CLI 选新路径 | `lite build --backend selfhost` | 仅定位并调用同版 `native.exe`，传入原始请求。显示实际执行端。若目标不支持、程序缺失或版本不合，直接失败。隔离验收绕开这个入口 |
| 生成依据和独立对照 | `lite mir`、`lite build --why`、`lite verify` | `mir` 从同版 native 的分析接口读取事实。种子构建只报告本端证据。验证驱动可在隔离区外使用 Rust、Python 及手写期望 |

**第五个入口。** 已向 [selfhost/lite.toml](../../../selfhost/lite.toml) 的 `[targets]` 追加 `native = "cmd.native"`，保留其余四个入口。五个工具均用种子构建为无追踪 GC 的 Windows x64 程序。`native.exe` 本身不用追踪 GC，也必须能给需要追踪的样例生成程序。两者分别取证。用户项目无需新增这个目标。

## 2. 新后端的最小通用能力

先由独立验收方固定输入族、断言和变体，按语言能力验证。下表对应一组组必须可编译的程序。每组包含原例、改写、隐藏输入和错误版。有效语义组合在表内时不能只支持一种写法。

| 必须通过的新路径 | 最小通用能力与对照 |
| --- | --- |
| 单文件及真实 `cmd.lexer` 工程 | 模块、限定名、普通函数和递归、记录与可写字段、枚举载荷、整数及 byte 提升、bool、char、字符串与插值、视图、构建器、标准流、参数、显式错误映射及词法器实际依赖的所有操作 |
| [首页程序](README.md)、[控制流样例](../../experiments/lowering-v0.5.0.md)和[有限随机族](../../experiments/verification-v0.5.0.md) | 条件、循环、列表和视图遍历、`break`、`continue`、短路、穷尽匹配、块值、`Some(None)`、按需回退、可选访问、`TryCall` 的两个出口、传播、接收者预留及撤销 |
| [批量处理](../../../examples/batch.lite)、[布局样例](../../experiments/abi-v0.5.0.md)和有序集合小例 | 按实例单态化，所属与方法实参、静态契约、普通函数值、只读及可写借用回调、取址入口、记录数组步长。字典和集合至少覆盖构建、删除重插、完成和有序遍历 |
| [共享环](../../../examples/cycle.lite)及[资源样例](../../experiments/resources-v0.5.0.md) | 普通复制、引用计数、移交、覆盖与有条件清理。纯空句柄、嵌套共享分配、环、可追踪字段及普通资源清扫。区分可用 `--no-gc` 的程序和必须拒绝的程序 |
| 驱动标准库小例 | 分别用两条路径编译标准库调用方，读写含零字节的数据、直接调用参数回显工具、超时退出并回收、校验写入失败与撤销。驱动本身由已扩展种子编译 |

语义检查覆盖所选目标全部定义，包括未调用的错误函数。生成按实际需要收集实例及取址依赖。对合法但未迁移的可达操作，返回 `unsupported`、所缺能力、实例路径、首个来源及覆盖范围，停止新路径。坏输入按源码错误处理，不能用 `unsupported` 掩盖。新增能力若超出表内，独立列出验证结果。暂不承诺新后端编译大型 parser、resolver、checker 或 native 全体源码。

## 3. 驱动与标准库的最小增量

按[标准库设计](driver-library.md)实施。现有 `List<byte>` 拥有内容，`ListView<byte>` 同步借用，`ListBuilder<byte>` 负责追加。受信任的独占资源只经工厂构造，沿用 `mut` 与 `move` 规则。下表列出本版实现的接口，公开签名和错误分支以同版本标准库为准。

| 模块 | 首批接口 | 需要调用者知道的约束 |
| --- | --- | --- |
| `std.binary` | `ReadU16LE`、`ReadI32LE`、`AppendI32LE` | 明示字节序，先验边界。越界返回类型化错误，不能由未对齐指针加载代替 |
| `std.fs` | `ReadPrefix`、`EnsureDirectory`、`WriteUtf8`、`WriteBytes` | 前缀读取允许提早结束，已有 `ReadBytes` 保持完整读取和限额。写入显式选择 `CreateNew` 或 `CreateOrReplace`，保留 UTF-8 原始字节 |
| `std.fs` | `BeginWrite`、`FileWriter`、`Commit`、`Abort` | 小文件整份写和多段 IR 共用暂存。提交或撤销消费写入器，失败也不能重用。未提交时只撤销。新错误类型不扩张旧 `FsError` |
| `std.fs` | `CreateTempDirIn`、`TempDir`、`CloseTempDir`、`KeepTempDir` | 独占同卷暂存，显式保留才交出责任。确认身份和进程结束再清理，拒绝跟随外部链接 |
| `std.process` | `Run`、`RunSpec`、`RunResult` | 可执行路径、参数列表、工作目录和环境分开，无 Shell。标准流用字节，分别设上限并并发排空。非零退出、超时、启动或回收错误可区分。诊断可标记截断，协议与产物必须完整 |
| `std.env` | `Get`、`ExecutablePath` | 区分缺失与空值，禁止把环境值批量写入日志。保留 `CurrentDirectory`，不改全局目录或环境 |

写入需要暂存空间。捕获保留量受上限约束。`move` 后调用者不能再清理同一资源。`fs.write`、`fs.publish`、`fs.remove`、`env.read`、`process.run` 分开报告静态可能、计划与实际发生。对子程序自身的任意外部访问不作推断。构建需要的文件摘要、发布代次与排他协调先使用窄的通用宿主原语，语言决策保留在驱动。M0 列明原语和 ABI，禁止将编译、查找目标或读取答案封成宿主函数。

## 4. 用户如何构建

以下各行展示独立调用方式。`--locked` 例要求事先生成并核实锁文件。单文件模式仍不搜索相邻工程。`--target` 是入口，`--platform` 是机器平台，首版只支持 `windows-x64`。`--profile` 是构建配置，`--jobs` 是正整数并发上限。

```powershell
lite build main.lite --no-gc
lite build --project selfhost/lite.toml --target native --no-gc --profile release
lite build --project selfhost/lite.toml --all-targets --jobs 2 --profile dev
lite build --project selfhost/lite.toml --target lexer --plan --why --json --json-version 2
lite toolchain show --json
lite toolchain lock --project selfhost/lite.toml
native.exe build --project selfhost/lite.toml --target lexer --no-gc --profile release --locked --reproducible
lite build --backend selfhost main.lite --emit llvm-ir --no-gc
```

- **配置。** 双端支持[清单示例](build.md)的 `[build]`、`[profile.dev]`、`[profile.release]`。显式参数优先于项目及内置默认。`gc = "forbid"` 与 `--no-gc` 只会收紧约束。未知字段、重复定义、单选与全选冲突均拒绝。已有清单和单文件未选择新配置时保留旧策略，模块不额外优化、目标机器等级 2。显式配置采用下表。
- **工具。** 显式工具选择、具名配置、随包工具、受控系统发现依次解析。锁文件 `lite.toolchain.lock` 由明确命令写入，区分种子及 native 身份、标准库、ABI、工具及其库、运行库、链接环境和有效配置。隔离时只验证所选路径的依赖，不要求种子存在。缺失、冲突或不能验证时，在启动相应工具前失败，不联网、不换实现。旧 `LITE_LLC` 属于显式选择，能力不足时报告原因。`LITE_PYTHON` 只用于显式开发对照。
- **配置与安全。** 测试运行库、调试信息、复现策略和 GC 独立选择。各配置执行同一套安全规则。固定工具版本及 CPU 基线。单列运行时 trap 的原始位置，优化后的失效变量报告不可用。PDB 单独交付，先验证行号、地址及版本匹配。
- **输出。** `--emit mir|llvm-ir|obj` 在对应阶段停止，只发布已验证的所选产物。`mir` 限新路径。兼容模式保留文件旁的 exe 和项目 `.lite/<目标>/<目标>.exe`，单目标最后切换入口。新路径与新配置各用独立输出位置。多文件和全目标以版本目录及一个清单整体发布，返回确切路径和代次，旧直接路径不冒充最新版本。必须的配套文件未完成前不能切换。发布状态与后续清理状态分开。
- **调度。** 种子负责多目标和有界并行。native 的独立单目标路径可串行完成，支持锁定、配置、受控发布与无缓存复建。全目标请求不能顺序覆盖部分旧程序后报告整组成功。跨请求按内容复用先落在种子的目标、对象和链接阶段，不要求把整个调度器自举。

| 配置 | LLVM 模块优化 | 目标机器等级 | 首个用途 |
| --- | --- | ---: | --- |
| `dev` 默认 `fast-build` | 不追加模块优化 | 0 | 快速调试和行号 |
| `release` 默认 `speed` | O2 | 2 | 常规发布 |
| `release` 选择 `size` | Oz | 2 | 用 `--optimize size` 或清单选择，另测部署体积 |

## 5. 给 AI 的最小可查询结果

```powershell
lite mir --project selfhost/lite.toml --target lexer --file src/cmd/lexer/main.lite --offset 2299 --why --max-bytes 4096 --json
lite build --project selfhost/lite.toml --target lexer --timings --why --json --json-version 2
lite verify --mir
lite verify --diff --case boundary
lite verify --random --seed 60000
lite verify --replay cases/failure-001
lite verify --reduce cases/failure-001
lite verify --repro --project selfhost/lite.toml --all-targets --locked
lite verify --bootstrap --stage lexer --project selfhost/lite.toml --locked
```

第一行使用[冻结词法器](../../experiments/mir-v0.5.0.md)的坐标，新源码按实际位置重算。`boundary` 指首页用例。`cases/failure-001` 代表工具保存的一个失败目录。`--stage lexer` 的成功只覆盖该阶段，不能在整编译器尚未迁移时报告完整自举通过。

- `mir --why` 先返回快照、目标、函数和实例、阶段、原始区间、操作、关键入边、条件与规则，按需展开位置、布局、调用约定、退出责任、根与优化依据。错误工程保留可独立证明的事实，拒绝发布不完整正文。块号不跨快照复用。
- `--plan` 只读，不创建工作目录或锁文件，不执行外部工具与用户程序。`--why` 区分计划、实际和未知。`--timings` 给出阶段、缓存原因和关键路径。按构建身份提供目标布局、映射、节大小和链接依赖。先用报告与项目验证工具承担体积、基准和采样复核，暂不要求独立的 `layout`、`abi`、`size`、`bench`、`profile` 子命令。
- 旧命令普通 JSON 保持 v1，显式 v2 继续支持。新命令和需要新增字段的新调用用 v2，显式不兼容版本要报错。沿用[字节预算与续页](../v0.5.0/type-queries.md)，含末尾 LF。首屏目标 4 KiB，不能容纳时显式提示。覆盖、证据质量与展示进度分开。完整明细和原始产物独立保存。
- 成功退出 0，源码拒绝或已得到的验证失败退出 1，参数、工具、内部错误及未能完成必要验证退出 2。验证另报 `passed / failed / diverged / unsupported / timeout / unstable`。只有 `passed` 计入通过。产物发布另报未发布、已发布、被新代取代或需复核。发布后清理失败不能声称已经回滚。用户程序的退出码放在运行记录中。

## 6. 四项旧诊断分歧的裁定

对[资源反例](../../experiments/resources-v0.5.0.md)和[缺少 yield](../../experiments/lowering-v0.5.0.md)按下表先写手工期望，再分别改两端。保留 v0.5.0 原始记录。使用原始 UTF-8 字节半开区间。每个调整都要复核现有事件、v1/v2 和 AI 修复输入。

| 编号 | 主位置与依据 | 有意改变什么 |
| --- | --- | --- |
| E0203 | 非法复制的 `b` [146,147)，关联声明 [79,80) | Rust 补足独占值来源，不自动选择复制或移交 |
| E0205 | 失效接收者 `b` [171,172)，关联移交 [154,155)。首页反例为 [390,391) 与 [334,335) | 接收者访问为 error，依赖它的成员访问为 blocked。保留可独立得出的声明与类型 |
| E0501 | 在嵌套实参例中指向首个实际求值的共享分配 [135,150)，保留外层构造 [123,168) 的上下文 | 记录按求值顺序得到的依赖证据。不同分支未必都执行，仍按保守规则拒绝 `--no-gc` |
| E0704 | 可能无结果结束的右花括号 [72,73)，关联整个块 [34,73) | 诊断标记缺出口，依赖该结果的初始化被阻断。已有合法分支仍可查，禁止自动补默认值 |

这些位置只对对应夹具成立。改变排版、嵌套和别名时按语义重新定位，不能对偏移打补丁。保留[类型事件 v1](../../../tests/checker/protocol.md)的原始字段。新增 MIR 与构建报告独立版本化，不把检查事件流反序列化为生成输入。

[开工方案](README.md) · [实施顺序](implementation.md) · [放行条件](acceptance.md)
