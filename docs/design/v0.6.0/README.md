# LiteLang v0.6.0 · 让 LiteLang 从源码构建自己的词法器

**已批准并实现，放行结果见[验收记录](../../experiments/v0.6.0-windows-x64.md)。** 工程基线为 [v0.5.0](../v0.5.0/README.md)（`main@2bbf492`）。决策 0041–0050 和[整合范围](integration.md)共同确定第五个目标、命令、放行条件及包内容。下列程序已在两端执行。完整放行边界见[验收清单](acceptance.md)。

## 交付时应当能做什么

**把 Rust 种子和已有产物移走，只给 LiteLang 写成的 `native.exe` 一份原始工程、同版标准库及声明过的原生工具，它就能在 Windows x64 上独立构建新的 `lexer.exe`。** 改一处词法规则再构建，能从新程序的输出中看见那一处变化。恢复源码后旧行为也应恢复。

```text
准备阶段    扩展后的 Rust 种子 → 编译 selfhost 中的 cmd.native → native.exe
隔离阶段    移走种子、Rust、Cargo、Python、参考程序、旧 IR、对象和产物缓存
验收阶段    native.exe 读取 lite.toml、cmd.lexer 及实际依赖
            → LiteLang 前端与类型事实 → MIR → 资源检查、实例、布局和 ABI
            → LLVM 文本 → 固定原生 LLVM 工具 → COFF → 链接 → 新 lexer.exe
独立对照    新 lexer.exe 读入词法语料 → 事件、原始输出、退出码和资源记录
```

[原来的入口](../../../selfhost/src/cmd/lexer/main.lite)和[扫描器](../../../selfhost/src/syntax/scanner/scan.lite)继续使用真实模块、Unicode、递归、短路、可失败 I/O 和构建器。禁止按目标名、文件摘要或已知样例生成特制代码。原生工具只接受通用 IR、对象与链接输入。自举生成器须能处理其他同能力程序及未公开的变体。

| 交付路径 | 本版承诺 | 验收界线 |
| --- | --- | --- |
| 日常 `lite` | Rust 种子继续承担默认检查、查询、修改和完整语言构建。发布包具备固定原生 LLVM 工具与预编译运行库 | 普通用户构建无须安装 Rust、Cargo 或 Python。仍需明确的 Windows 链接环境 |
| 第五个自举目标 `native = "cmd.native"` | 用 LiteLang 实现前端接入、MIR、验证、LLVM 文本生成和单目标驱动。自身用种子构建，要求 `--no-gc` | 直接调用可从源码完成生成、对象、链接和受控发布。外部工具代为保存 IR 仅作开发中间点 |
| 已有四目标与新增目标 | 旧四个工具保持独立。新版 checker 分别和合并检查五目标，种子可构建全部五个 | 新后端必须构建 lexer 及[能力清单](integration.md)中的通用测试。parser、resolver、checker、native 的新后端重建另计 |
| AI 与验证工具 | 解释构建和局部 MIR，重放差异、缩减反例、对照优化、复验无缓存构建 | 独立预期优先。验证工具和参考程序只在对照侧运行，不进入候选编译链 |

**这一步证明独立原生生成。** [完整自举](verification.md)还需编译器连续重建整份自身源码、比较 Stage 2 和 Stage 3、通过完整语料、改变编译器行为并在无 Rust 的环境持续升级。本版保留种子，不切换默认编译器。

## 一次可审查的验收演示

1. 在三个独立空目录里，分别用原始、改动、恢复后的扫描器构建词法器。改动只去掉 `SymbolPair` 合并 `->` 的条件。输入 `->` 时，原程序产生一个 `Symbol [0,2)`，改后产生两个 `Symbol [0,1)`、`Symbol [1,2)`，恢复后应回到一个。三个版本均保留 `Eof [2,2)`。`=>` 的行为始终不变。见[旧种子重建对照](../../experiments/lexer-rebuild-v0.5.0.md)。
2. 在同一程序上查清 [WriteJsonValue](../../../selfhost/src/cmd/lexer/main.lite) 为什么到末尾后跳过 `ByteAt`，以及 `io.Write(string.From(move builder))?` 写失败时由谁清理临时字符串。让 AI 只读一个调用点、相关边和来源就能作答。
3. 在正式输出已存在时，故意让链接后必需的实例清单写入失败。命令要报告失败，消费者仍能得到完整上一代。旧版可能已替换 exe，见[文件与驱动实验](../../experiments/driver-v0.5.0.md)。

## 从源码到原生行为的验收程序

以下 `main.lite` 固定为 UTF-8、无 BOM、LF、含末尾换行，共 591 字节。它能在 v0.5.0 上运行，也必须通过新后端。这让编译器改动有一份不依赖新语法的对照。

```csharp
enum Fault { Bad }

bool Visit(int n) {
    print($"visit {n}");
    return true;
}

int Step(int n) throws Fault {
    if (n == 1) { throw Fault.Bad; }
    return 42;
}

int Compute(int n) throws Fault {
    var b = ListBuilder<int>();
    if (n > 0 && Visit(n)) {
        b.Add(Step(n)?);
    }
    let values = List<int>.From(move b);
    if (values.Count == 0) { return 0; }
    return values[0];
}

int Main(List<string> args) {
    return match (Compute(args.Count)) {
        Ok(value) => { print($"ok {value}"); yield value; },
        Err(_) => { print("bad"); yield 13; }
    };
}
```

| 传给程序的参数 | stdout，每项一行 | 退出码 | 必须能解释的路径 |
| --- | --- | ---: | --- |
| 无 | `ok 0` | 0 | 跳过 `Visit` 和 `Step`，空列表不取下标 |
| `x` | `visit 1`、`bad` | 13 | 先预留 `b`，`Step` 失败后撤销，未调用 `Add`，由本函数清理构建器 |
| `x x` | `visit 2`、`ok 42` | 42 | 成功边激活写入，`From` 接管构建器，读到 42，列表在退出时清理 |

普通版本 stderr 为空。两端都用 `--no-gc`，探针版本另核对清理。`ListBuilder` 和输出允许分配，移交后原绑定失去使用权。不能通过复制、忽略错误或跳过输出满足断言。

- 将 `n > 0` 改成 `n >= 0`。无参数时会多执行两次调用，输出 `visit 0`、`ok 42` 并退出 42。另两个输入不变。任何旧产物复用都要经得住这个对照。
- 只将 `return values[0];` 改为 `return b.Count;`。两端应在生成前报告 `E0205` 并关联移交。主位置与受阻证据按[诊断整合规则](integration.md)复核。
- 向测试副本注入错误边读取成功槽的非法 MIR，验证器应停止生成。把合法 IR 的比较条件改错则要由独立行为测试发现。见[故障对照](../../experiments/verification-v0.5.0.md)。

## 十组方向怎样合在一起

| 决策 | 本版落点 | 深入评审 |
| --- | --- | --- |
| [0041](../../decisions/0041-mir-and-backends.md) | 在 LiteLang 实现内让检查和生成共享有类型控制流。保持两端独立 | [前端接入](implementation.md) |
| [0042](../../decisions/0042-mir-body-and-places.md) | 每个正文一组紧凑表，块内结果、逻辑存储与位置分开 | [MIR](mir.md) |
| [0043](../../decisions/0043-structured-lowering.md) | 按使用位置构图，短路、循环、匹配、可选值、错误与退出统一处理 | [Lowering](lowering.md) |
| [0044](../../decisions/0044-mir-ownership-and-cleanup.md) | 按路径检查权限和责任，具体化后落实引用计数、清理和根 | [资源](resources.md) |
| [0045](../../decisions/0045-layout-abi-and-instances.md) | 统一布局与调用计划，保留 C 边界，按可达实例单态化 | [ABI](abi.md) |
| [0046](../../decisions/0046-native-backend-and-bootstrap.md) | 每目标一份 LLVM 模块和程序对象，链接按需提取运行库 | [后端](backend.md) |
| [0047](../../decisions/0047-driver-standard-library.md) | 用标准库编写单目标驱动，受控写入、子进程和发布 | [标准库](driver-library.md) |
| [0048](../../decisions/0048-build-graph-and-reproducibility.md) | 项目配置、锁文件、内容缓存、阶段级增量、有界并行和复现 | [构建](build.md) |
| [0049](../../decisions/0049-optimization-and-debugging.md) | dev、release、体积选择、PDB 行号、保留安全检查与性能证据 | [优化](optimization.md) |
| [0050](../../decisions/0050-native-verification-and-bootstrap.md) | 独立验证器、行为差分、有限随机生成、失败重放和自举隔离 | [验证](verification.md) |

## 实施与复核顺序

1. [整合范围与迁移](integration.md)列出本次新增取舍、命令、兼容性和四项旧诊断分歧。专题页中的其他候选接口不自动成为本版承诺。
2. [实施与并行分工](implementation.md)从最小返回 42 的程序起步，逐步跑通上面的程序和真实 lexer，再做隔离复建。
3. [逐项验收](acceptance.md)定义 M0–M7 的放行依据、AI 任务、发布包、可重放证据及不通过时的处理办法。

**本版暂缓**　新后端接管所有用户程序、完整编译器自举、第二套机器码后端、跨版本稳定 ABI、用户析构与 `defer`、语言级线程、远程缓存、跨会话函数级增量、完整调试器、默认 LTO 或 PGO、完整 MIR 解释器和全面形式化证明。先用真实工作负载量出迁移和优化的成本，再安排这些工作。

[文档索引](../../README.md) · [自举路线](../self-hosting.md) · [上一版实测](../../experiments/v0.5.0-windows-x64.md)
