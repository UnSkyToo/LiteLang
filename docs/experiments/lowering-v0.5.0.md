# Lowering 前置实验 · 同一个答案，执行了哪些操作

**已复测，Windows x64，v0.5.0@2bbf492。** 以下用现有工具链建立[转换规则](../design/v0.6.0/lowering.md)的对照。尚未实现新 MIR。输入为 UTF-8 无 BOM、LF，包含末尾换行。每个样例单独保存为临时目录内的 `main.lite`。

在各自目录使用仓库中的 `selfhost/.lite/checker/checker.exe` 和 `target/release/checker-reference.exe` 分别执行 `main.lite --no-gc`。另以 `target/release/lite.exe` 执行 `build main.lite --no-gc --test-runtime --json`，只运行本次成功构建的 `main.exe`。比较两端退出码和除 Summary 外的事件全部字段及重复次数。比较时忽略行序，保留事件里的序号。静态事件不能替代运行时次序验证。

## 一次读取，四条路径

```csharp
enum Fault { Bad }

type Item {
    int? Value;
    int? Get(int n) { print("get"); return this.Value; }
}

int Arg() { print("arg"); return 1; }
int Default() { print("default"); return 9; }

Item? Load(int mode) throws Fault {
    print("load");
    if (mode == 0) { throw Fault.Bad; }
    if (mode == 1) { return None; }
    if (mode == 2) { return Some(Item(None)); }
    return Some(Item(Some(42)));
}

int Read(int mode) throws Fault {
    return (Load(mode)?)?.Get(Arg()) ?? Default();
}

int Main() {
    foreach (let mode in [0, 1, 2, 3]) {
        match (Read(mode)) {
            Ok(v) => { print($"{v}"); }
            Err(_) => { print("error"); }
        }
    }
    return 0;
}
```

文件 693 字节。返回表达式位于 [453,491)。下表每项为一行标准输出。`Get` 已返回 `int?`，可选访问在此不再包装。

| mode | 按顺序观察到的输出 | 必须跳过的调用 |
| --- | --- | --- |
| 0 | `load → error` | `Arg`、`Get`、`Default` |
| 1 | `load → default → 9` | `Arg`、`Get` |
| 2 | `load → arg → get → default → 9` | 无 |
| 3 | `load → arg → get → 42` | `Default` |

把 `Read` 的返回语句换成以下两行。

```csharp
    let fallback = Default();
    return (Load(mode)?)?.Get(Arg()) ?? fallback;
```

两版均返回 0，打印的错误和数值相同，均为 `calls=11 live=0`。但改写后每轮都先打印 `default`，共四次。原版只在两条缺失路径打印它，且都在 `load` 之后。两端分别对原版 121 条、改写版 124 条明细给出一致结果。`calls` 是运行库分配探针，不能用它统计函数调用次数。

## 将结果交给外层块

```csharp
List<int> Data() { print("data"); return [0, 1, 4, -1, 7]; }
bool Accept(int x) { print($"test {x}"); return true; }

int Find(int limit) {
    let selected = {
        foreach (let x in Data()) {
            if (x == 0) { continue; }
            if (x < 0) { break; }
            if (x >= limit && Accept(x)) { yield x; }
        }
        yield 9;
    };
    return selected;
}

int Main() { return Find(3) * 10 + Find(5); }
```

文件 427 字节，`yield x;` 位于 [312,320)。第一次找到 4，退出块时也结束遍历。第二次遇到负数，`break` 跳到循环之后，执行 `yield 9;`。两次都会跳过 0，也都不会访问 7。

| 条件 | 退出码 | 标准输出，按行 | 分配探针 |
| --- | ---: | --- | --- |
| `x >= limit && Accept(x)` | 49 | `data → test 4 → data` | `calls=7 live=0` |
| `Accept(x) && x >= limit` | 49 | `data → test 1 → test 4 → data → test 1 → test 4` | `calls=16 live=0` |

两套检查器对每个版本分别给出一致的 86 条明细。交换左右两项保持本例的真假结果，但多执行了三次带输出的谓词。两个版本之间不能只对比记录数、最终数值或退出时存活块。

## 未解决的 v0.5.0 诊断差异

从上例中删掉包含 `yield 9;` 的整行。两端都拒绝，并报告 E0704。独立检查器的主区间是 [159,338)，Rust 参考和默认 CLI 是 [337,338)。可缩小到以下 126 字节输入。

```csharp
int Pick(bool flag) {
    let x = {
        if (flag) { yield 42; }
    };
    return x;
}

int Main() { return Pick(true); }
```

| 工具 | 主区间 | 关联区间 | 初始化表达式的状态 |
| --- | --- | --- | --- |
| `checker.exe` | [34,73)，整个块 | 无 | `error` |
| `checker-reference.exe` | [72,73)，右花括号 | [34,73) | `blocked` |

`lite check main.lite --no-gc --json` 与 Rust 参考的主区间和关联区间相同。`Pick(true)` 的一次调用不能代替对 `Pick` 所有正常出口的检查。该差异来自新增输入，未修改 v0.5.0 的实现、历史报告或发布包。

建议另立手写期望。主位置选正常离开块的右花括号，关联整个块和缺值路径。直接违反块结果规则的表达式标记 `error`，依赖它且无法独立证明的后续事实标记 `blocked`。诊断可报告已知的候选结果类型，不生成可执行值。此项待评审。

[MIR 数据模型](../design/v0.6.0/mir.md) · [文档索引](../README.md)
