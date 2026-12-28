# LiteLang v0.3.0 · 让解析器读懂自己的源码

**整体批准，M0–M6 已实施。** 上一版为 [v0.2.0](../v0.2.0/README.md)，基线 `main@df1bae6`。[本机验收](../../experiments/v0.3.0-windows-x64.md)区分测试结果、实现取舍与未测范围。本文配套的[前置实验](../../experiments/parser-v0.2.0-baseline.md)只描述旧版实测。

## 这一版交付什么

**用扩展后的 Rust 种子，把 LiteLang 编写的解析器编译成无追踪式 GC 的 Windows x64 原生程序。** 将解析器自己的每个模块原样送入程序，能得到完整的抽象语法树（AST）。同一份输入分别交给 Rust 与 LiteLang，比较节点、源码区间和独立诊断。错误输入也要能留下可用的语法结构。

同时交付 `lite fix`。在[双文件验收样例](diagnostics.md)中，入口缺两个分号，导入模块缺一个。一次 `check` 应列全三处，`fix` 给出三个精确的插入位置。用户执行 `fix --apply` 后，复查通过，样例程序返回 3。若缺失的是除数，工具必须保留空缺并解释原因。

| 路径 | 责任与完成条件 |
| --- | --- |
| `lite check / api / build / fix` | Rust 种子支持本版语言、恢复、检查、原生生成与源码修复。前三个命令保持源码只读。接口查询和修复无需 LLVM |
| `parser.exe` | 直接导入 `scanner`，用 LiteLang 建树、恢复并输出事件。可独立运行，逐文件处理，无需安装 Rust、Python 或 LLVM |
| `parser-reference.exe` | 测试专用的 Rust 解析对照程序，两端各读原始字节。人工期望和保留语料独立维护 |
| `lexer.exe` | 保留 v0.2.0 事件协议，迁移公开成员和词法规则，继续独立验收 |

Rust 仍负责项目加载、语义检查和代码生成。迁移期先扩展种子，再用新能力编写自举组件。完整编译器的 Stage 1–3 重建另见[自举路线](../self-hosting.md)。

## 阅读导航

| 从实际任务出发 | 已讨论的方向 | 详细方案 |
| --- | --- | --- |
| 同一套匹配分支容纳表达式或块，区分缺失和失败 | 值泛型、按需单态化、`T?`、`Some/None`、`?.` 和 `??` | [语言与语法](language.md) |
| 让解析器同时持有游标和节点表，避免伪造 ID | `unique`、整体移交、穷尽解构、显式构造权限、静态字段借用 | [所有权与模块](ownership.md) |
| 一边追加节点一边读取，完成后共享语法树 | `ListBuilder<T>`、`List<T>`、`ListView<T>`、区间借用、只读遍历 | [集合、切片与循环](collections.md) |
| 解析嵌套调用、插值、泛型和不完整程序 | 复用词法器、手写递归下降与 Pratt、按类别存储、强类型 ID | [解析器与 AST](parser.md) · [对照协议](protocol.md) |
| 一次定位多个独立错误，给 AI 可验证的改法 | 保留局部树、抑制衍生错误、分级补丁、预览和显式应用 | [错误恢复](diagnostics.md) · [lite fix](fix.md) |
| 迁移既有项目和测试 | 允许语法调整，拒绝静默改变控制流、权限、所有权与数据 | [兼容与迁移](migration.md) |
| 拆分开发、验证与交付 | M0–M6 分阶段集成，正例、反例、AI 盲测、干净构建 | [实现与分工](implementation.md) · [验收清单](acceptance.md) |

## 采纳的取舍

方向见[决策索引](../../README.md)。以下细节随整体方案获批。集成时的调整见[决策 0021](../../decisions/0021-parser-integration.md)。

1. **种子与对照边界。** 两端覆盖同一套 v0.3.0 源语法。独立解析器只解析当前文件，输出导入声明。跨文件加载、语义诊断与编辑计划由 Rust CLI 执行。对照按树结构和原始位置进行，允许内部节点编号不同。
2. **拼写与实现。** `pub constructor;` 只公开全公开字段的顺序构造。方法可用所属类型参数。内置列表提供存储原语，普通泛型枚举承载 `Option`。索引、范围、解构、泛型歧义与新名字按各专题规则验收。
3. **可选链与旧程序。** 可选访问先覆盖符合值规则的字段和只读、不会抛错的取值方法。旧版传播后读取成员迁移为 `(Read()?).Size`。保留 `Shared<T>?` 独立的权限与 GC 规则。
4. **树与资源。** 一个输入生成一个快照，内部节点表只追加。调用的直接实参各自成表。显式跨树引用携带快照身份。性能先建立本机数据，按探针验证零复制的具体路径。
5. **自动修复边界。** 首版仅自动处理能证明的分隔符缺失和旧传播语法迁移。恢复时插入的符号不自动取得写盘资格。文件已过期、编辑冲突或验证引入新问题时拒绝应用。

## 一个可以逐行审查的目标程序

下面是 M3 的独立双文件样例。它只演示同一棵树内的 ID，正式的跨树检查见[节点身份](parser.md)。实测源码在 `tests/v03/ast.lite` 与 `tests/v03/main.lite`。

```csharp
// ast.lite
pub type ExprId {
    int Index;
}

pub unique mutable type Builder {
    mut ListBuilder<int> Values;

    pub mut ExprId Add(int value) {
        let id = ExprId(this.Values.Count);
        this.Values.Add(value);
        return id;
    }
}

pub type Tree {
    List<int> Values;

    pub int Get(ExprId id) {
        return this.Values[id.Index];
    }
}

pub Builder Start() {
    return Builder(ListBuilder<int>());
}

pub Tree Finish(move Builder builder) {
    let Builder { Values: data } = move builder;
    return Tree(List<int>.From(move data));
}
```

```csharp
// main.lite
import ast;

T? First<T>(ListView<T> values) {
    return values.TryGet(0);
}

int Main() {
    var builder = ast.Start();
    let left = builder.Add(20);
    let right = builder.Add(22);
    let ids = [left, right];
    let chosen = First(ids[1..]) ?? left;
    let tree = ast.Finish(move builder);
    let sum = tree.Get(left) + tree.Get(chosen);
    print($"{sum}");
    return 0;
}
```

用 `--no-gc` 构建，标准输出为 `42` 加 LF，退出 0。把 `ids[1..]` 改成 `ids[2..]`，空视图使 `First` 返回 `None`，回退到第一个节点，输出 40。把 `chosen` 改为外部构造的 `ast.ExprId(1)`、用 `with` 改索引或在 `Finish` 后再次追加，均应在编译期拒绝。视图只借用，移交缓冲区不复制元素，构建器扩容与字符串插值仍可能分配。

## 交付顺序

| 里程碑 | 验收条件 |
| --- | --- |
| M0 基线与契约 | 固定历史包、用例、语法分歧样本、事件协议和编辑坐标 |
| M1 Rust 前端 | 能解析新语法和部分损坏的文件，保留导入、诊断与准确来源 |
| M2 类型与权限 | 泛型、可选值、可见性、独占清理义务、字段借用和集合规则均可独立检查 |
| M3 原生种子 | 上述双文件程序、旧例、迁移后词法器和资源探针通过 |
| M4 自举解析 | `parser.exe` 能解析自身、标准库与样例。独立对照覆盖合法和错误输入 |
| M5 修复与 AI | `lite fix` 批量验证与故障演练通过，受限上下文实验留有可重放记录 |
| M6 发布 | Windows x64 干净构建、两份 ZIP 解压重测、基线和逐项验收报告 |

**暂缓**　完整语义分析器自举、默认替换 Rust 前端、通用接口或 Trait、常量泛型和固定数组、可写切片、通用可返回借用、字典与集合族、自定义构造和析构、增量语法树、LSP、跨项目自动重构。细节与复审条件见[工程实施](implementation.md)。

[文档索引](../../README.md) · [上一版实测](../../experiments/v0.2.0-windows-x64.md) · [本版验收](acceptance.md)
