# v0.3.0 所有权、成员可见性与借用

**状态**　已采纳并在 v0.3.0 实现。 对应[独占值](../../decisions/0015-unique-ownership.md)与[模块封装](../../decisions/0018-module-members.md)。保留[首版读写规则](../v0.1.0/language.md)，下列变更同时影响前端、接口摘要、资源分析及原生清理。

## 从一个真实调用开始

`scanner.Next` 读取源码并推进游标。v0.2.0 将 `mut` 实参限制为可写局部变量或可转借的参数，直接传字段会报 `E0206`。拷出游标再写回会使失败路径的游标状态取决于写回位置。

下面是 v0.3.0 的已支持的调用，假设 `Parser` 在同一模块还持有构建器。允许该调用后，游标直接反映扫描器实际执行的写入，失败不会自动撤回。

```csharp
scanner.LexStep Advance(mut Parser p) throws scanner.Diagnostic {
    return scanner.Next(p.Source, mut p.Cursor)?;
}
```

### 借用路径

1. 按从左到右的顺序求值，以实际绑定的声明身份为根，追加静态解析的字段名。方法接收者和嵌套调用都参与检查。每段路径先核对可见性，再核对可写性。`mut` 传入一个字段要经过可写的根和逐层的 `mut` 字段。
2. 同一路径和祖先、后代路径重叠。只读之间可重叠。写入、整体移交、换绑或消费式解构与仍活跃的重叠借用冲突。普通调用中先取得的借用覆盖后续实参求值，直至调用结束。循环和视图借用按[集合规则](collections.md)延长。
3. 同一普通值或独占值下，第一处不同的静态字段能证明两条路径互不重叠。路径穿过共享句柄、动态下标或切片时不据此假定独立。本版不开放 `mut items[i]`，也不开放跨函数传递共享句柄。已有共享对象字段写入规则继续生效。
4. 诊断给出两条实际路径、访问方式、先前借用的位置及阻止修改的具体字段。对 `Use(mut p.Tree, p.Read())`，只读方法可能观察整个 `p`，仍冲突。

| 调用片段 | 预期 |
| --- | --- |
| `Read(p.Source, mut p.Cursor)` | 允许两个独立字段分别读写 |
| `Build(mut p.State.Tree, mut p.State.Diagnostics)` | 允许互不重叠的嵌套字段 |
| `Read(p, mut p.Cursor)`、`Swap(mut p.Cursor, mut p.Cursor)` | 拒绝根与子字段重叠、重复借用 |
| `p.Tree.Add(ParseExpr(mut p)?)` | 先借用接收者再借用整个 `p` 会冲突。先解析到局部变量，再追加 |
| `Inspect(p.State, mut p.State.Tree)` | 拒绝祖先和子字段重叠，即使调用时只打算读别的字段 |

## 谁能构造一个值

一文件一模块。`pub type` 允许其他模块在签名中使用该类型。字段、方法、直接构造各自默认模块内可见，同模块的其他类型与顶层函数也能访问。公开枚举的每个分支都公开以支持穷尽检查。大小写只表达命名风格。

```csharp
// geometry.lite，独立模块示例
pub type Point {
    pub int X;
    pub int Y;
    pub constructor;
}

pub type Range {
    pub int Start;
    pub int End;
}

pub enum RangeError { Negative, Reversed }

pub Range CreateRange(int start, int end) throws RangeError {
    if (start < 0) { throw RangeError.Negative; }
    if (start > end) { throw RangeError.Reversed; }
    return Range(start, end);
}
```

外部 `geometry.Point(1, 2)` 允许。`geometry.CreateRange(1, 2)?` 允许并返回可读的值。外部 `geometry.Range(2, 1)` 和 `range with { End = -1 }` 都拒绝。若类型必须始终保持约束，应将影响约束的可变字段留在模块内。

| 操作 | 要求 |
| --- | --- |
| 公开字段和方法 | `pub` 控制可见性。`pub mut int Position;` 还要满足接收者可写才允许修改。`pub mut void Advance()` 同理 |
| 顺序构造 | 本模块按声明顺序传全字段。外部需要公开类型和显式 `pub constructor;`。该声明在公开类型内最多一次且要求全部字段公开。所有字段公开也不会自动导出构造 |
| `shared T(...)` | 同样检查构造权限，另受现有共享类型限制。独占类型不允许创建共享句柄 |
| `with` | 只用于可复制的不可变普通类型，要求完整构造权限及目标字段可见。不能通过替换公开字段绕过工厂验证 |
| 解构 | 需看见所有字段且列全，每个字段只出现一次，目标名不重复。`Field: _` 不绕过可见性。解构读取已有状态本身无需构造权 |
| 公开签名 | 校验公开字段、方法、参数、返回、错误、枚举载荷及其嵌套类型。公开类型可以包含私有实现字段。公开方法使用私有类型作形参仍报 `E0604` |
| 默认值 | 禁止隐式零值构造、`default<T>` 和通过预留列表容量读取未初始化槽。复杂初始化由模块工厂完成 |

接口查询对外只展示实际可见的成员与构造权限。隐藏字段仍参与类型能力、可移动性和清理检查。库根的 GC 和 I/O 分析应从公开函数及公开方法出发，经调用边追踪私有实现。

### AI 只看模块接口能知道什么

以[双文件样例](README.md)中的 `lite api ast.lite --json` 为例。下列字段为候选节选，完整响应保留定义位置、参数、返回、`throws`、`io` 和 `requires_gc` 等旧字段。

```json
{
  "name": "ExprId",
  "public": true,
  "mutable": false,
  "unique": false,
  "constructible": false,
  "fields": [],
  "methods": []
}
```

`constructible` 表示其他模块能否直接按字段顺序构造。`fields: []` 只说明没有对外可见的字段，不能据此假设类型没有存储。`Builder.Add` 应公开可写接收者和返回的 `ExprId`。`Finish` 的参数应保留 `move`。泛型声明给出有序的 `type_parameters` 及每个参数的值约束，类型位置以 `Option<T>` 规范化普通可选值。单文件程序仍保留旧版列出自身声明的入口，库摘要按外部权限过滤。

若调用者试图直接构造 ID，给出声明位置，并列出可见且返回该类型的候选入口，例如 `Builder.Add`。候选只提供导航。为取得一个 ID 而添加节点会改写语法树，工具不能替调用者执行这一步。

## 独占值的状态

`unique type` 可以含不可变资源，`unique mutable type` 另外允许可写字段和方法。外层独占属性必须显式声明，即使字段都是普通值也可主动限制复制。普通类型嵌入独占资源时在字段定义处诊断，不能因新增私有字段悄悄更改调用约定。

| 写法 | 对所有权的影响 |
| --- | --- |
| `Inspect(p)`、`Parse(mut p)` | 分别借只读和独占写权限，不取得所有权。借来的独占对象不能被移交、解构消费或以拥有值返回 |
| `var b = Start();` | 构造、工厂调用返回的新所有者可直接接收。临时值只有一个接收者 |
| `let b = move a;`、`Finish(move b)` | 整个所有权转移，旧绑定立即失效。拥有资源的 `let` 可以移交，但不能通过该绑定修改。`move` 形参获得所有权，继续遵守绑定的读写规则 |
| `return move b;` | 移交已有独占局部值。可直接返回新构造的独占临时值。调用方接手，函数退出时不能再清理一次 |
| `a = move b;` | 可换绑的目标接管新值，先求值再释放目标仍持有的旧值。拒绝自移交和与活跃借用重叠的移动 |
| `move p.Tree`、`var copy = p;` | 拒绝局部字段移动及隐式复制独占值。所有字段必须一起移交或参与一次完整解构 |

独占字段允许保存其他独占值和构建器。本版不扩展普通枚举载荷、共享对象字段及普通泛型实参去容纳独占值。`StringBuilder` 保留首版局部与传参用法，并可装入独占容器后整体移交。`unique` 本身不触发堆分配或追踪式 GC。

### 解构与清理

```csharp
type Pair {
    int Left;
    int Right;
}

unique mutable type Buffers {
    mut ListBuilder<int> Values;
    mut StringBuilder Scratch;
}

List<int> Finish(move Buffers buffers) {
    let Buffers { Scratch: _, Values: data } = move buffers;
    return List<int>.From(move data);
}
```

- 普通值 `let Pair { Right: y, Left: x } = pair;` 复制所取的值，原值仍有效。消费式解构先求值一次，再使原绑定失效，按字段名建立新的所有者。允许调整书写顺序。禁止部分解构、位置解构和 `..`。若要修改解出的独占值，显式移交给新的 `var`。
- 在解构完成时按声明逆序清理显式忽略的资源。保留的绑定从此负责各自的生命周期。新增字段时在全部遗漏位置报告 `missing_fields`，禁止自动补 `_`。
- 数据流分析覆盖条件、循环回边、短路、`match`、`yield` 和早退。合流时只考虑可到达的路径。一条路径可能已经移交的值禁止继续使用，除非所有可达路径都重新初始化。
- 在正常出口与 `return / throw / ? / yield / break / continue` 上先保存需移交的结果，再按逆序清理退出作用域内仍拥有的资源。实参、插值或集合元素求值到一半提前退出，同样清理尚未交付的临时值。被调方已接管后即使失败也不归还。运行时致命契约故障沿用原有终止规则，不承诺异常展开。

[版本首页](README.md) · [迁移](migration.md) · [资源验收](acceptance.md)
