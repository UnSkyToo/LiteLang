# 泛型运算、跨树访问、构造权限与属性绑定对照

**Windows x64，v0.6.0@5593cf4 实测。** 正式开发包 SHA-256 为 `f0fc2e008a704a830c91d7ff44cb5e1b344743d8218255e95b2f6fb86a33287c`。只改动临时副本。下列 LiteLang 源码使用已发布的语法，另有明确标记的拒绝用例。[运算符与成员语法](../design/v0.7.0/operators.md)已选定方向，新增机制尚未实施。C# 和 Rust 的结果来自各自的宿主程序。

## 1. 用现有接口完成一次泛型求和

两端使用随包工具和 LLD，链接库来自本机 MSVC 14.52.37025 和 Windows SDK 10.0.26100.0。源文件均为 UTF-8、无 BOM、LF 结尾。命令使用工具名简写。执行只取成功构建的 JSON 指定的 output，核对退出码及两个标准流。下面是 `main.lite` 和 dev 调用。通过用例另将 dev 换成 release。

```lite
interface Add<T> {
    T Add(T other);
}

type Count : Add<Count> {
    int Value;

    pub Count Add(Count other) {
        return Count(this.Value + other.Value);
    }
}

type Span {
    int Start;
    int End;

    int Length() { return this.End - this.Start; }
}

T Sum<T>(T initial, ListView<T> items) where T : Add<T> {
    var total = initial;
    foreach (let item in items) {
        total = total.Add(item);
    }
    return total;
}

int Main() {
    let counts = [Count(17), Count(25)];
    let empty: List<Count> = [];
    let a = Sum(Count(0), counts[..]);
    let b = Sum(Count(0), empty[..]);
    let span = Span(5, 9);
    let changed = span with { End = 12 };
    let large = b'\xFF';
    let one = b'\x01';
    print($"{a.Value} {b.Value} {span.Length()} {changed.Length()} {large + one}");
    return 0;
}
```

```powershell
lite.exe build main.lite --no-gc --profile dev --debug none --linker lld --no-cache --reproducible --json --json-version 2
native.exe build main.lite --no-gc --profile dev --debug none --linker lld --no-cache --reproducible --json --json-version 2
```

| 独立输入 | 两端、两个配置的标准输出 |
| --- | --- |
| 原样 | `42 0 4 7 256` |
| 仅将 `Span(5, 9)` 换为 `Span(9, 5)` | `42 0 -4 3 256` |
| 仅在 Length 的 return 前加 `print("read");` | 先分两行输出 read，再输出 `42 0 4 7 256` |

三个输入共 12 次程序执行，均退出 0，stderr 为空。当前求和需要显式初值，空列表返回初值。交换同型位置参数可以正常编译但破坏范围含义。测试记录无不变量，具名字段可减少写错位置的机会，仍需约束或工厂验证起点与终点的关系。只读接收者本身不能排除标准输出。

下表逐行替换一次基线中的精确片段。只在 dev 构建，18 次均退出 1。右两列按报告的实际顺序保留全部错误码。新增语法触发的恢复诊断不作为未来的预期。

| 原文 | 替换 | lite.exe | native.exe |
| --- | --- | --- | --- |
| `type Count : Add<Count>` | `type Count` | E1502、E1502 | E1502、E1502 |
| `total.Add(item)` | `total + item` | E0104、E0104、E0104 | E0104 |
| `var total = initial;` | `var total = T.Zero();` | E0103 | E0104 |
| `let a = Sum(Count(0), counts[..]);` | `let n: int = Count(42); let a = Sum(Count(0), counts[..]);` | E0104 | E0104 |
| `{span.Length()}` | `{span.Length}` | E0108 | E0108 |
| `{span.Length()}` | `{span[0]}` | E1301 | E1301 |
| `Span(5, 9)` | `Span { Start = 5, End = 9 }` | E0005、E0005、E0103、E0103 | E0005、E0005、E0103、E0103 |
| `let changed = span with` | `span.End = 8; let changed = span with` | E0202 | E0201 |
| `End = 12` | `End = 12, End = 14` | E0101 | E0101 |

去掉显式接口后，两个调用仍然能看见同名 Add 方法，但约束不成立。已有泛型约束和普通方法不会自动授予运算符资格。

## 2. 独立模块中的构造、复制更新和读取效果

`lite.toml`、`src/ranges/ranges.lite`、`src/app/main.lite` 依次如下。

```toml
[project]
name = "access"
source = "src"

[targets]
app = "app"
```

```lite
pub type Range {
    pub int Start;
    pub int End;
    pub int Length() { return this.End - this.Start; }
}

pub Range Create(int start, int end) { return Range(start, end); }
```

```lite
import ranges;

int Mark(int n) {
    print($"{n}");
    return n;
}

int Main() {
    let pair = ranges.Create(Mark(5), Mark(9));
    print($"{pair.Length()}");
    return 0;
}
```

```powershell
lite.exe build --project lite.toml --target app --no-gc --profile dev --debug none --linker lld --no-cache --reproducible --json --json-version 2
native.exe build --project lite.toml --target app --no-gc --profile dev --debug none --linker lld --no-cache --reproducible --json --json-version 2
lite.exe api --project lite.toml --target app --json --json-version 2
```

| 变体 | 两端结果 |
| --- | --- |
| 原始工厂 | 依次输出 5、9、4 |
| 仅将 ranges.Create 换成 ranges.Range | E0604 |
| 工厂创建后在调用方用 with 修改 End | E0604 |
| 增加公开构造后用 ranges.Range | 依次输出 5、9、4 |
| 增加公开构造后用工厂和 with | 依次输出 5、9、12、`4 7` |
| 原始工厂，Length 多做一次标准输出 | 依次输出 5、9、read、4 |

公开构造在首个字段前插入 `pub constructor;`。with 变体将调用方输出语句替换为以下两行。效果变体与第 1 节插入相同。

```lite
    let edited = pair with { End = Mark(12) };
    print($"{pair.Length()} {edited.Length()}");
```

12 次构建中的 8 次成功都执行了生成物，程序退出 0，stderr 为空。另 4 次构建退出 1。只在工厂基线与效果变体上运行上面的 api 命令。`Range.Length` 的 receiver 均为 read，返回 int，throws 为空。方法级 io 从空变为 `["stdout"]`。两个程序的 Main 自己就有输出，不能只看整个目标的输出标志。

## 3. 用真实语法树验证 ID 归属

在开发包自举工程的临时副本里为现有 `[targets]` 追加 `trial = "cmd.trial"`，在 `src/cmd/trial/main.lite` 中使用以下代码。其他源码保持原样。

```lite
import syntax.ast;
import syntax.parse;
import syntax.scanner;

int Main() {
    var session = ast.NewSession();
    let a = parse.Parse("int Main() { return 41; }", mut session);
    let b = parse.Parse("int Main() { return 42; }", mut session);
    if (let id = a.ExprAt(1)) {
        if (let node = a.GetExpr(id)) {
            print(node.Data);
        } else { return 10; }
        if (let other = b.GetExpr(id)) { return 11; }
    } else { return 12; }
    if (let id = b.ExprAt(1)) {
        if (let node = b.GetExpr(id)) {
            print(node.Data);
        } else { return 13; }
    } else { return 14; }
    let span = scanner.Span(5, 9);
    let changed = span with { End = 12 };
    print($"{a.StoredCount()} {b.StoredCount()} {span.End} {changed.End}");
    return 0;
}
```

```powershell
lite.exe build --project lite.toml --target trial --no-gc --profile dev --debug none --linker lld --no-cache --reproducible --json --json-version 2
native.exe build --project lite.toml --target trial --no-gc --profile dev --debug none --linker lld --no-cache --reproducible --json --json-version 2
```

两端各运行一次，均退出 0，stderr 为空。三行输出均为以下内容。

```text
41
42
7 7 9 12
```

两个 Tree 的 StoredCount 相同，第二棵树存在相同的表达式槽，但拒绝第一棵树的 ID。样例中槽 1 是返回的整数字面量，槽位不能作为稳定身份。源码另复核了 [scanner.Span](../../selfhost/src/syntax/scanner/scan.lite) 的直接构造和 with 不改变旧值。[语法树](../../selfhost/src/syntax/ast/ast.lite)的 Tree.GetExpr 返回可选值，不能在改写为索引语法时跳过 Owner 校验或改变失败语义。

## 4. C# 的泛型字节加法和成员绑定

使用 .NET SDK 11.0.101、Roslyn 5.12.0-1.26569.104、net11.0 和运行时 11.0.1。以 `-optimize+ -checked-` 编译同一份文件，分别指定 `-langversion:13.0` 和 `-langversion:14.0`。第三轮仍使用 14.0，但把读取和写入存储的每一处 `field` 引用改为 `this.field`，字段声明本身不变。

```csharp
using System;
using System.Numerics;

readonly struct Count : IAdditionOperators<Count,Count,Count>,
                        IAdditiveIdentity<Count,Count> {
    public int Value { get; }
    public Count(int n) => Value = n;
    public static Count AdditiveIdentity => new Count(0);
    public static Count operator +(Count a, Count b)
        => new Count(checked(a.Value + b.Value));
}
readonly struct Offset {
    public int Value { get; }
    public Offset(int n) => Value = n;
    public static implicit operator int(Offset x) => x.Value;
}
class Probe {
    int field;
    public required int Value {
        get { Console.Write("get "); return field; }
        init { Console.Write("init "); field = value; }
    }
    public int this[int index] {
        get { Console.Write("read "); return field; }
        set { Console.Write("write "); field = value; }
    }
}
class Trial {
    static T Sum<T>(params T[] values)
        where T : IAdditionOperators<T,T,T>, IAdditiveIdentity<T,T> {
        T total = T.AdditiveIdentity;
        foreach (T value in values) total = unchecked(total + value);
        return total;
    }
    static T CheckedAdd<T>(T a,T b) where T : IAdditionOperators<T,T,T>
        => checked(a + b);
    static int Key() { Console.Write("index "); return 0; }
    static int Rhs() { Console.Write("rhs "); return 2; }
    static void Main() {
        byte a = 255, b = 1;
        Console.WriteLine(a + b);
        Console.WriteLine(Sum(a,b));
        try { Console.WriteLine(CheckedAdd(a,b)); }
        catch (OverflowException) { Console.WriteLine("overflow"); }
        Console.WriteLine(Sum(new Count(17),new Count(25)).Value);
        Console.WriteLine(Sum<Count>().Value);
        Console.WriteLine(new Offset(17) + new Offset(25));
        var p = new Probe { Value = 40 };
        p[Key()] += Rhs();
        Console.WriteLine(p.Value);
    }
}
```

三次前六行完全相同。直接字节加法得到 int 值 256，泛型通过要求 T 返回 T 的接口做 unchecked 加法得到 byte 值 0，checked 版本捕获溢出。Count 的和为 42，空序列为 0。两个 Offset 仅通过隐式转换就能相加，结果为 int 值 42。

| 语言版本与写法 | 最后一行 | 编译警告 |
| --- | --- | --- |
| 13.0，原样 | `init index read rhs write get 42` | 无 |
| 14.0，原样 | `init index read rhs write get 40` | 两处 CS9258 |
| 14.0，显式 this.field | `init index read rhs write get 42` | 无 |

属性访问器中的 field 在 C# 14 绑定到编译器生成的属性存储，索引器仍然使用同名显式字段。两种读取由此观察到了不同的存储。显式限定后恢复。详见 [C# field 关键字](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/keywords/field)。这是特定语言版本与源码组合的实测，不能外推为所有属性或索引器都会改变结果。

## 5. Rust 的约束和索引

使用 rustc 1.100.1 (20ddd0171 2026-11-25)，`--edition=2024 -C opt-level=2` 和 MSVC 链接器。Zero 为这个样例自己定义的 trait。

```rust
use std::ops::{Add, Index};
#[derive(Clone, Copy)]
struct Count(i32);
impl Add for Count {
    type Output = Self;
    fn add(self, other: Self) -> Self {
        Count(self.0.checked_add(other.0).unwrap())
    }
}
trait Zero { fn zero() -> Self; }
impl Zero for Count { fn zero() -> Self { Count(0) } }
fn sum<T: Zero + Add<Output=T>>(items: Vec<T>) -> T {
    items.into_iter().fold(T::zero(), |a,b| a+b)
}
struct NodeId(usize);
struct Table { values: [Count;2] }
impl Index<NodeId> for Table {
    type Output = Count;
    fn index(&self, id: NodeId) -> &Self::Output { &self.values[id.0] }
}
fn main() {
    let t = Table { values: [Count(17), Count(25)] };
    println!("{}", sum(vec![t[NodeId(0)], t[NodeId(1)]]).0);
    println!("{}", sum::<Count>(vec![]).0);
    println!("{:?}", u8::try_from(256i32).ok());
}
```

输出三行 42、0、None。`Add<Output=T>` 约束结果，`Zero` 负责产生初值，索引器返回借用，Count 实现了 Copy。样例 NodeId 只封装索引，没有第 3 节中的树归属。Go 未做本地执行，对照见[规范](https://go.dev/ref/spec)。

本地记录在 `dist/planning/v0.7.0/` 的 `operators-current.json`、`operators-access.json`、`operators-trees.json`、`operators-hosts.json`，不进入正式发布物。共 22 次 LiteLang 程序运行、22 次拒绝构建、两份公开接口报告与四次宿主程序运行。

[已有静态接口](../design/v0.5.0/interfaces.md) · [运算与成员语法](../design/v0.7.0/operators.md) · [文档索引](../README.md)
