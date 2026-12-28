# v0.3.0 集合、切片与循环

**状态**　已采纳并在 v0.3.0 实现。 以[决策 0016](../../decisions/0016-list-views.md)为方向，具体接口和失败行为随本版采纳。`T` 始终满足[普通泛型参数限制](language.md)。

## 从调用者看成本

```csharp
int Sum(ListView<int> values) {
    var result = 0;
    foreach (let value in values) {
        if (value < 0) { continue; }
        if (value == 0) { break; }
        result += value;
    }
    return result;
}

int Main() {
    var b = ListBuilder<int>();
    b.Reserve(6);
    b.Add(9);
    b.Add(12);
    b.Add(-1);
    b.Add(30);
    b.Add(0);
    b.Add(7);
    let list = List<int>.From(move b);
    let part = list[1..^1];
    let saved = part.ToOwned();
    print($"{Sum(part)} {saved.Count}");
    return 0;
}
```

目标输出 `42 4` 加 LF。切片相对于原列表取 `[1,5)`。`-1` 被跳过，`0` 结束遍历。把 `b.Add(8);` 放在移交之后应报所有权错误。目标程序可以 `--no-gc` 构建，扩容和保存独立副本仍可使用堆内存。

| 操作 | 返回与保证 | 代价 |
| --- | --- | --- |
| `let other = list;` | 同一份不可变内容，任一绑定结束不影响另一方 | O(1)，动态存储通常增加一次引用计数 |
| `list[i]` 或 `Get(i)` | 取得一个 `T` 值，允许脱离列表存活 | 常数次寻址，加单个值的复制成本。含字符串或子列表时可增加计数 |
| `list[a..b]` 或 `View(a,b)` | 只读 `ListView<T>`，左闭右开 | O(1)，无额外分配、元素复制或引用计数 |
| `list.Slice(a,b)` 或 `view.ToOwned()` | 独立的 `List<T>`，可存入字段或返回 | 按值复制所选 k 个元素，O(k)。不深拷贝元素内部的不可变共享存储 |
| `b.ToList()` | 独立快照，构建器仍可用 | O(n)，后续 `Set`、`Clear` 和容量变化不得影响快照 |
| `List<T>.From(move b)` | 构建器失效，列表接管原缓冲区 | 目标 O(1)，不逐元素复制或增减引用，允许保留多余容量。空列表可复用静态空存储 |

## 本版接口

三种类型均可按元素计数、索引和遍历。`Count`、`Capacity` 和一般下标使用 `int`。普通参数沿用无损提升规则。仅有 `Count` 范围内的槽已初始化。

| 所属类型 | 成员 |
| --- | --- |
| 三者 | `int Count`、`T Get(int index)`、`T? TryGet(int index)`、`bool IsValidIndex(int index)`、`bool IsValidRange(int start, int end)` |
| `List<T>` | `List<T>()` 空列表、`List<T>.From(move builder)`、`ListView<T> View(int start, int end)`、`List<T> Slice(int start, int end)` |
| `ListView<T>` | `ListView<T> View(int start, int end)`、`List<T> ToOwned()`。子区间以当前视图为原点 |
| `ListBuilder<T>` | 空构造、`int Capacity`、只读 `List<T> ToList()`，以及下列可写方法 |
| 构建器的可写方法 | `void Add(T value)`、`void Set(int index, T value)`、`T RemoveLast()`、`void Clear()`、`void Reserve(int capacity)`，均要求可写接收者 |

- `Reserve(n)` 保证总容量至少为 n，不收缩、不增加 `Count`。`Add` 按需几何扩容，检查大小乘法和计数溢出。`Set` 只覆盖已有槽，先保存新值再释放旧值。`RemoveLast` 把最后一个值交给调用方，缩短已初始化前缀。`Clear` 释放已初始化的值，保留容量供复用。
- `builder[i] = x;` 等价于一次 `Set`，接收者、索引和值依次各求值一次。普通列表与视图不允许写下标。首版暂缓下标复合赋值和把元素作为 `mut` 实参。`var list` 也只能换绑列表。
- `[1, 2, 3]` 推导为 `List<int>`。非空字面量按元素同型合并，唯一例外为 `byte` 与 `int` 合并到 `int`。明确元素目标时逐个按赋值规则检查。`[]` 必须有已知的列表目标类型，否则建议 `List<T>()`。允许嵌套 `List<List<int>>`。元素从左到右求值，途中传播错误只清理已构造部分。
- 先以编译器识别的三类标准类型实现受限存储操作，避免给用户暴露原始指针或未初始化内存。通用的 `First<T>` 等函数仍用普通 LiteLang 表达。

## 下标和区间

设 `let a = [10, 20, 30];`。`^n` 只在下标或区间端点处表示 `Count - n`，要求 n 非负。省略的首尾分别为 0 和 `Count`。

| 表达式 | 结果 |
| --- | --- |
| `a[0]`、`a[^1]` | 10、30 |
| `a[1..^1]`、`a[..2]`、`a[2..]` | 分别借用 `[20]`、`[10,20]`、`[30]` |
| `a[..]`、`a[3..3]`、`a[^0..]` | 完整视图、两个合法空视图 |
| `a[3]`、`a[^0]`、`a[-1]`、`a[2..1]`、`a[..4]` | 越界或逆序，拒绝 |
| `a.TryGet(3)`、`a.IsValidRange(3,3)` | `None`、`true` |

单元素要求 `0 ≤ i < Count`，区间要求 `0 ≤ start ≤ end ≤ Count`。接收者只求值一次。越界、负容量、对空构建器执行 `RemoveLast` 属于契约错误。静态可判定的非法直接操作编译报错，否则在运行时定位文件行列、实际索引或范围及长度，非零终止。Debug 与 Release 均保证检查，允许消除已证明多余的检查。`TryGet` 越界返回 `None`，合法性查询返回布尔值。

字符串继续用明确的字节与标量接口。`s[i]`、`s[a..b]` 在接收者为文本时保留针对 UTF-8 的 `E0008` 提示。新增集合下标后，应在获知类型后作此判断。

## 视图与遍历的生命周期

- 视图只从稳定 `let` 列表、只读列表参数或合法视图产生。允许立即传参、局部只读别名与只读转借。子视图和分支合流都要保留来源约束。`var` 列表、临时列表和构建器不能借出区间。字段值可先保存为拥有存储的 `let` 局部，这可能增加引用计数。
- 用户函数不能返回视图。视图不能存入字段、枚举、共享对象或普通泛型容器。需要独立持有时调用 `ListView<T>.ToOwned()` 显式复制。检查失败时不得静默保活或改成快照。多个分支可能来自不同作用域时，每个来源都必须覆盖使用点。
- `foreach (let x in xs)` 对三种内置集合生效。集合表达式一次求值，需要时临时拥有整个遍历对象直到退出。遍历期间只读借用该对象，循环变量借用当前元素。只读访问和传参不得产生逐项保留或复制。保存到独立值、`Some(x)`、返回或 `other.Add(x)` 按值规则复制。循环绑定不可改写、移交或取得可写借用。
- 禁止对遍历中的构建器执行 `Set/Add/Clear/Reserve`、换绑、移交或通过别名间接修改。允许修改独立集合。若确需遍历副本，先显式 `ToList()`。动态工作队列可用 `while (i < tasks.Count)`，按值取出一项再追加。
- `break` 和 `continue` 只针对最近的 `while` 或 `foreach`。`match` 与普通块不截获它们。清理本轮局部值与元素借用，`continue` 进入下一轮，`break` 离开循环并结束集合借用。无目标时报错。与 `yield` 交叉时按实际出口计算清理深度。暂缓可写切片、带标签跳转、用户迭代器与生成器。

[回到版本首页](README.md) · [借用与移交](ownership.md) · [验证成本](acceptance.md)
