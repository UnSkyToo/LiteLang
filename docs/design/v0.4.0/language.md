# v0.4.0 · 相等性、静态接口和借用泛型

**已批准并实现。** 已选方向见[结构相等与键](../../decisions/0029-equality-and-keys.md)、[显式接口](../../decisions/0030-static-interfaces.md)和[借用泛型](../../decisions/0031-borrow-generics.md)。未改动部分沿用[值泛型和可选值](../v0.3.0/language.md)、[借用和移交](../v0.3.0/ownership.md)。

## 三个互相独立的问题

| 想知道什么 | 看哪里 | 调用方得到的保证 |
| --- | --- | --- |
| 算法能否保留实参 | `<T>` / `<borrow S>` | 前者可按值复制并独立存储，后者限调用期借用 |
| 这一调用可以做什么 | `S sink` / `mut S sink` / 既有具体独占类型的 `move` | 只读、独占写、整体移交。`borrow S` 不能配 `move S` |
| 能调用哪些操作 | `where S : DiagnosticSink` | 只允许约束声明的行为。`mut` 方法仍须取得写权限 |

### 从一份真正的诊断开始

v0.3.0 的 `ast.Builder.Report` 可以接收诊断。旧版把接收者改成普通 `S`，方法不可见，独占构建器也不符合值实参要求。两个问题分别由接口和借用泛型解决。以下是拟放在同一 AST 模块内的增量示例，沿用已有 `Diagnostic`，另给 `Builder` 的声明加 `: DiagnosticSink`，保留它已有的公开方法。

```csharp
pub interface DiagnosticSink {
    mut void Report(Diagnostic diagnostic);
}

mutable type Counter : DiagnosticSink {
    mut int Count;

    pub mut void Report(Diagnostic diagnostic) {
        this.Count += 1;
    }
}

pub void ReportAll<borrow S>(mut S sink, ListView<Diagnostic> items)
    where S : DiagnosticSink
{
    foreach (let item in items) {
        sink.Report(item);
    }
}
```

把同一份稳定列表的 `items[..]` 分别交给 `ReportAll(mut builder, items[..])` 和 `ReportAll(mut counter, items[..])`。传入两条位置不同的有效诊断，构建器应保留两条，计数器从 0 到 2，调用者还可以继续用两者。改成只读 `S sink` 后应在 `sink.Report` 处拒绝写入，关联接口签名。构建器追加可能分配，静态分派本身不要求装箱、复制接收者或引入 GC。

## 相等性与键能力

| 类型 | `Equatable`，支持 `==` 和 `!=` | `Key`，可用于字典键和集合元素 |
| --- | --- | --- |
| `byte`、`int`、`bool`、`char`、`string`、无载荷枚举 | 支持 | 内置 |
| 普通不可变记录、带载荷枚举 | 所有字段或全部载荷可比较时自动具备 | 显式 `key type` 或 `key enum`，组成部分都须是键 |
| `Option<T>` | 取决于 `T` | 取决于 `T`，保留每层分支 |
| `List`、`Dictionary`、`Set` | 暂无隐式深度比较 | 不允许 |
| 视图、可变值、独占值、构建器、`Shared` | 不增加结构比较，保留视图的显式操作和共享句柄已有的空值判断 | 不允许 |

- 值类型须深度不可变，私有字段同样参与。强类型 ID 比较包含来源和索引。`SymbolId` 和 `NameId` 即使布局相同也不能互比。保留已有的 `byte → int` 提升，`char` 独立。不同容器实例没有协变转换。
- 记录按声明顺序比字段，枚举先比分支，再比当前分支的载荷。禁止比较填充字节、无效载荷或字符串存储地址。字符串和视图查询使用相同的精确 UTF-8 字节规则，大小写敏感，无规范化。字符串成本随检查的字节数变化。
- 同一键类型的相等值在同一张表中必须有一致哈希。哈希仅用于定位候选，碰撞后比较完整键。哈希值、种子和桶顺序不能进入持久协议或决定遍历顺序。首版不公开自定义比较、哈希函数或运算符重载。
- 在泛型定义处，`where K : Key` 允许比较和建表，`where T : Equatable` 只允许比较。普通 `T` 没有这两种保证。泛型记录按实参判定可比较性。显式泛型键须能从声明约束证明全部字段合法，例如 `key type Box<T> where T : Key { T Value; }`。不符合要求时沿字段或分支给出原因链。
- 可查询的摘要列出两种能力和所需条件。给公开记录增加私有的列表字段可能撤销可比较性，应在影响分析中可见。添加私有字段也可能改变相等行为，需按调用方场景复测。

```csharp
bool Same<T>(T a, T b) where T : Equatable {
    return a == b;
}

V? Lookup<K, V>(Dictionary<K, V> entries, K name) where K : Key {
    return entries.TryGet(name);
}
```

把 `Lookup` 的条件改成 `Equatable`，参数中的字典已经不合法。另测订单号 `key type OrderId { string Text; }`，两份来源独立的 `"AB"` 必须命中，`"ab"` 不命中。

## 接口与约束

1. `pub interface SourceProvider { ... }` 只声明实例方法，成员隐含为契约的一部分。类型在名字及类型参数后写 `: SourceProvider, Named`。普通、可变、独占记录及其合法泛型实例都可显式实现。实现方法须公开。只具有相同方法名但未声明实现的类型不满足约束。
2. 比较方法名、接收者只读或 `mut`、参数数量与顺序、类型和 `read/mut/move` 模式、返回类型、可选层级与 `throws` 类型，规范化 `T?` 等价拼写，形参名可不同。列全缺失和不匹配的成员，关联接口、实现和调用处。两个接口的同名同契约方法可以共享实现，同名不同契约拒绝组合。无按参数重载。
3. 顶层泛型函数在 `throws E` 之后、函数体之前写 `where`。泛型类型和枚举在主体前写。每个参数最多一条 `where`，同参数多个能力用逗号分隔，不同参数重复 `where`。约束须指向可见的接口或内置能力。公开声明不得泄漏私有约束。
4. 定义处独立检查，包括从未实例化的泛型体。调用处沿用实参推导，再检验约束，不依赖返回类型猜测。单态化只生成可达实例，复用同一声明和实参组合，沿用递归实例上限。泛型体中方法指向接口契约，具体实例另记实际调用边、I/O 和 GC 依赖。不得把一个磁盘实现的副作用传播给所有实现。
5. `interface` 只作静态约束和实现声明，暂缓接口类型的字段或局部变量、`dyn`、泛型接口、方法自带类型参数、继承、默认实现、关联类型及独立 `impl`。需要运行时选择时先在调用边界显式分支。

## 借用泛型的最小范围

- 先仅在顶层函数引入 `borrow` 类型参数，可与值参数混用。`S` 仅用作直接借用形参或转借给同样受限的函数。实际类型可为普通值、普通可变对象、独占类型、构建器或合法视图。只读视图不能升级为 `mut`。`void`、共享句柄和原有禁止跨调用的情况仍拒绝。
- `mut` 实参必须有写权限。按现有字段路径和求值顺序验证独占访问，所有重叠限制跨泛型转借有效。不能通过泛型延长临时视图寿命、移动借来的对象或替换其所有者。正常与错误出口均归还借用，已进行的写入不自动撤销。
- 拒绝 `let saved = sink;`、`return sink;`、`Some(sink)`、`List<S>`、`move sink`。即使所有已知实参都能复制，定义处仍拒绝。实现可返回独立拥有的 `string` 等结果。`<unique T>` 等有消费或存储独占泛型元素的真实需求后再评审。

## 前端和工具约定

`interface` 为新声明关键字。`key` 仅在 `type/enum` 修饰位置、`borrow` 在类型形参修饰位置、`where` 在约束位置、`as` 在导入别名位置具有特殊含义。保留 `key` 作普通变量名和 `items.Set(...)` 作既有成员调用。`key` 不与 `mutable` 或 `unique` 组合。`Equatable`、`Key` 与[新增预定义集合类型](collections.md)在类型及约束位置具有固定身份。

语法树保留实现列表、每一项约束和借用修饰的原始位置。`lite api` 展示参数类别、约束、实现关系、接收者和参数权限、可选层级、错误和副作用。只在选定实例上给出确定的具体实现。语义查询见[工具契约](queries.md)。

[版本首页](README.md) · [集合](collections.md) · [兼容与迁移](migration.md)
