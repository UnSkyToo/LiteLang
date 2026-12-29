# LLVM IR 生成、原生工具链与自举边界

**[决策 0046](../../decisions/0046-native-backend-and-bootstrap.md)已采纳，v0.6.0 的实现与复核见[验收记录](../../experiments/v0.6.0-windows-x64.md)。** [决策 0041](../../decisions/0041-mir-and-backends.md)确定独立 MIR 和 LLVM 首个后端，[决策 0045](../../decisions/0045-layout-abi-and-instances.md)确定布局和 ABI 的方向。程序名、命令和交付范围以[整合规则](integration.md)为准。[前置实验](../../experiments/backend-v0.5.0.md)使用 v0.5.0 的 Rust 种子，未实现 LiteLang 编写的 IR 生成器。

## 构建时谁需要什么

| 场景 | 已具备的能力 | 下一步 |
| --- | --- | --- |
| 部署生成的 exe | Windows x64 程序已经能独立运行，执行时不调用编译器、Python 或 LLVM | 继续检查导入表、启动路径和实际输出 |
| 用发行包检查、查询 | 现有 `lite.exe` 为 Rust 写成的已编译种子，检查和语义查询无需安装 Rust、Python 或 LLVM | 保持检查阶段独立，不为查询启动工具链 |
| 将用户程序构建为 exe | 现有种子生成 LLVM 文本，默认通过 CPython 和 llvmlite 生成 COFF，再编译 C 并链接 | 先使常规构建不调用 Python，开发包随附原生对象生成工具与预编译运行库 |
| 从源码重建语言编译器 | 当前 Rust 种子自身仍要 Cargo 和 Rust 工具链。已有四个独立 LiteLang 自举目标 | 逐步让新编译器编译自己的完整源码，验证 Stage 2、Stage 3 |
| 验证与发布 | 现有脚本和参考程序使用 Python、Rust、MSVC、SDK 等 | 单独管理验证环境，保留独立参考实现。工具分发、语言自举和发布脚本迁移分开验收 |

## 1. LLVM 文本生成器

从经过验证的具体 MIR、目标布局、调用约定、存活实例和运行库需求出发。建议实现带类型检查的 LLVM 写入接口。操作数区分常量、块内计算值、地址和全局符号。读写地址时必须携带内存类型与对齐依据。以确定顺序登记类型、常量、符号和签名，按函数体输出基本块与指令。允许递归引用已登记的符号。统一处理标识符、UTF-8 字节转义、字符串长度、链接可见性和符号冲突。

先给每个目标生成一份可读的 `.ll`。生成器可以分别写出声明、常量和函数，不强制把全模块复制到多个大字符串。块内 `ValueId` 映射为 SSA 结果，跨块的可定位值可以使用入口块栈槽和受控读写。保留整数溢出、字节范围检查、错误出口、清理和 GC 根的精确顺序。没有证明时不生成 `nsw`、`inbounds`、`noalias` 等额外承诺。

[scanner.Next](../../../selfhost/src/syntax/scanner/scan.lite) 的 `throws` 调用要先按 `FnAbi` 取得两个独立输出槽，再由状态选择有效出口。后端只读所选结果，不重新判断传播规则。借用、移交和析构在 [MIR 资源阶段](resources.md) 已经落实。目标工具不应再解析 LiteLang 语法、推断类型或决定是否释放资源。

## 2. 分离语言后端、目标文件工具和链接驱动

下面是职责示意，首版不需要动态插件或公开稳定的二进制接口。

```text
PlanTarget(checked, target, options)  → CodegenPlan
EmitModule(plan, sink)                → IR + origin map + required symbols
MakeObject(IR, target, pipeline)      → COFF + tool diagnostics
PlanLink(objects, runtime, SDK)       → LinkPlan
Link(plan, staging)                   → executable + map
```

`CodegenPlan` 描述确定的实例、ABI、布局、效果、根和清理。跨阶段按目标及快照检查归属。`LinkPlan` 描述入口、目标架构、使用的库及搜索路径、链接参数和预期产物。每个阶段都能独立报错、计时和复验。编译器内部按模块调用，保留命令行工具作为观测与发布入口。暂缓为每个 LLVM 指令复制一套后端无关的函数表。

## 3. 目标文件与优化

首版整目标一个 LLVM 模块和一个程序对象文件，延续静态分派和闭包取址依赖。以 `x86_64-pc-windows-msvc` 为首个目标，固定目标数据布局、LLVM 版本、CPU 特性、代码模型、重定位策略和优化选项。先校验 MIR，再解析并验证 LLVM 模块。对显式模块优化后的结果再次验证，检查生成文件确为预期的 COFF 目标，并核对必要的符号与重定位。

区分 LLVM 模块优化和目标机器代码生成等级。只传入 `llc -O=2` 不足以表明已经运行了 `opt` 的整套 O2 模块优化。可先提供便于重放的开发配置和经过验证的发布配置，分别记录流水线。保留按需重放的 `.ll`、优化后 IR、对象文件和链接映射。暂缓默认 LTO、跨模块缓存和多编译单元。实际构建耗时和峰值达到瓶颈时再拆分，并明确同一泛型实例由哪个单元提供。

## 4. 去掉常规构建对 Python 的依赖

现有 `src/native.rs` 已优先接受 `LITE_LLC`。省略时若找到项目内的 llvmlite，则使用 `LITE_PYTHON` 或 `python`，否则尝试 PATH 中的 `llc`。建议先保留这个对照入口，另提供固定版本的原生工具。短期可用官方 `opt` 和 `llc` 做参考。随开发包提供的小型驱动可用 LLVM 公开 C 接口完成解析、检查、运行选定优化、输出目标文件。驱动的职责应限定在通用 LLVM 操作。

先保留子进程隔离。版本、目标和优化策略由构建计划传入，输出可复验的诊断和状态。明确选择了某工具而该工具失败时，不静默切换到其他实现。将私有 llvmlite 入口限制在[可行性试验](../../experiments/backend-v0.5.0.md)中。正式原生工具需要独立构建、依赖清单、许可和包体比较。移除解释器不等于移除 LLVM。

## 5. 预编译运行库，显式选择依赖

| 层次 | 责任 |
| --- | --- |
| LiteLang 标准库 | `std.io`、`std.fs`、`std.path` 等的公开语义、类型和错误映射 |
| 编译器生成的辅助代码 | 特定类型的复制、释放、追踪布局、比较和哈希，闭包环境及入口适配 |
| `lite_rt.lib` | 由 `core`、`io`、`list`、`table`、`fs`、`args` 独立对象组成。按未解析符号选成员 |
| `lite_gc.lib` | 独立追踪回收器。只有验证过的 GC 构建计划才能列入 |
| 平台和 CRT | 内存、I/O、系统调用、启动与链接所需的平台库 |

现有种子对部分运行库需求扫描生成文本中的 `@lite_list_`、`@lite_fs_` 等。建议生成相关操作时登记所需符号和来源，按固定模块依赖表求闭包，例如 `fs`、`args` 都使用列表。分别记录被执行的效果和因取地址等原因仍需链接的符号。一个函数的地址可能进入程序，即使入口的动态路径没有执行它，仍可能产生重定位。不能由某个声明文本直接断定本次有 I/O。

`--no-gc` 在开始目标生成前按现行保守规则检查，链接时不提供 GC 库，并核对对象符号与映射。不可用链接器丢弃路径来绕过诊断。测试探针和发布运行库单独构建，以目标、运行库 ABI 修订、编译选项、CRT 模式、工具版本、源码和头文件摘要区分。先保留 C 实现和可复建源码，待语言具备必要能力后再逐模块迁移。

## 6. Windows 链接和可重放计划

首选 `link.exe`，把 `lld-link` 作为独立验证路径。产出 PE，保持现有控制台入口、`main` 与 `wmain` 的选择、退出码、流刷新、可选 GC 和测试探针语义。保留现有栈配置，明确 CRT、SDK 及目标架构。预编译 C 库后普通程序无需反复执行 `cl.exe`。更换链接器不会自动提供 CRT、系统导入库或 SDK。

只用参数数组调用工具，区分路径与选项，记录实际工具、版本、输入摘要和退出码。使用本次构建独有的暂存目录，成功后再发布 exe 和对应报告。旧文件、错误架构、未写出目标文件、混用 ABI、链接失败和过期计划都不得报告本次构建成功。

给 AI 的候选入口包括 `lite build --plan --json`、`--emit llvm-ir`、`--emit obj` 和 `--why`。先回答目标、阶段、出错类型、必要的命令、源码位置和重放方式，再按预算展开。将“计划需要”“目标实际引用”“链接后保留”“运行时观察到”分开。来源映射按实例、MIR 操作和原始 UTF-8 字节区间关联到生成的文本行，不能用优化后的行号直接定位源码。

## 7. 如何退出 Rust 种子依赖

1. **先验证不需要安装 Rust 或 Python 的用户构建。** 用已发布的种子、原生 LLVM 工具、预编译运行库及选定的链接环境，隔离 Cargo、rustc 和 Python，实测源码到 exe。这里还可能运行 Rust 编写的 `lite.exe`。
2. **v0.6.0 验收词法器。** 由种子编译一个用 LiteLang 写的 IR 生成器。复用自举项目的加载、语法、名称和语义模块。将当前 [check.Run](../../../selfhost/src/semantics/check/driver.lite) 中构建分析结果和输出事件的步骤分开，用进程内的类型事实和 MIR 生成代码。移走种子后从 `cmd.lexer` 的源码重新生成 `.ll`。由通用目标工具和链接器产生新 `lexer.exe`，和 Rust 参考、手写语料及反例核对。不能读已有 `program.ll`、调用 Rust 前端或用事件文本猜语义。
3. **逐步迁移驱动。** 当前标准库已有参数、只读文件和输出流，首个生成器可把 UTF-8 LLVM 文本写到 stdout，诊断写 stderr，外部驱动按原始字节保存并检查退出码。随后补齐受控文件写入、临时文件、替换、工具发现和进程执行。优先迁移 parser、resolver、checker 的生成，再覆盖编译器自身。生成器缺失能力时明确失败，不能悄悄回调种子。
4. **完整自举另行验收。** 固定源程序、标准库、运行库和工具链，按[自举路线](../self-hosting.md)隔离 Stage 0、1、2、3。Stage 1 必须能编译同一份编译器源码，比较 Stage 2 和 3 的 IR、目标文件及行为，最后用新编译器完成一次有意的源码变更。首版可继续依赖 LLVM、C 运行库和系统链接工具。同步迁移会阻断干净重建的脚本，例如 `tools/embed_std.py`。独立 Rust 参考、Python 语料和打包脚本的替换另行计量。

## 参考实现

- [.NET Native AOT](https://learn.microsoft.com/en-us/dotnet/core/deploying/native-aot/) 和[原生生成与链接任务](https://github.com/dotnet/runtime/blob/main/src/coreclr/nativeaot/BuildIntegration/Microsoft.NETCore.Native.targets)将 IL 编译、运行库选择和链接分开。
- [rustc 后端抽象](https://rustc-dev-guide.rust-lang.org/backend/backend-agnostic.html)、[代码生成](https://rustc-dev-guide.rust-lang.org/backend/codegen.html)及[分阶段自举](https://rustc-dev-guide.rust-lang.org/building/bootstrapping/what-bootstrapping-does.html)提供职责划分的参考。
- [Go 编译器](https://go.dev/src/cmd/compile/README)、[链接器](https://pkg.go.dev/cmd/link)与[从源码重建](https://go.dev/doc/install/source)展示了另一种工具链边界。
- [LLVM 语言参考](https://llvm.org/docs/LangRef.html)、[opt](https://llvm.org/docs/CommandGuide/opt.html)、[llc](https://llvm.org/docs/CommandGuide/llc.html) 与[目标机器 C 接口](https://llvm.org/doxygen/llvm-c_2TargetMachine_8h.html)分别约束 IR、优化和目标文件输出。

[布局与调用](abi.md) · [驱动标准库](driver-library.md) · [前置实验](../../experiments/backend-v0.5.0.md) · [文档索引](../../README.md)
