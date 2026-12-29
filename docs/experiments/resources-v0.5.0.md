# 资源管理前置实验 · 复制、接管和根的区别

**Windows x64，v0.5.0@2bbf492，已复测。** [MIR 资源设计](../design/v0.6.0/resources.md)尚未实现。这里复核现有种子、运行库和独立检查器，为下一步手写期望提供样例。

## 如何复现

每例单独写到临时目录的 `main.lite`，UTF-8 无 BOM、LF、保留末尾换行。用仓库的 `target/release/lite.exe`，以及 `selfhost/.lite/checker/checker.exe`、`target/release/checker-reference.exe` 分别执行以下操作。测试探针只在生成程序的子进程中启用。

- 两个检查器各执行 `main.lite --no-gc`。需要 GC 的正例去掉 `--no-gc`。逐行读取 JSON，比较退出状态以及除 Summary 外的全部字段和重复次数。忽略行排列，保留记录中的序号。不把检查事件当作运行轨迹。
- 用 `lite build main.lite --test-runtime --no-gc --json` 构建，GC 正例同样去掉 `--no-gc`。只运行本次成功生成的 `main.exe`，给该进程设置 `LITE_TEST_LIST=1` 和 `LITE_TEST_COPIES=1`。读取标准流、退出码及 `.lite/main/program.ll`。
- `calls` 是运行库记录的分配调用，`live` 是退出时存活的分配块。`copies` 是列表元素复制探针，`retains`、`releases` 是列表句柄的有效操作计数。它们不统计所有类型的复制和引用计数。LLVM 文本中的调用点是静态观察值。

## 同一份列表的四种用法

```csharp
int Sum(List<int> items) { return items[0] + items[1]; }

int Main() {
    var b = ListBuilder<int>();
    b.Add(20);
    b.Add(22);
    let xs = List<int>.From(move b);
    return Sum(xs);
}
```

基准源码 192 字节。下表各变体独立从原例修改，均返回 42，`live=0`。两端分别对每版明细一致。

| 变体 | copies | retains | releases | calls |
| --- | ---: | ---: | ---: | ---: |
| 原例，移交后只读传参 | 0 | 0 | 1 | 2 |
| 新增 `let ys = xs;` 并改为 `return Sum(ys);` | 0 | 1 | 2 | 2 |
| 改为 `var xs` 并在返回前加入 `xs = xs;` | 0 | 1 | 2 | 2 |
| 改为 `let xs = b.ToList();` 并在返回前加入 `b.Clear();` | 2 | 0 | 2 | 4 |

原例 LLVM 文本中有两处 `lite_list_release` 调用，探针只记到一次有效释放。移交已经清空原槽，空指针清理直接返回。最后一行保留独立快照，额外成本换得构建器可复用的能力。在原例移交后也插入 `b.Clear();`，两端在 [174,175) 报 E0205。不能用自动复制来掩盖这个错误。

## 字符串复制与文本复制

```csharp
int Length(string s) { return s.ByteLength; }

int Main() {
    let s = "Li" + "te";
    return 38 + Length(s);
}
```

把末行返回替换为先 `let t = s;`，再 `return 38 + Length(t);`。两版均返回 42，显式文本复制 4 字节，`calls=1 live=0`。生成的 LLVM 文本中 `lite_retain` 和 `lite_release` 的直接调用点分别从 0 和 1 变为 1 和 2。额外的绑定没有造成第二份拼接文本。这里没有测量动态字符串引用计数调用次数。

## 两条路径，两个潜在清理者

```csharp
int Take(move ListBuilder<int> b) { return b[0]; }

int Run(bool give) {
    var b = ListBuilder<int>();
    b.Add(20);
    if (give) { let n = Take(move b); }
    return 21;
}

int Main() { return Run(true) + Run(false); }
```

实际返回 42，列表探针 `copies=0 retains=0 releases=2`，分配探针 `calls=4 live=0`。`Run(true)` 的资源交给 `Take`，`Run(false)` 的资源留在 `Run`。静态事件既记录移交，也记录调用者可能清理的位置。两次执行的总计数不能独立证明每条边的责任。

另用 `tests/checker/hand` 下的原始文件分别作为 `main.lite` 复测。斜线分隔标准输出中的各行。

| 既有语料 | 标准输出 | 退出码 | 关键行为 |
| --- | --- | ---: | --- |
| `cleanup_0` | `step / take / 42` | 0 | 被调方接管后成功返回 |
| `cleanup_1` | `step / argument` | 0 | 后续实参求值失败，没有进入被调方 |
| `cleanup_2` | `step / take / callee` | 0 | 已进入被调方后失败 |
| `cleanup_partial` | `1 / 2 / caught` | 42 | 列表只完成首个元素，第二个失败，不求第三个 |

四个程序均为 `live=0`。`cleanup_moved` 在被调方失败后再次访问原构建器，构建失败并在 [214,215) 报 E0205。

## 追踪对象持有引用计数资源

```csharp
mutable type Node {
    string Label;
    List<int> Values;
    mut Shared<Node>? Next;
}

int Work() {
    var a = shared Node("A" + "!", [20], null);
    var b = shared Node("B" + "!", [22], a);
    a.Next = b;
    return a.Values[0] + b.Values[0];
}

int Main() { return Work(); }
```

284 字节。测试运行库在每次共享分配前收集。原生程序返回 42，报告 `lite:gc live=2`，随后 `lite:gc live=0`，列表的 `releases=2`，总计 `calls=8 live=0`。两端在 `--no-gc` 下均拒绝该程序，E0501 从偏移 116 开始。

生成的 `@layout.Node` 用一项引用偏移描述 `Next`，固定字符串偏移数为零，另有 `@release.Node` 统一处理 `Label` 和 `Values`。这验证了“追踪一类边，清理另一类资源”可在同一对象内共存。没有测量任意堆图或并发收集。

## 共享构造期间的临时根

```csharp
mutable type Leaf { int Value; }
mutable type Pair { Shared<Leaf> Left; Shared<Leaf> Right; }

int Main() {
    let pair = shared Pair(shared Leaf(20), shared Leaf(22));
    return pair.Left.Value + pair.Right.Value;
}
```

219 字节。第一个 `Leaf` 在第二个 `Leaf` 和外层 `Pair` 分配期间都要可达。程序返回 42，依次报告 3 和 0 个存活共享对象，`calls=3 live=0`。原始 LLVM 文本中 `lite_gc_push` 和 `lite_gc_pop` 各有 7 处直接调用点。数目相同不能证明每条执行路径都严格配对。

```csharp
mutable type Node { int Value; }
int Main() {
    let handle: Shared<Node>? = null;
    if (let node = handle) { return node.Value; }
    return 42;
}
```

上述 151 字节反例只有空的可空句柄，`--no-gc` 构建成功，返回 42，无根压入或弹出调用，`calls=0 live=0`。类型事件中仍然能看到逻辑作用域结束的记录。资源分析和运行库链接应分别检查。

## 新输入暴露的对照差异

以下三组的通过或拒绝结论一致，证据明细有差异。源码位置按原始 UTF-8 字节左闭右开表示。未修改 v0.5.0 代码或历史验收结果。

| 输入 | LiteLang 检查器 | Rust 参考程序 |
| --- | --- | --- |
| 将列表例的最后两行语句改为 `let xs = b;`、`return 42;` | E0203 位于 [146,147)，关联声明 [79,80) | 主位置相同，无该关联 |
| 将 `Run` 的 `return 21;` 改为 `return b.Count + 20;` | E0205 指向 `b.Count` [171,178)，接收者为 known，成员表达式为 error | 指向 `b` [171,172)，接收者为 error，成员表达式为 blocked。两端均关联 [154,155) 的移交 |
| 上面的嵌套 `Pair` | GC 依赖证据选首个实际求值的 `shared Leaf(20)` [135,150) | 选源码更靠前的整个 `shared Pair(…)` [123,168)。两端在 `--no-gc` 下均报 E0501，主区间也有此差异 |

建议将三者加入新版本的独立期望，分开比较声明、非法访问、后续受阻结果、可能的 GC 依赖与实际求值次序。尚未统一这些诊断。

[清理设计](../design/v0.6.0/resources.md) · [Lowering 实验](lowering-v0.5.0.md) · [文档索引](../README.md)
