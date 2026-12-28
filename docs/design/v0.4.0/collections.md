# v0.4.0 集合初始化与写入

**已批准并实现。** 已选方向见[决策 0022](../../decisions/0022-ordered-collections.md)。验证范围见[验收清单](acceptance.md)。旧语法见[集合与切片](../v0.3.0/collections.md)。

## 从调用点看初始化

```csharp
let baseOps = Dictionary {
    "+": 10,
    "*": 20,
};
let ops = Dictionary {
    ..baseOps,
    "%": 20,
};

let common = Set { "let", "var" };
let words = Set { ..common, "return", "let" };

let ids = [10, 20, 30];
let part = ids[1..];
let copy = [0, ..part, 40];
```

期望按顺序看到 `+`、`*`、`%`，集合中依次为 `let`、`var`、`return`，列表为 `[0, 20, 30, 40]`。原列表和借用关系保持有效。展开视图只取视图覆盖的元素，结果可在来源结束后独立保存。

```csharp
var edits = DictionaryBuilder {
    ..baseOps,
    "%": 20,
};
edits["+"] = 11;
let result = Dictionary<string, int>.From(move edits);
```

更新不改变 `+` 的位置。若改成 `edits["-"] = 11;`，缺失键触发契约错误，不能自动插入。需要覆盖或新增时明确调用 `Upsert`。原来的 `baseOps` 仍然记录 `+` 对应 10。

## 集合与构建器

`Dictionary<K,V>` 与 `Set<T>` 是可独立保存的不可变值。`K` 与 `T` 满足 [`Key`](language.md)，`V` 满足普通值约束。`var` 允许换绑，不改变集合本身。构建器是独占可变类型，写入须有可写接收者。四种类型均支持显式类型参数的空构造和初始化块。

| 对象 | 最小接口 |
| --- | --- |
| 字典及构建器 | `Count`、`ContainsKey(k)`、`Get(k)`、`[k]`、`TryGet(k)`。字符串键另有 `ContainsView(text)`、`TryGetView(text)` |
| `DictionaryBuilder<K,V>` | `Add`、`TryAdd`、`Insert`、字符串键的 `InsertView`、`Upsert`、已有键赋值、`Remove(k) → V?`、`ToDictionary()` |
| 集合及构建器 | `Count`、`Contains(value)`，字符串元素另有 `ContainsView(text)` |
| `SetBuilder<T>` | `Add(value) → bool` 表示是否新插入，`Remove(value) → bool` 表示是否删除，`ToSet()` |
| 两类构建器 | `Capacity`、`Reserve(n)`、`Clear()`。预留总容量不改变元素数，清空释放所有有效元素，保留可复用容量 |

`Get(k)` 与读取 `[k]` 在缺失时触发契约错误。`TryGet(k)` 和 `Remove(k)` 以 `V?` 表示查得或移出的值。`Dictionary<string,int?>` 要区分无此键的 `None`、存在但为空的 `Some(None)` 和 `Some(Some(0))`。`Add` 遇重复键触发契约错误，`TryAdd` 保持原值并返回 `false`。可预期的用户输入冲突应用 `Insert` 等可检查操作。

`foreach (let entry in table)` 借用当前 `KeyValuePair<K,V>`，只读访问 `entry.Key` 和 `entry.Value`。集合遍历借用元素。迭代中禁止通过任何别名更新、扩容、清空或移交同一构建器。更新不改变顺序，删除后重插排在末尾。扩容和整理空槽保持有效项相对次序。

不可变集合复制可共享引用计数存储。`ToDictionary()` 和 `ToSet()` 产生独立快照，允许逐项复制。`Dictionary<K,V>.From(move b)` 和 `Set<T>.From(move b)` 使原构建器失效，以复用已有存储、无逐项复制为验收目标，另测含删除空槽的表。普通读操作按值交付结果，可能保留结果内部的不可变存储。查询视图本身不复制文本，不给来源增加引用计数。

## 初始化和展开

| 问题 | 规则 |
| --- | --- |
| 推导 | 键与值分别推导，展开项贡献来源的元素或键值类型。沿用 `byte` 到 `int` 的无损提升。允许尾随逗号。无上下文、无元素时使用 `Set<int>()` 或 `Dictionary<string, int>()` |
| 展开来源 | 列表接收同元素类型的不可变列表和只读列表视图，集合接收同元素类型的集合，字典接收同键值类型的字典。字典与集合的构建器也可以作目标。首版暂缓直接展开可变构建器和任意自定义迭代器 |
| 求值 | 按源码顺序处理，每项只求值一次。显式键值项先键后值。展开源求值一次，在下一个元素之前按来源顺序完成插入。传播失败时停止后续求值并清理已构造部分 |
| 重复键 | 对推导和提升后可以静态证明的重复键，关联首次和重复位置。运行时才发现的冲突按 `Add` 的契约报错。显式项与展开项规则一致，不能自动改成覆盖 |
| 重复元素 | Set 保留第一次出现的位置。后续重复元素的表达式仍求值一次 |
| 成本 | 可按已知数量预留容量并直接填充目标。展开可能分配并按值复制元素，内部不可变存储可共享。移交构建器时以复用缓冲区、不逐项复制为目标 |

## 字典写入与名称驻留

| 调用 | 缺失时 | 命中时 |
| --- | --- | --- |
| `Insert(k, v)` | 插入，返回 `Inserted` | 保留原值，返回 `Existing(old)` |
| `InsertView(text, v)` | 为字符串键取得独立存储，再插入 | 用视图查找，保留原值，无需为键创建临时字符串 |
| `Upsert(k, v)` | 插入，返回 `None` | 替换，返回 `Some(old)` |
| `b[k] = v` | 契约错误 | 更新原位置 |

`Insert` 和 `InsertView` 返回预定义枚举 `InsertResult<V>`，分支为 `Inserted` 和 `Existing(V)`。`InsertView` 只借用查询文本，不能保存视图。普通实参仍提前求值，`InsertView(text, CreateSymbol())` 命中时也会调用 `CreateSymbol`。若创建有副作用，先查询，或先用无副作用的候选编号登记，仅在 `Inserted` 分支提交新记录。

首版存储共用有序条目和哈希索引。比较与哈希由种子按具体类型生成，平台层只处理通用存储。碰撞、扩容、删除和失败中的资源清理要单独测量。暂缓返回可写槽位的 Entry、自定义迭代器、排序集合与集合代数。模块遍历可用 `ListBuilder<ModuleId>` 加读游标和已见集合，先测队列保留量再决定是否新增通用队列。

## 回归反例

1. 同一作用域依次声明三次 `Score`。第二、三处均应关联第一处。不同作用域的同名符号应能共存。
2. 展开 `baseOps` 后再声明 `"+": 99`。不得静默覆盖，修复工具不能自行挑选一个值。两个不同键即便落到同一哈希桶也应共存。
3. 对构建器执行更新、删除、重插和扩容，检查快照与移交后的顺序。重复运行时不依赖哈希桶排列。
4. 对带计数的展开源和重复元素记录求值顺序，在中间插入失败路径，验证后续项没有执行，已持有的资源只释放一次。
5. 对同一名称先插入再用不同来源的等内容视图查询。区分键与候选值的成本，核对命中时没有为键分配或复制文本。

[文档索引](../../README.md)
