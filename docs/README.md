# LiteLang 设计进度

LiteLang 的目标是生成原生程序，保留 C# 风格的表达便利，重视执行性能和部署体积。我们从以 AI 为主的开发过程出发，先讨论能观察到的行为，允许语法随原型演进。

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
| 仓库协作与提交 | 现有约定 | [AGENTS.md](../AGENTS.md) · [提交规范](git-commit-convention.md) |

## 要验证的设计问题

1. **内存行为**　给同一组缓冲区用例写出候选接口，比较调用方能推断的信息、错误位置和复制成本。
2. **原生编译**　首版已验证检查、构建和运行。继续测量更大值类型的复制、编译耗时与静态运行库开销。
3. **AI 修改任务**　已完成玩家快照和三项词法器接口实验。具备通用缓冲区和集合后，再复测队列实验，记录正确性、额外上下文、修复次数、分配和复制。

## 文档如何演进

- 在 `design/` 比较语言行为，在 `architecture/` 描述可能的实现。给示例标明状态，避免把伪代码当成语法承诺。
- 在 `experiments/` 写清任务、可观察结果和验证方式。实测结果附上输入和运行条件。
- 达成共识后，在 `decisions/` 记录决定、理由和代价，同步更新本索引。规则稳定后再将可检验的语言行为整理成规范。

[返回项目首页](../README.md)
