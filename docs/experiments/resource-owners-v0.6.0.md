# 独占资源、文件提交和只读区间的对照

**Windows x64，v0.6.0@5593cf4 实测。** 对照[独占泛型和受限借用返回候选](../design/v0.7.0/unique-generics.md)。旧版程序只使用具体独占记录、现有借用与视图。候选语法出现于反例时，验证的只是旧编译器的边界。

## 1. 复现与范围

使用正式开发包和样例包，在新目录中把每份输入独立写为 main.lite，UTF-8、无 BOM、LF、含末尾换行。每个生成入口使用自己的构建目录。在另一个空工作目录运行成功产物，给该进程设置 `LITE_TEST_LIST=1`，检查退出值、标准流、工作目录与文件原始字节。下面所有 csharp 代码块均为独立的 LiteLang 输入。

```powershell
checker.exe main.lite --no-gc
lite.exe check main.lite --no-gc --json
native.exe build main.lite --no-gc --test-runtime --profile release --debug none --linker lld --no-cache --json --json-version 2
lite.exe build main.lite --no-gc --test-runtime --profile release --debug none --linker lld --no-cache --json --json-version 2
```

按输入字节去重为 44 份。两端共同接受 17 份，共同拒绝 24 份，有 3 份独立 checker 接受、Rust 种子拒绝。共同接受的双端程序和有分歧的三个 native 程序共运行 37 次，均返回 42，stdout 为空，测试运行库报告 `live=0`。有分歧的三例也尝试用 Rust 种子构建，均报 E0106。共同拒绝不代表错误码、位置与恢复次数完全相同。两个原始文件资源反例在复查时各重复检查了一次，计数时不重复计入。

## 2. 转交完整缓冲区还是保存快照

**parcel** 使用现有消费式解构把整个构建器交给结果。**snapshot** 读取同一数据，但保留独立的列表快照。两个版本均先借用观察，再消费容器。

```csharp
unique type Parcel { ListBuilder<int> Items; }
int Peek(Parcel p) { return p.Items[0]; }
List<int> Finish(move Parcel p) {
    let Parcel { Items: b } = move p;
    return List<int>.From(move b);
}
int Main() {
    var b = ListBuilder<int>();
    b.Add(20);
    b.Add(22);
    let p = Parcel(move b);
    if (Peek(p) != 20) { return 1; }
    let xs = Finish(move p);
    return xs[0] + xs[1];
}
```

```csharp
unique type Parcel { ListBuilder<int> Items; }
int Peek(Parcel p) { return p.Items[0]; }
List<int> Finish(move Parcel p) {
    return p.Items.ToList();
}
int Main() {
    var b = ListBuilder<int>();
    b.Add(20);
    b.Add(22);
    let p = Parcel(move b);
    if (Peek(p) != 20) { return 1; }
    let xs = Finish(move p);
    return xs[0] + xs[1];
}
```

| 输入 | 复制的列表元素 | 列表 retain / release | 分配及扩容调用 |
| --- | ---: | --- | ---: |
| parcel | 0 | 0 / 1 | 2 |
| snapshot | 2 | 0 / 2 | 4 |
| view、callback、fnView | 0 | 0 / 1 | 2 |
| slice | 2 | 0 / 2 | 4 |
| field | 0 | 1 / 2 | 2 |

两端在这些输入上的测试计数一致。没有测量任意类型的全部复制或长期占用。现有[真实 MFreeze 实验](data-processing-v0.6.0.md)说明，同样的取舍也存在于编译器源码里。

## 3. 同步借用、独立持有与返回限制

**view** 在调用方形成区间，**callback** 让被调方选择区间，**slice** 显式形成拥有值。范围都取第 1、2 号元素。

```csharp
int Sum(ListView<int> xs) { return xs[0] + xs[1]; }
int Main() {
    let xs = [9, 20, 22, 8];
    return Sum(xs[1..3]);
}
```

```csharp
int WithPair(List<int> xs, borrow fn(ListView<int>) -> int read) {
    return read(xs[1..3]);
}
int Main() {
    let xs = [9, 20, 22, 8];
    return WithPair(xs, pair => pair[0] + pair[1]);
}
```

```csharp
List<int> Pair(List<int> xs) { return xs[1..3].ToOwned(); }
int Main() {
    let xs = [9, 20, 22, 8];
    let small = Pair(xs);
    return small[0] + small[1];
}
```

**param** 直接从参数返回视图。两端均拒绝，checker 给出两条 E0902，种子给出一条。**field** 先将记录字段绑定成独立局部，允许取视图，观测到一次列表保留。直接从字段切片的 inplace 则报 E0901。

```csharp
ListView<int> Pair(List<int> xs) { return xs[1..3]; }
int Main() {
    let xs = [9, 20, 22, 8];
    let small = Pair(xs);
    return small[0] + small[1];
}
```

```csharp
type Data { List<int> Items; }
int Sum(ListView<int> xs) { return xs[0] + xs[1]; }
int Read(Data page) {
    let items = page.Items;
    return Sum(items[1..3]);
}
int Main() { return Read(Data([9, 20, 22, 8])); }
```

## 4. 资源清理与成功发布不同

**publish** 显式移交 FileWriter 给独占记录。内层的不可复制性、外层能否保存可变类型和是否允许修改字段分别检查。

```csharp
import std.env;
import std.fs;
import std.path;

enum Fault { Env(env.EnvError), Path(path.PathError), Write(fs.WriteError), Stop }
unique mutable type Pending { fs.FileWriter Writer; }
void Finish(move Pending p) throws Fault {
    let Pending { Writer: writer } = move p;
    fs.Commit(move writer)?(Fault.Write);
}
void Work() throws Fault {
    let root = env.CurrentDirectory()?(Fault.Env);
    let file = path.Join(root, "artifact.txt")?(Fault.Path);
    var writer = fs.BeginWrite(file, fs.WriteMode.CreateNew)?(Fault.Write);
    writer.WriteUtf8("42")?(Fault.Write);
    let pending = Pending(move writer);
    Finish(move pending)?;
}
int Main() {
    return match (Work()) { Ok => 42, Err(_) => 1 };
}
```

| 输入 | 清理或发布操作 | 实际观察 |
| --- | --- | --- |
| publish | 消费记录后调用 Commit | 两端只生成 artifact.txt，内容为两个字节 34 32（十六进制） |
| discard | 消费记录后调用 Abort | 两端目录为空 |
| bare | 正常离开时仍持有记录 | 两端目录为空 |
| unwind | 提前抛出 Fault.Stop 并由 Main 处理 | 两端目录为空 |
| second | 对已交出的 pending 再调用一次 Finish | 两端拒绝，E0205 |

只核对上述临时目录及探针可观察结果。没有模拟磁盘故障、提交与取消并发、进程崩溃或用户可定义析构。

## 5. 独占与可变性的检查分歧

**child** 用普通记录重现 FileWriter 的问题。以下输入在独立 checker 和 native 通过，Rust 种子在 [71,79) 报 E0106，路径为 `Envelope.Item → Resource`。

```csharp
unique mutable type Resource { mut int Value; }
unique type Envelope { Resource Item; }
int Main() {
    let r = Resource(42);
    let box = Envelope(move r);
    return box.Item.Value;
}
```

- 将外壳明确声明为 `unique mutable type`（mutableOwner），或将内部资源改为不含可变状态的 `unique type`（frozen），两端通过。去掉外壳的 unique（noUnique），两端报 E0203。
- baseline、baselineDrop 分别对应 publish 和 unwind 去掉外层 mutable。独立端通过，native 分别发布和放弃，Rust 种子在 [154,167) 报 E0106。recommit 两端都报移交后使用，种子还报告外层可变性错误。
- 当前独立端在 `DeclField` 遇到独占字段优先检查外层是否独占。Rust 的声明检查还会穿过具名字段追踪可变状态。实际语义需依据[独占规则](../design/v0.3.0/ownership.md)与[深度不可变保证](../design/v0.1.0/language.md)统一，不能根据一个入口已能生成代码来裁决。内建构建器和具名资源应分别回归。

**borrowMut** 证明现有借用泛型可在回调中临时修改构建器，之后由原调用者继续使用。它没有把借用存入泛型容器。

```csharp
void Update<borrow T>(mut T state, borrow fn(mut T) -> void action) {
    action(mut state);
}
int Main() {
    var b = ListBuilder<int>();
    Update(mut b, (mut items) => { items.Add(20); items.Add(22); });
    return b[0] + b[1];
}
```

## 6. 其他输入与旧版诊断

| 输入 | 结果 |
| --- | --- |
| fnView、forward、alt、built | 均通过。built 的外壳独占，实际类型参数只是 int |
| copied、partial、alias、noUnique | E0203，普通复制、字段单独移交或外层所有权不合法 |
| reuse、second | E0205，已移交后再用 |
| mutated | E0202，独占并不授予写权限 |
| concrete、slot、opt、list | E1001，值泛型不接受独占实参 |
| borrow | 两端均报两条 E1503，不能返回借来的 T |
| param、local、choose、text、viewCut、save | E0902，来源和重复诊断各有差异 |
| temp、inplace | E0901，缺少受支持的稳定来源 |
| builder | checker 报 E1301，种子报 E0901 |
| unique | 两端均报两条 E0005，尚不支持独占形参 |
| exclusive | 两端均先报 E0005，恢复时 checker 还报 E0104，种子还报 E0203 |

<details>
<summary>区间与来源</summary>

**inplace**

```csharp
type Data { List<int> Items; }
int Sum(ListView<int> xs) { return xs[0] + xs[1]; }
int Read(Data page) {
    return Sum(page.Items[1..3]);
}
int Main() { return Read(Data([9, 20, 22, 8])); }
```

**fnView**

```csharp
int Query(ListView<int> items, borrow fn(ListView<int>) -> int read) {
    return read(items[1..3]);
}
int Main() {
    let table = [9, 20, 22, 8];
    return Query(table[..], xs => xs[0] + xs[1]);
}
```

**temp**

```csharp
int Sum(ListView<int> xs) { return xs[0] + xs[1]; }
int Main() {
    let xs = [9, 20, 22, 8];
    return Sum([9, 20, 22, 8][1..3]);
}
```

**builder**

```csharp
int Sum(ListView<int> xs) { return xs[0] + xs[1]; }
int Main() {
    var xs = ListBuilder<int>();
    xs.Add(9);
    xs.Add(20);
    xs.Add(22);
    xs.Add(8);
    return Sum(xs[1..3]);
}
```

**save**

```csharp
type Saved { ListView<int> Items; }
int Main() { return 42; }
```

**text**

```csharp
StringView Head(string s) { return s.ViewBytes(0, 2); }
int Main() { return 42; }
```

**viewCut**

```csharp
StringView Short(StringView text) { return text; }
int Main() { return 42; }
```

**local**

```csharp
ListView<int> Pair(List<int> xs) { let t = [9, 20, 22, 8]; return t[1..3]; }
int Main() {
    let xs = [9, 20, 22, 8];
    let small = Pair(xs);
    return small[0] + small[1];
}
```

**choose**

```csharp
ListView<int> Pair(List<int> xs, List<int> ys, bool left) { if (left) { return xs[1..3]; } return ys[1..3]; }
int Main() {
    let xs = [9, 20, 22, 8];
    let small = Pair(xs, xs, true);
    return small[0] + small[1];
}
```

</details>

<details>
<summary>泛型、权限和移交</summary>

**unique**

```csharp
unique type Parcel<unique T> { T Items; }
int Main() { return 42; }
```

**concrete**

```csharp
unique type Parcel<T> { T Items; }
int Main() {
    var b = ListBuilder<int>();
    b.Add(42);
    let p = Parcel<ListBuilder<int>>(move b);
    return p.Items[0];
}
```

**slot**

```csharp
type Slot<T> { T Item; }
int Main() {
    var b = ListBuilder<int>();
    let p = Slot<ListBuilder<int>>(move b);
    return 42;
}
```

**opt**

```csharp
int Main() {
    let empty: ListBuilder<int>? = None;
    return 42;
}
```

**list**

```csharp
int Main() {
    let queue = ListBuilder<ListBuilder<int>>();
    return 42;
}
```

**exclusive**

```csharp
unique enum Slot { Full(ListBuilder<int>), Empty }
int Main() { return 42; }
```

**borrow**

```csharp
T Forward<borrow T>(T x) { return x; }
int Main() { return 42; }
```

**built**

```csharp
unique type Parcel<T> { T Items; }
int Main() {
    let p = Parcel<int>(42);
    return p.Items;
}
```

**copied**

```csharp
unique type Parcel<T> { T Items; }
int Main() {
    let p = Parcel<int>(42);
    let next = p;
    return next.Items;
}
```

**partial**

```csharp
unique type Parcel { ListBuilder<int> Items; }
int Peek(Parcel p) { return p.Items[0]; }
List<int> Finish(move Parcel p) {
    return List<int>.From(move p.Items);
}
int Main() {
    var b = ListBuilder<int>();
    b.Add(20);
    b.Add(22);
    let p = Parcel(move b);
    if (Peek(p) != 20) { return 1; }
    let xs = Finish(move p);
    return xs[0] + xs[1];
}
```

**reuse**

```csharp
unique type Parcel { ListBuilder<int> Items; }
int Peek(Parcel p) { return p.Items[0]; }
List<int> Finish(move Parcel p) {
    let Parcel { Items: b } = move p;
    return List<int>.From(move b);
}
int Main() {
    var b = ListBuilder<int>();
    b.Add(20);
    b.Add(22);
    let p = Parcel(move b);
    if (Peek(p) != 20) { return 1; }
    let xs = Finish(move p);
    return Peek(p) + xs[1];
}
```

**alias**

```csharp
unique type Job { ListBuilder<int> Items; }
int Inspect(Job job) { return job.Items[0]; }
int Main() {
    var b = ListBuilder<int>();
    b.Add(42);
    let job = Job(move b);
    let other = job;
    return Inspect(other);
}
```

**forward**

```csharp
unique type Job { ListBuilder<int> Items; }
Job Forward(move Job item) { return move item; }
int Main() {
    var b = ListBuilder<int>();
    b.Add(42);
    let job = Job(move b);
    let next = Forward(move job);
    return next.Items[0];
}
```

**alt**

```csharp
unique type Owner { int Value; }
int Use(Owner obj) { return obj.Value; }
int Main() {
    let obj = Owner(21);
    return Use(obj) + Use(obj);
}
```

**mutated**

```csharp
unique type Packet { ListBuilder<int> Items; }
int Main() {
    var b = ListBuilder<int>();
    let p = Packet(move b);
    p.Items.Add(42);
    return 42;
}
```

</details>

<details>
<summary>文件及具名资源的对照</summary>

**unwind**

```csharp
import std.env;
import std.fs;
import std.path;

enum Fault { Env(env.EnvError), Path(path.PathError), Write(fs.WriteError), Stop }
unique mutable type Pending { fs.FileWriter Writer; }
void Finish(move Pending p) throws Fault {
    let Pending { Writer: writer } = move p;
    fs.Commit(move writer)?(Fault.Write);
}
void Work() throws Fault {
    let root = env.CurrentDirectory()?(Fault.Env);
    let file = path.Join(root, "artifact.txt")?(Fault.Path);
    var writer = fs.BeginWrite(file, fs.WriteMode.CreateNew)?(Fault.Write);
    writer.WriteUtf8("42")?(Fault.Write);
    let pending = Pending(move writer);
    throw Fault.Stop;
}
int Main() {
    return match (Work()) { Ok => 1, Err(e) => match (e) { Fault.Stop => 42, Fault.Env(_) => 2, Fault.Path(_) => 3, Fault.Write(_) => 4 } };
}
```

**discard**

```csharp
import std.env;
import std.fs;
import std.path;

enum Fault { Env(env.EnvError), Path(path.PathError), Write(fs.WriteError), Stop }
unique mutable type Pending { fs.FileWriter Writer; }
void Finish(move Pending p) throws Fault {
    let Pending { Writer: writer } = move p;
    fs.Abort(move writer)?(Fault.Write);
}
void Work() throws Fault {
    let root = env.CurrentDirectory()?(Fault.Env);
    let file = path.Join(root, "artifact.txt")?(Fault.Path);
    var writer = fs.BeginWrite(file, fs.WriteMode.CreateNew)?(Fault.Write);
    writer.WriteUtf8("42")?(Fault.Write);
    let pending = Pending(move writer);
    Finish(move pending)?;
}
int Main() {
    return match (Work()) { Ok => 42, Err(_) => 1 };
}
```

**bare**

```csharp
import std.env;
import std.fs;
import std.path;

enum Fault { Env(env.EnvError), Path(path.PathError), Write(fs.WriteError), Stop }
unique mutable type Pending { fs.FileWriter Writer; }
void Finish(move Pending p) throws Fault {
    let Pending { Writer: writer } = move p;
    fs.Commit(move writer)?(Fault.Write);
}
void Work() throws Fault {
    let root = env.CurrentDirectory()?(Fault.Env);
    let file = path.Join(root, "artifact.txt")?(Fault.Path);
    var writer = fs.BeginWrite(file, fs.WriteMode.CreateNew)?(Fault.Write);
    writer.WriteUtf8("42")?(Fault.Write);
    let pending = Pending(move writer);

}
int Main() {
    return match (Work()) { Ok => 42, Err(_) => 1 };
}
```

**second**

```csharp
import std.env;
import std.fs;
import std.path;

enum Fault { Env(env.EnvError), Path(path.PathError), Write(fs.WriteError), Stop }
unique mutable type Pending { fs.FileWriter Writer; }
void Finish(move Pending p) throws Fault {
    let Pending { Writer: writer } = move p;
    fs.Commit(move writer)?(Fault.Write);
}
void Work() throws Fault {
    let root = env.CurrentDirectory()?(Fault.Env);
    let file = path.Join(root, "artifact.txt")?(Fault.Path);
    var writer = fs.BeginWrite(file, fs.WriteMode.CreateNew)?(Fault.Write);
    writer.WriteUtf8("42")?(Fault.Write);
    let pending = Pending(move writer);
    Finish(move pending)?;
    Finish(move pending)?;
}
int Main() {
    return match (Work()) { Ok => 42, Err(_) => 1 };
}
```

**baseline**

```csharp
import std.env;
import std.fs;
import std.path;

enum Fault { Env(env.EnvError), Path(path.PathError), Write(fs.WriteError), Stop }
unique type Pending { fs.FileWriter Writer; }
void Finish(move Pending p) throws Fault {
    let Pending { Writer: writer } = move p;
    fs.Commit(move writer)?(Fault.Write);
}
void Work() throws Fault {
    let root = env.CurrentDirectory()?(Fault.Env);
    let file = path.Join(root, "artifact.txt")?(Fault.Path);
    var writer = fs.BeginWrite(file, fs.WriteMode.CreateNew)?(Fault.Write);
    writer.WriteUtf8("42")?(Fault.Write);
    let pending = Pending(move writer);
    Finish(move pending)?;
}
int Main() {
    return match (Work()) { Ok => 42, Err(_) => 1 };
}
```

**baselineDrop**

```csharp
import std.env;
import std.fs;
import std.path;

enum Fault { Env(env.EnvError), Path(path.PathError), Write(fs.WriteError), Stop }
unique type Pending { fs.FileWriter Writer; }
void Finish(move Pending p) throws Fault {
    let Pending { Writer: writer } = move p;
    fs.Commit(move writer)?(Fault.Write);
}
void Work() throws Fault {
    let root = env.CurrentDirectory()?(Fault.Env);
    let file = path.Join(root, "artifact.txt")?(Fault.Path);
    var writer = fs.BeginWrite(file, fs.WriteMode.CreateNew)?(Fault.Write);
    writer.WriteUtf8("42")?(Fault.Write);
    let pending = Pending(move writer);
    throw Fault.Stop;
}
int Main() {
    return match (Work()) { Ok => 1, Err(e) => match (e) { Fault.Stop => 42, Fault.Env(_) => 2, Fault.Path(_) => 3, Fault.Write(_) => 4 } };
}
```

**recommit**

```csharp
import std.env;
import std.fs;
import std.path;

enum Fault { Env(env.EnvError), Path(path.PathError), Write(fs.WriteError), Stop }
unique type Pending { fs.FileWriter Writer; }
void Finish(move Pending p) throws Fault {
    let Pending { Writer: writer } = move p;
    fs.Commit(move writer)?(Fault.Write);
}
void Work() throws Fault {
    let root = env.CurrentDirectory()?(Fault.Env);
    let file = path.Join(root, "artifact.txt")?(Fault.Path);
    var writer = fs.BeginWrite(file, fs.WriteMode.CreateNew)?(Fault.Write);
    writer.WriteUtf8("42")?(Fault.Write);
    let pending = Pending(move writer);
    Finish(move pending)?;
    Finish(move pending)?;
}
int Main() {
    return match (Work()) { Ok => 42, Err(_) => 1 };
}
```

**mutableOwner**

```csharp
unique mutable type Resource { mut int Value; }
unique mutable type Envelope { Resource Item; }
int Main() {
    let r = Resource(42);
    let box = Envelope(move r);
    return box.Item.Value;
}
```

**frozen**

```csharp
unique type Resource { int Value; }
unique type Envelope { Resource Item; }
int Main() {
    let r = Resource(42);
    let box = Envelope(move r);
    return box.Item.Value;
}
```

**noUnique**

```csharp
unique mutable type Resource { mut int Value; }
mutable type Envelope { Resource Item; }
int Main() {
    let r = Resource(42);
    let box = Envelope(move r);
    return box.Item.Value;
}
```

</details>

## 7. 宿主语言对照

.NET SDK 11.0.101，net11.0。下例输出 `True 42`。两个变量指向同一对象，释放后仍可以观察 Closed。ReadOnlySpan 的只读访问没有冻结原数组。只把 Prefix 参数改成 `scoped ReadOnlySpan<int> values` 或改成返回局部 stackalloc 区间，两种变体均报 CS8352。

```cs
using System;
sealed class Lease : IDisposable {
    public bool Closed { get; private set; }
    public void Dispose() => Closed = true;
}
class Demo {
    static void Finish<T>(T item) where T : IDisposable {
        using (item) { }
    }
    static ReadOnlySpan<int> Prefix(ReadOnlySpan<int> values) => values[..2];
    static void Main() {
        var a = new Lease();
        var b = a;
        Finish(a);
        var data = new[] { 20, 21, 99 };
        var first = Prefix(data);
        data[1] = 22;
        Console.WriteLine($"{b.Closed} {first[0] + first[1]}");
    }
}
```

rustc 1.100.1，edition 2024。下例输出 `2 AB true`。借用在取走前最后一次使用，首次领取移动字符串并清空原槽。把打印的 size 改为 `view.len()` 则报 E0502，移交后再次读取 value 报 E0382。另测从函数返回局部 String 的引用，报 E0515。两个独立引用输入中择一返回且省略来源关系时，报 E0106。

```rust
struct Slot<T>(Option<T>);
impl<T> Slot<T> {
    fn get(&self) -> Option<&T> { self.0.as_ref() }
    fn take(&mut self) -> Option<T> { self.0.take() }
}
fn main() {
    let value = String::from("AB");
    let mut slot = Slot(Some(value));
    let view = slot.get().unwrap();
    let size = view.len();
    let owned = slot.take().unwrap();
    println!("{} {} {}", size, owned, slot.take().is_none());
}
```

本机 PATH 没有 Go 工具链。Go 仅核对[切片规范](https://go.dev/ref/spec#Representation_of_values)和 [Buffer.Bytes 的有效期](https://pkg.go.dev/bytes#Buffer.Bytes)，未计入运行测试。

[任务接口](../design/v0.7.0/tasks.md) · [资源清理](../design/v0.6.0/resources.md) · [文档索引](../README.md)
