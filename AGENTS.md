# 在 LiteLang 中协作

LiteLang v0.6.0 有 Windows x64 原生编译器、独立词法器、解析器、名称解析器、类型与所有权检查器、原生构建驱动，以及语义查询和受限源码修改工具。目标是兼顾执行速度和部署体积。开发以 AI 为主，人通过接口、示例和验证结果审查行为。

## 按任务读取上下文

先看 [文档索引](docs/README.md) 中相关的条目，再读任务需要的文件。

首版已采纳的行为见 [v0.1.0](docs/design/v0.1.0/README.md) 和[决策 0002](docs/decisions/0002-native-v0.1.md)。旧草案用于理解讨论背景。

文件模式、标准流和词法行为见 [v0.2.0](docs/design/v0.2.0/README.md)。词法行为变化须同时复核独立语料、种子前端与 LiteLang 扫描器。

泛型、列表、可选值与所有权从 [v0.3.0](docs/design/v0.3.0/README.md) 进入专题。旧实验只作基线，`tests/fixtures/v03/selfhost` 六份冻结源码应保持原样。

目录模块、名称和集合从 [v0.4.0](docs/design/v0.4.0/README.md) 和[上版迁移清单](docs/design/v0.4.0/migration.md)进入。`tests/fixtures/v04` 固定 `dd9983c` 的三目标工程、标准库、旧断言和对照输入。保留旧包、报告和评审材料，历史 2,407 处延后使用只适用于这份冻结工程。

[v0.5.0](docs/design/v0.5.0/README.md) 的决策 0033–0040、[语言规则](docs/design/v0.5.0/language.md)与[迁移清单](docs/design/v0.5.0/migration.md)是现有语言基线。类型与实例身份限于同一快照。分别验证所属类型和方法实参、全部契约来源、具体调用边、捕获权限、循环回边与退出清理。用 [batch.lite 的完整示例](docs/design/v0.5.0/README.md)核对调用、反例与原生行为。

本轮按 [v0.6.0 开工方案](docs/design/v0.6.0/README.md)、决策 0041–0050 和[整合范围](docs/design/v0.6.0/integration.md)实施。先按 [M0–M7 分工](docs/design/v0.6.0/implementation.md)和 [A01–A36 验收](docs/design/v0.6.0/acceptance.md)定位任务，再读对应专题。`2bbf492` 是四目标历史基线，9,747 处补全只对应这份冻结输入。当前工程包含 `native = "cmd.native"` 后重新核对全部目标，区分规划、实现和实测结果。

修改可导入的 `std/*.lite` 后运行 `python -I tools/embed_std.py` 同步标准库原文。语法、绑定或检查改动要同时复核 Rust、LiteLang 和独立手写期望。

- 对照词法 v1、[语法事件约定](docs/design/v0.3.0/protocol.md)的 [v2](tests/v03_protocol/nodes-v2.txt) 历史投影和 [v3](tests/v03_protocol/nodes-v3.txt) 新节点、[名称事件 v1](docs/design/v0.4.0/events.md) 与[类型事件 v1](tests/checker/protocol.md)。保持原始 UTF-8 字节半开区间，名称阶段的 `deferred` 成员留给检查阶段补全。
- [独立 checker](docs/design/v0.5.0/checker.md) 直接读清单、源码和同版内嵌标准库。分别检查各目标及其合并结果，核对明细和 `--count-only` 汇总。不可调用其他前端或载入预生成答案。`checker-reference.exe` 仅作测试对照。默认检查、查询、重构和原生生成由 Rust 种子承担。
- [独立 native](docs/design/v0.6.0/backend.md) 直接使用进程内的语义事实。按[验证契约](docs/design/v0.6.0/verification.md)核对控制流、移交、清理、根、ABI 和原生副作用。显式选新后端时不能回退。A32 必须移走种子、其他前端、Python、预生成输入及缓存，由 LiteLang 驱动独立从源码构建词法器，再用[扫描规则改动](docs/experiments/lexer-rebuild-v0.5.0.md)复核。完整自举后续单独验收。
- 失败要保留可重放输入、独立预期与首次可见差异。不得只为匹配新实现刷新预期或移除语料。区分编译器内部错误、源码错误、尚未支持、分歧与未完成验证。

检查改名、影响分析或修复行为时，复核[查询契约](docs/design/v0.4.0/queries.md)、[类型解释与诊断引用](docs/design/v0.5.0/type-queries.md)、[多目标覆盖和写入保护](docs/design/v0.4.0/context.md)以及[修复与回滚](docs/design/v0.3.0/fix.md)。旧命令默认 JSON v1，另测显式 v2。新入口 `type`、`ownership`、`explain` 和 `context --intent fix` 用 v2。分开核对可靠事实、受阻范围和分页，预算包含末尾 LF。单个目标的完整结果不能代替项目覆盖。陈旧引用、游标、分页结果和外部候选均不能授权写入。`impact --patch` 的检查结论与实际运行验证分开报告。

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

- 运行 `cargo test --locked`。原生验证和发布检查见[项目首页](README.md)和[当版验收清单](docs/design/v0.6.0/acceptance.md)。原生工具在 `target/toolchain`，修改运行库后用 `tools/setup-runtime.ps1` 重建四份归档。保留 `target/llvm` 作旧版对照。并行任务共用默认 `target`，可设 `CARGO_BUILD_JOBS=2`、`RUST_TEST_THREADS=2`，临时产物分放 `target/v06/<任务名>`。分工验证时由集成负责人统一跑全套并生成发布报告。
- 文档变更检查源码和解压目录两处的相对链接、示例字节、命令坐标及状态标注。`cargo test --locked --test docs` 定向核对示例，`python -I tools/check_delivery.py` 检查工作区，最终包再加 `--packages`。
- 用 `git status --short --untracked-files=all` 清点文件，逐份审查 `git diff`、`git diff --cached` 和未跟踪文件。运行 `git diff --check` 和 `git diff --cached --check`。这两条命令都不覆盖未跟踪文件。保留他人改动，提交、打标签和推送分别按授权执行。
- 说明实际做过的检查、没有验证的假设和剩余风险。实验计划与实测结果分开写。
- 涉及 Git 提交时遵循 [提交规范](docs/git-commit-convention.md)，包括英文主题和正文。
