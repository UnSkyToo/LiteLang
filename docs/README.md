# LiteLang 设计进度

LiteLang 的目标是生成原生程序，保留 C# 风格的表达便利，重视执行性能和部署体积。我们从以 AI 为主的开发过程出发，先讨论能观察到的行为，允许语法随原型演进。

## v0.6.0 · 从源码独立构建词法器（已实现）

**[先看完整开工方案](design/v0.6.0/README.md)。** 决策 0041–0050 及版本范围已批准。新增第五个自举入口 `cmd.native`，在隔离 Rust 种子后由 LiteLang 单独驱动 `cmd.lexer` 的原生构建。默认编译器仍由 Rust 提供。完整自举另行验收。见 [Windows x64 验收记录](experiments/v0.6.0-windows-x64.md)和[八组独立维护实操](experiments/v0.6.0-ai.md)。

| 实施问题 | 对应材料 |
| --- | --- |
| 新旧路径各自支持什么，调用方需要改什么 | [整合、标准库、命令与诊断迁移](design/v0.6.0/integration.md) |
| 如何拆开依赖、安排并行工作 | [M0–M7 实施顺序](design/v0.6.0/implementation.md) |
| 如何证明生成正确、能读入修改后的源码 | [A01–A36 放行条件](design/v0.6.0/acceptance.md) · [v0.5.0 箭头变更与第五目标接入试验](experiments/lexer-rebuild-v0.5.0.md) |

### 设计决策与前置证据

[决策 0041](decisions/0041-mir-and-backends.md)选定统一 LiteLang MIR、分阶段验证与独立 LLVM 后端的方向。[决策 0042](decisions/0042-mir-body-and-places.md)确定正文、基本块、指令、局部、临时值及存储路径的组织方式。见 [MIR 数据模型](design/v0.6.0/mir.md)与[互斥借用和错误清理实验](experiments/mir-v0.5.0.md)。

[决策 0043](decisions/0043-structured-lowering.md)确定六项 [Lowering 方向](design/v0.6.0/lowering.md)，涵盖条件、循环、匹配、块结果、可选值和失败出口。[v0.5.0 调用顺序实验](experiments/lowering-v0.5.0.md)记录两个结果相同但行为不同的反例，以及缺少 `yield` 时两端诊断的差异。

[决策 0044](decisions/0044-mir-ownership-and-cleanup.md)确定七项 [MIR 资源管理方向](design/v0.6.0/resources.md)，包括所有权、存储期、复制与移交、引用计数、清理展开与 GC 根。[v0.5.0 资源实验](experiments/resources-v0.5.0.md)对照列表快照、临时所有者、部分构造、共享环及诊断证据。

[决策 0045](decisions/0045-layout-abi-and-instances.md)确定七项[布局与 ABI 方向](design/v0.6.0/abi.md)，涵盖记录与枚举、参数传递、结果槽、闭包入口和泛型代码生成。[v0.5.0 布局实验](experiments/abi-v0.5.0.md)核对 MSVC、LLVM、词法器布局和静态分派。

[决策 0046](decisions/0046-native-backend-and-bootstrap.md)确定七项 [LLVM 生成与构建方向](design/v0.6.0/backend.md)，包括后端接口、目标文件、预编译运行库、链接和分阶段自举。[v0.5.0 后端实验](experiments/backend-v0.5.0.md)对照原生 LLVM 适配、静态运行库和两种链接器。

[决策 0047](decisions/0047-driver-standard-library.md)确定七项[驱动标准库方向](design/v0.6.0/driver-library.md)，涵盖二进制数据、文件写入、临时目录、进程、标准流、环境与产物发布。[v0.5.0 驱动实验](experiments/driver-v0.5.0.md)记录实际复制成本、跨语言参数与双流对照以及清单写入失败时的产物状态。

[决策 0048](decisions/0048-build-graph-and-reproducibility.md)确定七项[构建系统方向](design/v0.6.0/build.md)，涵盖项目配置、工具链、缓存、增量边界、并行调度和复现验证。[v0.5.0 构建实验](experiments/build-v0.5.0.md)核对四目标共享输入、等时间戳修改、PE 时间戳、重链接和归档结果。

[决策 0049](decisions/0049-optimization-and-debugging.md)确定七项[优化与调试方向](design/v0.6.0/optimization.md)，涵盖构建配置、LLVM 流水线、符号、安全检查、性能工具和 AI 优化解释。[v0.5.0 优化实验](experiments/optimization-v0.5.0.md)比较八组配置的目标生成、原生工作负载、故障位置和 Windows 行号符号。

[决策 0050](decisions/0050-native-verification-and-bootstrap.md)确定七项[正确性验证方向](design/v0.6.0/verification.md)，涵盖 MIR 验证、独立期望、双实现差分、受限随机程序、优化等价性、失败缩减和自举验收。[v0.5.0 验证实验](experiments/verification-v0.5.0.md)对照固定种子、等价改写、人工故障和已知诊断差异。

## v0.5.0 · 独立语义检查与 AI 类型解释

[v0.5.0](design/v0.5.0/README.md) 增加用 LiteLang 编写的独立检查器，检查包含自身的四个自举目标。Rust 种子在有错误的工程中也能返回可复核的类型和权限依据。八项决策、语言整合规则、协议和补充选择均已批准。见 [Windows x64 验收](experiments/v0.5.0-windows-x64.md)与[八组 AI 实操](experiments/v0.5.0-ai.md)。

- 审查调用方变化，先看[语言整合规则](design/v0.5.0/language.md)和[兼容与迁移](design/v0.5.0/migration.md)。
- 审查自举范围和交付，见[检查器与对照协议](design/v0.5.0/checker.md)、[实施计划](design/v0.5.0/implementation.md)和[验收清单](design/v0.5.0/acceptance.md)。

| 方向 | 决策 | 设计与 v0.4.0 前置证据 |
| --- | --- | --- |
| 名义类型身份与项目快照内驻留 | [0033](decisions/0033-type-identity-and-interning.md) | [类型池](design/v0.5.0/type-identity.md) · [驻留原型](experiments/type-pool-v0.4.0.md) |
| 局部双向推导、局部标注与转换白名单 | [0034](decisions/0034-local-type-inference.md) | [推导与兼容性](design/v0.5.0/inference.md) |
| 多契约来源、独立方法泛型与实例 | [0035](decisions/0035-members-and-instances.md) | [成员解析与实例化](design/v0.5.0/members.md) |
| 泛型接口、显式实现和约束组合 | [0036](decisions/0036-generic-interfaces.md) | [接口与能力检查](design/v0.5.0/interfaces.md) |
| 函数类型、显式捕获和借用闭包 | [0037](decisions/0037-functions-and-borrowed-closures.md) | [函数与闭包](design/v0.5.0/functions.md) · [排序回调实验](experiments/callbacks-v0.4.0.md) |
| 按正文记录事实、按需生成有类型的中间表示 | [0038](decisions/0038-body-type-facts-and-ir.md) | [检查器数据结构](design/v0.5.0/typed-ir.md) · [不完整工程实验](experiments/type-facts-v0.4.0.md) |
| 所有权检查迁移、受限两阶段借用与清理 | [0039](decisions/0039-ownership-and-flow.md) | [所有权与控制流](design/v0.5.0/ownership-flow.md) · [移交与退出实验](experiments/ownership-flow-v0.4.0.md) |
| 类型依据、诊断引用、预算分页与候选验证 | [0040](decisions/0040-type-queries-and-diagnostics.md) | [AI 类型查询与诊断](design/v0.5.0/type-queries.md) · [查询与修复实验](experiments/type-queries-v0.4.0.md) |

## v0.4.0 · 名称解析自举与 AI 语义查询

**[v0.4.0](design/v0.4.0/README.md) 已批准并实现。** 由 LiteLang 编写的 `resolver.exe` 直接分析自身多目标工程，支持从定位声明到验证修改的工作流程。见[集成决策](decisions/0032-resolver-integration.md)、[名称事件 v1](design/v0.4.0/events.md)和[本版验收](experiments/v0.4.0-windows-x64.md)。[前置实验](experiments/resolver-v0.3.0-baseline.md)记录旧版在重复声明、相等性、借用泛型和跨模块定位上的表现。

| 讨论方向 | 已采纳决策 | 实现与验收 |
| --- | --- | --- |
| 结构相等、哈希、接口与泛型 | [0029 相等与键](decisions/0029-equality-and-keys.md) · [0030 静态接口](decisions/0030-static-interfaces.md) · [0031 借用泛型](decisions/0031-borrow-generics.md) | [语言与调用权限](design/v0.4.0/language.md) |
| 保留首次声明，按插入顺序遍历 | [0022 集合与展开](decisions/0022-ordered-collections.md) | [集合与构建器](design/v0.4.0/collections.md) |
| 跨文件加载和多入口构建 | [0024 路径、参数与效果](decisions/0024-paths-arguments-and-effects.md) · [0025 目录模块](decisions/0025-directory-modules.md) | [文件系统](design/v0.4.0/files.md) · [模块与项目](design/v0.4.0/modules.md) |
| 名称驻留、声明身份、作用域和遮蔽 | [0023 身份](decisions/0023-name-and-symbol-identity.md) · [0026 作用域](decisions/0026-scope-and-name-resolution.md) | [身份管理](design/v0.4.0/identity.md) · [查找规则](design/v0.4.0/resolution.md) · [独立 resolver](design/v0.4.0/resolver.md) |
| 查询、上下文、影响与重命名 | [0027 统一查询](decisions/0027-semantic-queries.md) · [0028 上下文和修改](decisions/0028-context-impact-and-changes.md) | [查询协议](design/v0.4.0/queries.md) · [受限重命名与 ChangeSet](design/v0.4.0/context.md) |
| 集成与交付 | [编译器优先](decisions/0003-compiler-first.md) | [迁移清单](design/v0.4.0/migration.md) · [M0–M6 实施](design/v0.4.0/implementation.md) · [A01–A21 验收](design/v0.4.0/acceptance.md) |

## v0.3.0 · 解析器自举与 AI 修复

本版已批准并通过 Windows x64 验收。先读[双文件样例](design/v0.3.0/README.md)和[验收记录](experiments/v0.3.0-windows-x64.md)。[旧版前置实验](experiments/parser-v0.2.0-baseline.md)仅供回归对照，跨任务实现约定见[内部接口](design/v0.3.0/m0.md)。

| 讨论方向 | 对应决策 | 实现与验收 |
| --- | --- | --- |
| 类型参数、可选值与错误传播 | [0014 值泛型](decisions/0014-value-generics.md) · [0017 Option](decisions/0017-option-and-propagation.md) | [语言与语法](design/v0.3.0/language.md) · [迁移](design/v0.3.0/migration.md) |
| 独占值、封装与可写借用 | [0015 整体移交](decisions/0015-unique-ownership.md) · [0018 成员与字段路径](decisions/0018-module-members.md) | [所有权与模块](design/v0.3.0/ownership.md) |
| 列表、切片、下标与遍历 | [0016 不可变列表与视图](decisions/0016-list-views.md) | [集合与循环](design/v0.3.0/collections.md) |
| 开发第一份 LiteLang 解析器 | [0019 建树与 ID](decisions/0019-parser-and-node-ids.md) | [解析器与 AST](design/v0.3.0/parser.md) · [对照协议](design/v0.3.0/protocol.md) |
| 多错误与 AI 修改 | [0020 恢复与修复](decisions/0020-recovery-and-fixes.md) | [诊断](design/v0.3.0/diagnostics.md) · [lite fix](design/v0.3.0/fix.md) |
| 工程分工与交付 | [自举路线](design/self-hosting.md) | [M0–M6 实施顺序](design/v0.3.0/implementation.md) · [A01–A20 验收](design/v0.3.0/acceptance.md) |

## v0.2.0 · 迁移词法器

[v0.2.0](design/v0.2.0/README.md) 已批准并在 Windows x64 验收。Rust 种子能把两份 LiteLang 源码编译为可扫描自身的独立词法器。先看[验收记录](experiments/v0.2.0-windows-x64.md)和[决策 0013](decisions/0013-lexer-release.md)。[自举路线](design/self-hosting.md) 说明后续如何逐步达到无 Rust 重建。

| 阅读主题 | 对应文档 |
| --- | --- |
| 功能、语法和 I/O | [语言规则](design/v0.2.0/language.md) · [模块与标准库 API](design/v0.2.0/io-stdlib.md) |
| 编译器和自举 | [词法事件协议](design/v0.2.0/lexer.md) · [工程改造与并行分工](design/v0.2.0/implementation.md) |
| 交付判定 | [验收矩阵、AI 盲测和发布清单](design/v0.2.0/acceptance.md) |

## v0.1.0

首版已批准并在 Windows x64 验收。先读 [v0.1.0 的两个示例](design/v0.1.0/README.md)，再按需要查看[语言规则与反例](design/v0.1.0/language.md)、[编译器与工具接口](design/v0.1.0/compiler.md)和[构建说明](../README.md)。

## 当前可以依赖什么

| 主题 | 状态 | 从哪里读起 |
| --- | --- | --- |
| AI 编写、人类审查、局部简洁和接口明确 | 已采纳的设计原则 | [决策 0001](decisions/0001-ai-first.md) |
| 值语义、读写权限、可选 GC、Rust 与 LLVM | 首版已采纳 | [决策 0002](decisions/0002-native-v0.1.md) |
| 用编译器自举过程检验语言特性 | 已采纳的长期方向 | [决策 0003](decisions/0003-compiler-first.md) |
| 封闭枚举的 `match` 禁止兜底 | v0.2.0 已实现 | [决策 0004](decisions/0004-explicit-enum-matches.md) |
| `match` 语句和表达式 | v0.2.0 已实现 | [决策 0005](decisions/0005-match-expressions.md) |
| 显式 `yield` 的块表达式 | v0.2.0 已实现 | [决策 0006](decisions/0006-block-expressions.md) |
| 用 `throws E` 声明可恢复错误 | v0.2.0 已实现 | [决策 0007](decisions/0007-typed-throws.md) |
| 单一错误类型与枚举组合 | v0.2.0 已实现 | [决策 0008](decisions/0008-single-error-type.md) |
| 跨类型错误映射 `?(错误类型.分支)` | v0.2.0 已实现 | [决策 0009](decisions/0009-explicit-error-mapping.md) |
| `StringView` 受限编译期借用，不参与引用计数 | v0.2.0 已实现 | [决策 0010](decisions/0010-borrowed-string-views.md) |
| `byte` 可无损提升到 `int`，`char` 无隐式转换 | v0.2.0 已实现 | [决策 0011](decisions/0011-byte-promotion.md) |
| 词法器迁移与 AI 修改实验 | 本机实测 | [v0.2.0 交付条件](design/v0.2.0/acceptance.md) |
| 最小模块、限定访问和命名约定 | v0.2.0 已实现 | [决策 0012](decisions/0012-minimal-modules.md) |
| 标准输入输出和标准库接口 | v0.2.0 已实现 | [I/O 与标准库](design/v0.2.0/io-stdlib.md) |
| 玩家修改、环回收、链接与性能基线 | 本机实测 | [v0.1.0 Windows x64 验收](experiments/v0.1.0-windows-x64.md) |
| 通用缓冲区、参数保留与回收 | 后续讨论 | [内存管理](design/memory.md) |
| 调用者能否安全复用或移交数据 | 待验证 | [实验 001](experiments/queue-buffer.md) |
| 检查、诊断、代码生成与链接 | 早期架构讨论 | [编译器与工具接口](architecture/compiler.md) |
| 编译器自举、快照与修复 | v0.3.0 已实现 | [决策 0021](decisions/0021-parser-integration.md) · [Windows x64 实测](experiments/v0.3.0-windows-x64.md) |
| 仓库协作与提交 | 现有约定 | [AGENTS.md](../AGENTS.md) · [提交规范](git-commit-convention.md) |

## 要验证的设计问题

1. **内存行为**　给同一组缓冲区用例写出候选接口，比较调用方能推断的信息、错误位置和复制成本。
2. **原生编译**　首版已验证检查、构建和运行。继续测量更大值类型的复制、编译耗时与静态运行库开销。
3. **AI 修改任务**　已完成玩家快照和三项词法器接口实验。列表快照与缓冲移交已实测，具备通用可变字节缓冲区后再复测完整队列实验，记录正确性、额外上下文、修复次数、分配和复制。

## 文档如何演进

- 在 `design/` 比较语言行为，在 `architecture/` 描述可能的实现。给示例标明状态，避免把伪代码当成语法承诺。
- 在 `experiments/` 写清任务、可观察结果和验证方式。实测结果附上输入和运行条件。
- 达成共识后，在 `decisions/` 记录决定、理由和代价，同步更新本索引。规则稳定后再将可检验的语言行为整理成规范。

[返回项目首页](../README.md)
