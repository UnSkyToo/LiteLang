# 回调与环境 · 同步借用、保存快照、整体移交与单次消费

**Windows x64，v0.6.0@5593cf4 实测。** 使用正式包中的程序。下列 21 个文件各自独立，UTF-8、无 BOM、LF、保留末尾换行。[闭包讨论稿](../design/v0.7.0/closures.md)中的新语法尚未实现。保存状态的例子用普通记录或独占记录手写环境，不能据此估算新闭包的布局或分配次数。

## 检查和运行

每个片段单独写入 main.lite。样例包中的 checker 与开发包中的 Rust 种子各检查一次。对共同通过的输入，用开发包中两个入口在不同的空目录构建。按 JSON 输出的 output 路径运行产物，运行时设置 `LITE_TEST_LIST=1`。

```powershell
checker.exe main.lite --no-gc
lite.exe check main.lite --no-gc --json
native.exe build main.lite --no-gc --test-runtime --profile release --debug none --linker lld --no-cache --json --json-version 2
lite.exe build main.lite --no-gc --test-runtime --profile release --debug none --linker lld --no-cache --json --json-version 2
```

两端各通过 8 份、拒绝 13 份。16 次原生运行均返回 42，标准输出为空，测试运行库报告 `live=0`。下表是**每次运行**的计数，两个入口结果相同。calls 是测试分配器的调用数，含扩容，不表示调用回调的次数。零计数仅适用于这条执行路径和测试运行库覆盖的操作。

| 输入 | 列表元素 copies | 列表 releases | 分配 calls | 验证内容 |
| --- | ---: | ---: | ---: | --- |
| named、zero | 0 | 0 | 0 | 具体函数、显式实例化和无捕获 Lambda 都可返回 |
| mutable、error | 0 | 0 | 0 | 顺序写入。错误路径释放借用，保留已经发生的写入 |
| snapshot | 0 | 0 | 0 | 两次不同的借用分别读 20 和 30，保存的记录仍读 20 |
| copy | 2 | 2 | 4 | 来源继续使用，独立快照不变 |
| owned | 0 | 1 | 2 | 交出来源，环境只读，连续读取两次 |
| once | 0 | 1 | 2 | 调用时移出内容，旧任务被消费 |

`snapshot` 里的两次调用没有共享一个延迟执行的闭包。`copy` 调用 `ToList()`，不是给 Builder 增加隐式复制。`owned` 与 `once` 的关键差别是调用时是否取走内容。两者在保存时都要移交构建器，只有后者在执行时消费环境。这个对照可以检验所有权规则，不能证明编译器执行了逃逸优化。

在 `mutable` 中，独立检查器的 Capture 事件把模式 mut、局部声明 [94,99)、捕获名 [120,125) 和 Lambda [115,147) 连到一起。位置均为原始 UTF-8 半开字节区间。修复时应同时检查这些位置和实际写入。

## 通过的输入

### named · 按分支返回不同的具名函数值

```csharp
T Id<T>(T x) { return x; }
int Next(int x) { return x + 1; }
fn(int) -> int Select(bool add) {
    if (add) { return Next; }
    return Id<int>;
}
int Main() {
    let f = Select(true);
    let g = Select(false);
    return f(g(41));
}
```

### zero · 无捕获 Lambda 可以返回

```csharp
fn(int) -> int Make() { return x => x + 1; }
int Main() {
    let f = Make();
    return f(41);
}
```

### mutable · 同一调用期间写两次

```csharp
void Twice(borrow mut fn(int) -> void put) {
    put(20);
    put(22);
}
int Main() {
    var total = 0;
    Twice([mut total] x => { total += x; });
    return total;
}
```

### snapshot · 两次同步借用与一份手写快照

```csharp
type Minimum {
    int Floor;
    bool Allows(int n) { return n >= this.Floor; }
}
Minimum Save(int limit) { return Minimum(limit); }
bool Test(borrow fn(int) -> bool f) { return f(25); }
int Main() {
    var limit = 20;
    let before = Test([limit] n => n >= limit);
    let saved = Save(limit);
    limit = 30;
    let after = Test([limit] n => n >= limit);
    if (before && !after && saved.Allows(25)) { return 42; }
    return 1;
}
```

### copy · 保存列表快照后复用原构建器

```csharp
type Saved {
    List<int> Items;
    int Read() { return this.Items[0] + this.Items[1]; }
}
Saved Save(ListBuilder<int> b) { return Saved(b.ToList()); }
int Main() {
    var b = ListBuilder<int>();
    b.Add(20);
    b.Add(22);
    let saved = Save(b);
    b.Clear();
    b.Add(99);
    if (saved.Read() != 42 || b[0] != 99) { return 1; }
    return saved.Read();
}
```

### owned · 整体移交构建器后反复读取

```csharp
unique type Saved {
    ListBuilder<int> Items;
    int Read() { return this.Items[0] + this.Items[1]; }
}
Saved Save(move ListBuilder<int> b) { return Saved(move b); }
int Main() {
    var b = ListBuilder<int>();
    b.Add(20);
    b.Add(22);
    let saved = Save(move b);
    if (saved.Read() != 42) { return 1; }
    return saved.Read();
}
```

### once · 消费环境并移交内容

```csharp
unique type Pending { ListBuilder<int> Items; }
Pending Prepare() {
    var b = ListBuilder<int>();
    b.Add(20);
    b.Add(22);
    return Pending(move b);
}
List<int> Take(move Pending task) {
    let Pending { Items: b } = move task;
    return List<int>.From(move b);
}
int Main() {
    let task = Prepare();
    let items = Take(move task);
    return items[0] + items[1];
}
```

### error · 回调失败后借用结束，写入保留

```csharp
enum Fault { Stop }
void Apply(borrow mut fn() -> void throws Fault action) throws Fault { action()?; }
int Main() {
    var n = 0;
    match (Apply([mut n] () => { n += 1; throw Fault.Stop; })) {
        Ok => { return 1; }
        Err(_) => { n += 41; }
    }
    return n;
}
```

## 拒绝结果

| 输入 | LiteLang checker | Rust 种子 | 评审重点 |
| --- | --- | --- | --- |
| field | E1703 | E1701 | 普通函数值字段的限制，不能统一解释成借用逃逸 |
| borrowfield、local、returned、leak | E1703 | E1703 | 保存借用环境或越过调用边界 |
| missing | E1702 | E1702 | 缺少捕获 |
| readonly | E0202 | E0202 | 没有写权限 |
| twice、moved | E0205 | E0205 | 资源已移交 |
| typed | E0005、E0103 | E0005、E0005、E0103 | 旧版不认识显式参数头，错误恢复次数不同 |
| signature | E1701 | E1701 | 实参可提升不代表函数签名可替换 |
| generic | E1002 | E1701 | 缺少显式类型实参，应优先提示具体实例 |
| member | E0108 | E0108 | 没有绑定实例方法值 |

两处语义主诊断不同，另有一处语法恢复数量不同。它们只描述旧版的行为。新版应分别验收根因、主位置、关联位置、受阻范围与修复后的实例，不能只比较是否都拒绝。

### field · 把普通函数值放进记录

```csharp
type Box { fn(int) -> int Op; }
int Main() { return 0; }
```

### borrowfield · 把借用回调放进记录

```csharp
type Box { borrow fn(int) -> int Op; }
int Main() { return 0; }
```

### local · 把捕获回调绑定到普通函数值

```csharp
int Main() { let n = 1; let f: fn(int) -> int = [n] x => x + n; return f(41); }
```

### returned · 返回局部借用

```csharp
fn(int) -> int Make(int n) { return [n] x => x + n; }
int Main() { return 0; }
```

### leak · 返回借用回调形参

```csharp
fn(int) -> int Leak(borrow fn(int) -> int f) { return f; }
int Main() { return 0; }
```

### missing · 漏列捕获

```csharp
void Twice(borrow mut fn(int) -> void put) {
    put(20);
    put(22);
}
int Main() {
    var total = 0;
    Twice(x => { total += x; });
    return total;
}
```

### readonly · 向只读捕获写入

```csharp
void Twice(borrow mut fn(int) -> void put) {
    put(20);
    put(22);
}
int Main() {
    var total = 0;
    Twice([total] x => { total += x; });
    return total;
}
```

### twice · 再次消费同一个任务

```csharp
unique type Pending { ListBuilder<int> Items; }
Pending Prepare() {
    var b = ListBuilder<int>();
    b.Add(20);
    b.Add(22);
    return Pending(move b);
}
List<int> Take(move Pending task) {
    let Pending { Items: b } = move task;
    return List<int>.From(move b);
}
int Main() {
    let task = Prepare();
    let items = Take(move task);
    let more = Take(move task);
    return items[0] + more[1];
}
```

### moved · 移交后继续读来源

```csharp
unique type Saved {
    ListBuilder<int> Items;
    int Read() { return this.Items[0] + this.Items[1]; }
}
Saved Save(move ListBuilder<int> b) { return Saved(move b); }
int Main() {
    var b = ListBuilder<int>();
    b.Add(20);
    b.Add(22);
    let saved = Save(move b);
    if (saved.Read() != 42) { return 1; }
    return b.Count;
}
```

### typed · 显式标注参数类型

```csharp
int Main() { let f = (int x) => x + 1; return f(41); }
```

### signature · 用实参转换适配函数签名

```csharp
int Twice(int x) { return x + x; }
int Main() { let op: fn(byte) -> int = Twice; return op(b'*'); }
```

### generic · 省略泛型函数值的实例

```csharp
T Id<T>(T x) { return x; }
int Main() { let f: fn(int) -> int = Id; return f(42); }
```

### member · 绑定实例方法

```csharp
type Box { int N; int Get() { return this.N; } }
int Main() { let v = Box(42); let f: fn() -> int = v.Get; return f(); }
```

## C#、Rust 与 Go 的对照

在 .NET SDK 11.0.101 中，工厂函数分别捕获局部变量 limit 和提前另存的 frozen，建立委托后将 limit 从 20 改为 30，返回两个委托。对 25 的判断及具名函数组合输出 `False True 42`。把第一个回调改为 `static x => x >= limit` 后编译拒绝，报告 CS8820。这里复制的是 int，不能推广成引用对象的深拷贝。见 [C# Lambda](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/operators/lambda-expressions)。

```cs
using System;
class Demo {
    static int Twice(int x) => 2*x;
    static (Func<int,bool>,Func<int,bool>) Make() {
        int limit = 20;
        int frozen = limit;
        Func<int,bool> first = x => x >= limit;
        Func<int,bool> second = x => x >= frozen;
        limit = 30;
        return (first,second);
    }
    static void Main() {
        var (a,b) = Make();
        Func<int,int> named = Twice;
        var inc = static int (int x) => x+1;
        Console.WriteLine($"{a(25)} {b(25)} {named(inc(20))}");
    }
}
```

rustc 1.100.1，edition 2024。下例输出 `true 30 2 2 CD`。按值捕获的数字保存 20。移进来的第一个字符串被读两次，第二个则在调用时被移出。另测借用仍将使用时覆盖变量，报告 E0506。对移出字符串的闭包再次调用，报告 E0382。见 [Rust 捕获与调用契约](https://doc.rust-lang.org/reference/types/closure.html)。

```rust
fn make() -> (impl Fn(i32) -> bool,i32) {
    let mut limit = 20;
    let first = move |x:i32| -> bool { x >= limit };
    limit = 30;
    (first,limit)
}
fn main() {
    let (test,current) = make();
    let label = String::from("AB");
    let size = move || label.len();
    let payload = String::from("CD");
    let take = move || payload;
    println!("{} {} {} {} {}",test(25),current,size(),size(),take());
}
```

本机 PATH 未发现 Go 工具链。根据 [Go 函数字面量规范](https://go.dev/ref/spec#Function_literals)，捕获外部变量时共享其存储。没有将 Go 的预期行为计入运行结果。

[函数与闭包](../design/v0.5.0/functions.md) · [推导实验](lambda-inference-v0.6.0.md) · [文档索引](../README.md)
