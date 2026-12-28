# 在 LiteLang 中协作

LiteLang v0.3.0 已有 Windows x64 原生编译器、独立词法器、解析器和源码修复工具。目标是兼顾执行速度和部署体积。开发以 AI 为主，人通过接口、示例和验证结果审查行为。

## 按任务读取上下文

先看 [文档索引](docs/README.md) 中相关的条目，再读任务需要的文件。

首版已采纳的行为见 [v0.1.0](docs/design/v0.1.0/README.md) 和[决策 0002](docs/decisions/0002-native-v0.1.md)。旧草案用于理解讨论背景。

当前模块、语言、运行库和自举组件的边界见 [v0.2.0](docs/design/v0.2.0/README.md)。词法行为变化须同时复核独立语料、种子前端与 LiteLang 扫描器。

当前规则从 [v0.3.0](docs/design/v0.3.0/README.md) 按任务进入专题。[迁移清单](docs/design/v0.3.0/migration.md)说明与旧版语法的差异。修改解析行为须对照[事件协议](docs/design/v0.3.0/protocol.md)、双实现与手写期望。改动修复行为还要复查[快照、应用与回滚](docs/design/v0.3.0/fix.md)。旧版前置实验只作基线。

- 修改设计时，先看 [0001 · 面向以 AI 为主的开发](docs/decisions/0001-ai-first.md)。内部可以简洁，调用方能观察到的行为要清楚。
- 规划语言特性时，按[决策 0003](docs/decisions/0003-compiler-first.md)从[自举路线](docs/design/self-hosting.md)中的实际编译器代码出发。说明现有写法的困难、最小通用能力、验证用例和暂缓其他方案的理由。
- 编写 v0.2.0 的 LiteLang 示例时，按[决策 0012](docs/decisions/0012-minimal-modules.md) 使用小写模块路径和 PascalCase 函数、方法及类型名。导入 `std.io` 后用 `io.WriteLine`、`io.OutputError` 等限定名。
- 涉及赋值、传参、生命周期或内存成本时，对照 [内存设计](docs/design/memory.md) 和 [缓冲区实验](docs/experiments/queue-buffer.md)。
- 涉及检查、诊断或原生代码生成时，查看 [编译器架构草案](docs/architecture/compiler.md)。
- 排查 LLVM 和 Python 路径时，按全名检查 `LITE_LLC` 和 `LITE_PYTHON`。例如用 `Test-Path Env:LITE_LLC` 确认变量是否存在。其他同前缀变量可能含有凭据，避免按前缀打印环境变量值。

## 修改原则

1. 区分已采纳的决策、讨论中的候选和实验结果。伪代码只演示行为，不固定语法。`master` 上的旧版解释器仅作历史参考。
2. 改动公开行为时，从调用点说明前后差异，给出正常用例和一个会暴露错误的反例。说明新增的分配、复制或调用方义务。
3. 若改动涉及 AI 反馈，检查人和工具能否定位到同一处原因。修复不能悄悄改变数据、错误路径或资源生命周期。
4. 设计尚有争议时，在对应草案中写清取舍和验证办法。已达成的决定单独记录并更新索引。修改既有决定时保留变更原因。

## 交付前

- 运行 `cargo test --locked`。原生验证和发布检查见[项目首页](README.md)。文档变更检查相对链接、示例和状态标注，运行 `git diff --check` 和 `git diff --cached --check`。这两条命令都不覆盖未跟踪文件。
- 说明实际做过的检查、没有验证的假设和剩余风险。实验计划与实测结果分开写。
- 涉及 Git 提交时遵循 [提交规范](docs/git-commit-convention.md)，包括英文主题和正文。
