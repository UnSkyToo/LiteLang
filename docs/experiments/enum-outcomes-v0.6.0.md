# 枚举、结果保存与独占资源的清理

**Windows x64，v0.6.0@5593cf4 实测。** 只测已经能执行的表示与旧版拒绝的边界。下文的 Result 和 OwnedOption 是在测试文件中声明的普通枚举，没有任何语言特权。[独占枚举与消费式匹配](../design/v0.7.0/owned-enums.md)仍属设计讨论。

## 1. 如何核对

正式开发包提供 lite.exe 和 native.exe，样例包提供 checker.exe。每个输入单独写为 main.lite，UTF-8 无 BOM，LF，含末尾换行。每个入口使用独立构建目录。对共同通过的输入，在另一个空目录运行当次构建输出，只给运行产物设置 `LITE_TEST_LIST=1`。核对退出码、两个标准流以及目录中留下的文件和原始字节。

```powershell
checker.exe main.lite --no-gc
lite.exe check main.lite --no-gc --json
native.exe build main.lite --no-gc --test-runtime --profile release --debug none --linker lld --no-cache --json --json-version 2
lite.exe build main.lite --no-gc --test-runtime --profile release --debug none --linker lld --no-cache --json --json-version 2
```

40 份不同输入，各检查两次。共同通过 16 份，共同拒绝 24 份。32 次原生运行均返回 42，标准输出为空，测试分配器最终报告 `live=0`。检查器对部分错误的次序、数量与错误码有差异。不能用相同的接受与拒绝结论替代诊断一致性。

## 2. 调用出口与可保存的枚举

**stored**

```csharp
mutable type Counter { mut int Value; }
enum Fault { Bad(int) }
enum Result<T, E> { Ok(T), Err(E) }
int Read(int n, mut Counter count) throws Fault {
    count.Value += 1;
    if (n < 0) { throw Fault.Bad(0 - n); }
    return n;
}
Result<int, Fault> Save(int n, mut Counter count) {
    return match (Read(n, mut count)) {
        Ok(x) => Result<int, Fault>.Ok(x),
        Err(e) => Result<int, Fault>.Err(e)
    };
}
int Resume(Result<int, Fault> saved) throws Fault {
    match (saved) {
        Result<int, Fault>.Ok(x) => { return x; }
        Result<int, Fault>.Err(e) => { throw e; }
    }
}
int Main() {
    var count = Counter(0);
    let replies = [Save(20, mut count), Save(-22, mut count)];
    var total = 0;
    foreach (let reply in replies) {
        match (Resume(reply)) {
            Ok(n) => { total += n; }
            Err(e) => { match (e) { Fault.Bad(n) => { total += n; } } }
        }
    }
    if (count.Value != 2) { return 1; }
    return total;
}
```

Read 执行两次，分别得到 20 和携带 22 的错误。Save 只调用一次对应的 Read，列表保存两条结果。Resume 重新进入可传播的函数出口，不重做读取。两端都得到 42。直接匹配可失败调用时使用 Ok 和 Err。匹配已保存枚举时要限定枚举类型。

**savedErr**

```csharp
enum Fault { Broken }
enum Result<T, E> { Ok(T), Err(E) }
int Read() throws Fault { throw Fault.Broken; }
Result<int, Fault> Capture() {
    return match (Read()) {
        Ok(n) => Result<int, Fault>.Ok(n),
        Err(e) => Result<int, Fault>.Err(e)
    };
}
int Main() {
    Capture();
    return 42;
}
```

Capture 确实取得 Broken，Main 却可以直接忽略返回的普通枚举并正常返回 42。usethrow 直接忽略可失败调用时则被拒绝。把错误保存为值后，应重新评审调用方的处理责任。

## 3. 独占成功值和错误退出

**success**

```csharp
enum Fault { Missing, Stop }
ListBuilder<int> Open(bool found) throws Fault {
    if (!found) { throw Fault.Missing; }
    var b = ListBuilder<int>();
    b.Add(20);
    return move b;
}
int Check(bool stop) throws Fault {
    if (stop) { throw Fault.Stop; }
    return 0;
}
int Read(bool found, bool stop) throws Fault {
    match (Open(found)) {
        Ok(b) => {
            Check(stop)?;
            let xs = List<int>.From(move b);
            return xs[0];
        }
        Err(e) => { throw e; }
    }
}
int Main() {
    var total = 0;
    foreach (let mode in [0, 1, 2]) {
        match (Read(mode != 0, mode == 1)) {
            Ok(n) => { total += n; }
            Err(e) => {
                match (e) {
                    Fault.Missing => { total += 2; }
                    Fault.Stop => { total += 20; }
                }
            }
        }
    }
    return total;
}
```

Open 失败、成功后 Check 提前传播、正常移交给列表三条路径合计返回 42。success、propagate、ignore、ignoredErr 四种写法，两端每次均为列表 copies=0、retains=0、releases=3，分配 calls=6。计数包含循环输入列表。忽略成功值也没有泄漏。已有的 `Ok(b)` 绑定可以接管独占成功结果，`Ok(move b)` 并非已有语法。这个能力与独占枚举存储分开验证。

**file**

```csharp
import std.env;
import std.fs;
import std.path;
enum Fault { Env(env.EnvError), Path(path.PathError), Write(fs.WriteError), Stop }

fs.FileWriter Open() throws Fault {
    let root = env.CurrentDirectory()?(Fault.Env);
    let file = path.Join(root, "artifact.txt")?(Fault.Path);
    var w = fs.BeginWrite(file, fs.WriteMode.CreateNew)?(Fault.Write);
    w.WriteUtf8("42")?(Fault.Write);
    return move w;
}
void Check(bool stop) throws Fault {
    if (stop) { throw Fault.Stop; }
}
void Publish() throws Fault {
    match (Open()) {
        Ok(w) => {
            Check(false)?;
            fs.Commit(move w)?(Fault.Write);
        }
        Err(e) => { throw e; }
    }
}
int Main() {
    return match (Publish()) { Ok => 42, Err(_) => 1 };
}
```

| 输入 | 实际结果 |
| --- | --- |
| file | 两端各留下 artifact.txt，内容为十六进制 34 32，无其他文件 |
| fileStop | 成功取得写入器后由 Check 传播 Stop，两端工作目录均为空 |
| fileDrop | `Ok(_)` 直接忽略写入器，两端工作目录均为空 |
| fileTwice | 两端都拒绝重复提交，E0205 |

这些例子没有模拟磁盘故障或并发提交。自动清理未提交写入器不会替调用方发布文件。

## 4. 发送场景的手写对照

**retry**

```csharp
mutable type Counter { mut int Delivered; mut int Returned; }
enum State { Sent, Full, Closed }
unique type Parcel { ListBuilder<int> Items; }
int Attempt(move Parcel parcel, State state, mut Counter audit) {
    match (state) {
        State.Sent => { audit.Delivered += 1; return 0; }
        State.Full => {
            audit.Returned += 1;
            return Attempt(move parcel, State.Sent, mut audit);
        }
        State.Closed => { audit.Returned += 1; return parcel.Items[0]; }
    }
}
int Main() {
    var audit = Counter(0, 0);
    var sum = 0;
    foreach (let mode in [State.Full, State.Closed]) {
        var b = ListBuilder<int>();
        b.Add(42);
        let p = Parcel(move b);
        sum += Attempt(move p, mode, mut audit);
    }
    if (audit.Delivered != 1 || audit.Returned != 2) { return 1; }
    return sum;
}
```

状态为 Full 时，把已经接管的同一个 Parcel 移交给一次新的处理，第二次为 Sent。另一个 Parcel 走 Closed。程序核对一次交付、两次未接纳，取得 42。两端列表 copies=0、retains=0、releases=3，其中含遍历用列表。moved 另测消费式解构与提前失败。这些对照只有串行状态与具体独占记录，尚未实现直接携带资源的枚举，也没有启动发送线程。

## 5. 其余输入和反例

| 输入 | 旧版观察 |
| --- | --- |
| immediate、narrow | None、正常消息、错误和通道状态能分别表达。Item(None) 保留消息身份 |
| bareOption | 自定义普通 OwnedOption 可以装 int，名称本身不改变所有权 |
| usevalue、useStored | 普通枚举结果的丢弃或未使用绑定通过 |
| raw、move、optTry | E0005 和派生 E0107，未接受变量后直接 ?、移动匹配头、以 ? 提取可选值 |
| implicit、usethrow | E0801，不能隐式保存或忽略可失败调用。implicit 在 checker 另有 E0104 |
| tryCall、returnTry、wrappedFail | E0802，向普通枚举返回函数加 ? 不能传播，后两例 checker 另有 E0104 |
| missing、missingState | E0701，少列一项 |
| wild、bare | E0701、E0702，禁止兜底，普通枚举不能直接套用调用结果模式。wild 在 checker 还报 E0103 |
| receipt | E0206，移交实参缺少明确模式。moved 先局部绑定再显式 move |
| ownedOk、unique | E0005 等解析与恢复错误，分别检查不合法的模式绑定和未实现的新声明 |
| twice、fileTwice | E0205，移交后再次访问或提交 |
| payload | 直接让普通枚举保存构建器，checker 报 E0104，种子报 E0203 |
| opt、ownedNone、storedVoid | E1001，普通类型实参限制不因空分支或 void 放宽 |
| resultRes、ownedError | 普通 Result 的成功或错误槽保存独占资源均报 E1001，checker 还报 E0206 |
| errtype | 直接将独占记录用作 throws 错误类型报 E0802，checker 另报 E0203 |

<details>
<summary>其余独立输入</summary>

**immediate**

```csharp
enum Fault { Closed }
int? Poll(int mode) throws Fault {
    if (mode == 0) { return Some(20); }
    if (mode == 1) { return None; }
    throw Fault.Closed;
}
int Read(int mode) throws Fault {
    let message = Poll(mode)?;
    return message ?? 2;
}
int Main() {
    var total = 0;
    foreach (let mode in [0, 1, 2]) {
        match (Read(mode)) {
            Ok(n) => { total += n; }
            Err(_) => { total += 20; }
        }
    }
    return total;
}
```

**unique**

```csharp
unique enum Reply { Sent, Full(ListBuilder<int>) }
int Main() { return 42; }
```

**opt**

```csharp
int Main() {
    let slot: Option<ListBuilder<int>> = None;
    return 42;
}
```

**errtype**

```csharp
unique type Returned { ListBuilder<int> Items; }
void Send(move Returned packet) throws Returned { throw packet; }
int Main() { return 42; }
```

**optTry**

```csharp
int First(int? item) { return item?; }
int Main() { return 42; }
```

**moved**

```csharp
enum Fault { Stop }
unique type Parcel { ListBuilder<int> Items; }
enum Delivery { Sent, Full, Closed }
int Handle(move Parcel value, Delivery result) throws Fault {
    match (result) {
        Delivery.Sent => { return 0; }
        Delivery.Full => {
            let Parcel { Items: items } = move value;
            let xs = List<int>.From(move items);
            return xs[0];
        }
        Delivery.Closed => { throw Fault.Stop; }
    }
}
int Run(Delivery result) throws Fault {
    var b = ListBuilder<int>();
    b.Add(20);
    let p = Parcel(move b);
    return Handle(move p, result)?;
}
int Main() {
    var n = 0;
    foreach (let status in [Delivery.Sent, Delivery.Full, Delivery.Closed]) {
        match (Run(status)) {
            Ok(value) => { n += value; }
            Err(_) => { n += 22; }
        }
    }
    return n;
}
```

**narrow**

```csharp
enum Poll<T> { Item(T), Empty, Closed }
int Main() {
    let state = Poll<Option<int>>.Item(None);
    return match (state) {
        Poll<Option<int>>.Item(x) => x ?? 42,
        Poll<Option<int>>.Empty => 1,
        Poll<Option<int>>.Closed => 2
    };
}
```

**bareOption**

```csharp
enum OwnedOption<T> { Some(T), None }
int Main() {
    let x = OwnedOption<int>.Some(42);
    return match (x) {
        OwnedOption<int>.Some(n) => n,
        OwnedOption<int>.None => 1
    };
}
```

**resultRes**

```csharp
enum Result<T, E> { Ok(T), Err(E) }
enum Fault { Stop }
int Main() {
    var b = ListBuilder<int>();
    let r = Result<ListBuilder<int>, Fault>.Ok(move b);
    return 42;
}
```

**ownedNone**

```csharp
enum OwnedOption<T> { Some(T), None }
int Main() {
    let x = OwnedOption<ListBuilder<int>>.None;
    return match (x) {
        OwnedOption<ListBuilder<int>>.Some(n) => n.Count,
        OwnedOption<ListBuilder<int>>.None => 1
    };
}
```

**wrappedFail**

```csharp
enum Fault { Gone }
enum Result<T, E> { Ok(T), Err(E) }
Result<int, Fault> Save() { return Result<int, Fault>.Err(Fault.Gone); }
int Run() throws Fault { return Save()?; }
int Main() { return 42; }
```

**useStored**

```csharp
enum Fault { Gone }
enum Result<T, E> { Ok(T), Err(E) }
Result<int, Fault> Save() { return Result<int, Fault>.Err(Fault.Gone); }
int Main() {
    let unused = Save();
    return 42;
}
```

**storedVoid**

```csharp
enum Fault { Gone }
enum Result<T, E> { Ok(T), Err(E) }
int Main() {
    let unused = Result<void, Fault>.Err(Fault.Gone);
    return 42;
}
```

**ownedError**

```csharp
enum Result<T, E> { Ok(T), Err(E) }
int Main() {
    var b = ListBuilder<int>();
    let x = Result<int, ListBuilder<int>>.Err(move b);
    return 42;
}
```

</details>

<details>
<summary>从上述输入分别生成其余 21 个变体</summary>

每条差异独立应用到其标明的原始输入。保留未列出的行和末尾 LF。

```diff
--- moved
+++ receipt
@@ -18,2 +18,1 @@
-    let p = Parcel(move b);
-    return Handle(move p, result)?;
+    return Handle(Parcel(move b), result)?;
--- success
+++ propagate
@@ -13,8 +13,4 @@
-    match (Open(found)) {
-        Ok(b) => {
-            Check(stop)?;
-            let xs = List<int>.From(move b);
-            return xs[0];
-        }
-        Err(e) => { throw e; }
-    }
+    let b = Open(found)?;
+    Check(stop)?;
+    let xs = List<int>.From(move b);
+    return xs[0];
--- success
+++ ignore
@@ -14,5 +14,1 @@
-        Ok(b) => {
-            Check(stop)?;
-            let xs = List<int>.From(move b);
-            return xs[0];
-        }
+        Ok(_) => { Check(stop)?; return 20; }
--- stored
+++ raw
@@ -16,4 +16,1 @@
-    match (saved) {
-        Result<int, Fault>.Ok(x) => { return x; }
-        Result<int, Fault>.Err(e) => { throw e; }
-    }
+    return saved?;
--- stored
+++ implicit
@@ -10,4 +10,1 @@
-    return match (Read(n, mut count)) {
-        Ok(x) => Result<int, Fault>.Ok(x),
-        Err(e) => Result<int, Fault>.Err(e)
-    };
+    return Read(n, mut count);
--- stored
+++ missing
@@ -18,1 +17,0 @@
-        Result<int, Fault>.Err(e) => { throw e; }
--- stored
+++ wild
@@ -18,1 +18,1 @@
-        Result<int, Fault>.Err(e) => { throw e; }
+        _ => { return 0; }
--- stored
+++ bare
@@ -17,2 +17,2 @@
-        Result<int, Fault>.Ok(x) => { return x; }
-        Result<int, Fault>.Err(e) => { throw e; }
+        Ok(x) => { return x; }
+        Err(e) => { throw e; }
--- stored
+++ usethrow
@@ -22,0 +23,1 @@
+    Read(42, mut count);
--- stored
+++ usevalue
@@ -22,0 +23,2 @@
+    Save(42, mut count);
+    count.Value = 0;
--- unique
+++ payload
@@ -1,1 +1,1 @@
-unique enum Reply { Sent, Full(ListBuilder<int>) }
+enum Reply { Sent, Full(ListBuilder<int>) }
--- stored
+++ move
@@ -16,1 +16,1 @@
-    match (saved) {
+    match (move saved) {
--- success
+++ twice
@@ -17,1 +17,1 @@
-            return xs[0];
+            return xs[0] + b.Count;
--- stored
+++ tryCall
@@ -31,0 +32,1 @@
+    let direct = Save(42, mut count)?;
--- success
+++ ownedOk
@@ -14,1 +14,1 @@
-        Ok(b) => {
+        Ok(move b) => {
--- success
+++ ignoredErr
@@ -19,1 +19,1 @@
-        Err(e) => { throw e; }
+        Err(_) => { return 2; }
--- file
+++ fileStop
@@ -19,8 +19,8 @@
-            Check(false)?;
-            fs.Commit(move w)?(Fault.Write);
-        }
-        Err(e) => { throw e; }
-    }
-}
-int Main() {
-    return match (Publish()) { Ok => 42, Err(_) => 1 };
+            Check(true)?;
+            fs.Commit(move w)?(Fault.Write);
+        }
+        Err(e) => { throw e; }
+    }
+}
+int Main() {
+    return match (Publish()) { Ok => 1, Err(e) => match (e) { Fault.Stop => 42, Fault.Env(_) => 2, Fault.Path(_) => 3, Fault.Write(_) => 4 } };
--- file
+++ fileDrop
@@ -18,4 +18,1 @@
-        Ok(w) => {
-            Check(false)?;
-            fs.Commit(move w)?(Fault.Write);
-        }
+        Ok(_) => {}
--- file
+++ fileTwice
@@ -20,0 +21,1 @@
+            fs.Commit(move w)?(Fault.Write);
--- narrow
+++ missingState
@@ -7,1 +6,0 @@
-        Poll<Option<int>>.Closed => 2
--- stored
+++ returnTry
@@ -16,4 +16,2 @@
-    match (saved) {
-        Result<int, Fault>.Ok(x) => { return x; }
-        Result<int, Fault>.Err(e) => { throw e; }
-    }
+    var counter = Counter(0);
+    return Save(20, mut counter)?;
```

</details>

## 6. 宿主语言对照

.NET SDK 11.0.101，net11.0，Roslyn 使用 latest。以下 C# 程序输出 `20 22 True`。通过 copy 中匹配到的 Packet 调用 Dispose，原联合值和原对象仍可观察该状态。删除 Sent 一臂出现 CS8509，默认仍可编译。见 [C# 联合类型](https://learn.microsoft.com/en-us/dotnet/csharp/language-reference/builtin-types/union)。

```cs
using System;
sealed class Sent { }
sealed class Packet : IDisposable {
    public bool Closed { get; private set; }
    public void Dispose() => Closed = true;
}
union Reply(Sent, Packet);
class Demo {
    static int Inspect(Reply reply) => reply switch {
        Sent => 0,
        Packet p => p.Closed ? 22 : 20,
        null => -1
    };
    static void Main() {
        var original = new Packet();
        Reply reply = original;
        var copy = reply;
        int before = Inspect(reply);
        if (copy is Packet p) p.Dispose();
        Console.WriteLine($"{before} {Inspect(reply)} {original.Closed}");
    }
}
```

rustc 1.100.1，edition 2024。同步队列满时从 Full 中取回第二条消息。一次成功，一次在已取得载荷的分支中提前失败，再次取出为空。程序输出 `22 Ok(20) Err("stop") Ok(0) 2`，共清理两个 Packet。再次使用已发送的 second，或整体传走 slot 后再取，均报 E0382。删除 None 一臂报 E0004。见 [TrySendError](https://doc.rust-lang.org/std/sync/mpsc/enum.TrySendError.html) 与 [Option::take](https://doc.rust-lang.org/std/option/enum.Option.html#method.take)。

```rust
use std::{cell::Cell, rc::Rc, sync::mpsc::{sync_channel, TrySendError}};
struct Packet { drops: Rc<Cell<u32>>, value: i32 }
impl Drop for Packet {
    fn drop(&mut self) { self.drops.set(self.drops.get() + 1); }
}
fn check(ok: bool) -> Result<(), &'static str> {
    if ok { Ok(()) } else { Err("stop") }
}
fn finish(slot: Option<Packet>, ok: bool) -> Result<i32, &'static str> {
    match slot {
        Some(p) => { check(ok)?; Ok(p.value) }
        None => Ok(0),
    }
}
fn main() {
    let drops = Rc::new(Cell::new(0));
    let packet = |v| Packet { drops: drops.clone(), value: v };
    let (tx, rx) = sync_channel(1);
    tx.try_send(packet(20)).unwrap();
    let second = packet(22);
    let mut slot = match tx.try_send(second) {
        Err(TrySendError::Full(p)) => Some(p),
        _ => unreachable!(),
    };
    let peek = slot.as_ref().unwrap().value;
    let first = finish(Some(rx.recv().unwrap()), true);
    let stopped = finish(slot.take(), false);
    let empty = finish(slot.take(), true);
    println!("{peek} {first:?} {stopped:?} {empty:?} {}", drops.get());
}
```

本机 PATH 未发现 Go 工具链。Go 部分依据[接收操作规范](https://go.dev/ref/spec#Receive_operator)和 [io.Reader 契约](https://pkg.go.dev/io#Reader)，未计入运行测试。

[任务实验](task-contracts-v0.6.0.md) · [资源实验](resource-owners-v0.6.0.md) · [文档索引](../README.md)
