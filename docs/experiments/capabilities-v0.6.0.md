# 接口、内建能力和使用权限的对照

**Windows x64，v0.6.0@5593cf4 实测。** 旧版已支持的内建泛型约束包括 Key 和 Equatable。下面的 Copy、Move、Drop、Send、Sync 和 MustUse 均为用户起的普通名称，没有[能力系统讨论稿](../design/v0.7.0/capabilities.md)中的新增语义。

## 1. 复现

从正式开发包取 lite.exe 和 native.exe，从样例包取 checker.exe。每份输入在自己的目录写入 main.lite，UTF-8 无 BOM、LF、含末尾换行。含 import marker 的 5 份输入还要加入下文的 marker.lite。两个编译入口分别使用空目录。只对双方通过的输入做构建，把 `LITE_TEST_LIST=1` 传给产物，在独立空目录运行。查询事实取自 checker 的 Call 和 Instance 事件，坐标为原始 UTF-8 半开字节区间。

```powershell
checker.exe main.lite --no-gc
lite.exe check main.lite --no-gc --json
native.exe build main.lite --no-gc --test-runtime --profile release --debug none --linker lld --no-cache --json --json-version 2
lite.exe build main.lite --no-gc --test-runtime --profile release --debug none --linker lld --no-cache --json --json-version 2
```

52 组输入，共同通过 27 组，共同拒绝 25 组。54 次原生执行均返回 42，测试运行库退出时均为 `live=0`。只有 userDropCall 打印一行 method。记录的是现有行为，不能据此声称任何类型已经通过线程安全检查。

## 2. 合并约束也要保留全部声明

**conditional**

```csharp
interface Read { int Value(); }
key type N : Read { int Number; pub int Value() { return this.Number; } }
int Select<T>(T left, T right) where T : Key, Read {
    if (left == right) { return left.Value(); }
    return 0;
}
int Main() { return Select(N(42), N(42)); }
```

条件同时包括内建 Key 和用户接口 Read。Key 提供相等性依据，Read 提供 Value 方法。交换两项的顺序（reordered）仍通过，去掉类型上的 key（noKey）报 E1501。标注约束本身不会使类型自动满足它。

**two**

```csharp
interface Measure { int Score(); }
interface Inspect { int Score(); }

unique type Page : Measure, Inspect {
    int Value;
    pub int Score() { return this.Value; }
}

int Read<borrow T>(T item) where T : Measure, Inspect {
    return item.Score();
}

int Main() {
    let page = Page(21);
    return Read(page) + Read(page);
}
```

two 和 reverse 仅交换 where 中的接口顺序。两者对 [237,249) 的 `item.Score()` 都保留 [24,29) 和 [59,64) 两个契约位置。Page 的具体 Score 方法实例只有一个，声明在 [136,141)。保留两个接口来源和避免重复实例化可以同时成立。

### 同名接口来自不同模块

以下是 marker.lite 的完整内容，在 imported、localOnly、localReq、both 和 alias 中使用。

```lite
pub interface Send { int Read(); }
```

**imported**

```csharp
import marker as cap;
interface Send { int Read(); }
type Token : cap.Send {
    int Value;
    pub int Read() { return this.Value; }
}
int Use<T>(T x) where T : cap.Send { return x.Read(); }
int Main() { return Use(Token(42)); }
```

imported 与 alias 的 Read 契约都指向 marker.lite 的 [25,29)。localOnly 和 localReq 都缺少所需的声明身份，报 E1502。both 同时实现并要求两个接口，保留 main.lite 的 [43,47) 和 marker.lite 的 [25,29)。即使程序自己把模块取名为 cap，`cap.Send` 也只代表解析到的用户声明。

## 3. 接口、参数类别与这一次访问分别验证

**write**

```csharp
interface Sink<T> { mut void Put(T value); }
unique mutable type Counter : Sink<int> {
    mut int Total;
    pub mut void Put(int value) { this.Total += value; }
}
void Report<T, borrow S>(mut S sink, T item) where S : Sink<T> {
    sink.Put(item);
}
int Main() {
    var counter = Counter(20);
    Report(mut counter, 22);
    return counter.Total;
}
```

将调用者的 var 改成 let（readOnly），两端都报 E0201。改成传入字符串（typed），两端都报 E1502。独立 checker 的主位置同为 [311,318)，原因分别是 `write_permission` 和 `interface_argument_mismatch`。前者要复核写授权，后者要核对接口实参。把函数自身的接收者改成只读（readReceiver）则报 E0202。

**borrowInt**

```csharp
int First<borrow T>(T value) {
    let local = value;
    return 42;
}
int Main() { return First(42); }
```

只传入 int 也不能在借用泛型正文里复制成独立绑定，报 E1503。将泛型参数改成普通 T（valueInt）通过。给借用形参加上名为 Copy 的普通接口仍然不能复制（ambiguousMove）。

## 4. 可复制值与清理成本

**listRead**

```csharp
int Sum(List<int> items) { return items[0] + items[1]; }
int Main() {
    let items = [20, 22];
    return Sum(items);
}
```

**list**

```csharp
T Keep<T>(T value) { return value; }
int Main() {
    let items = [20, 22];
    let saved = Keep(items);
    return saved[0] + saved[1];
}
```

| 例子 | 元素 copies | 列表 retains | 列表 releases | 分配及扩容 calls |
| --- | ---: | ---: | ---: | ---: |
| listRead | 0 | 0 | 1 | 2 |
| list | 0 | 1 | 2 | 2 |
| moved | 0 | 0 | 0 | 0 |

两端计数一致。list 的普通值结果需要独立持有同一份不可变存储。moved 的独占 Token 只含整数，不能隐式复制，样例也未触发测试分配器。测试计数只覆盖相关运行库行为，不证明任意复制都是零成本，也不能用零分配证明没有运行任何清理指令。

**dropMethod**

```csharp
interface Drop { void Drop(); }
unique type Pending : Drop {
    int Value;
    pub void Drop() { print("method"); }
}
int Main() {
    let p = Pending(42);
    return p.Value;
}
```

自定义 Drop 方法没有在作用域结束时被调用。userDropCall 明确调用一次，才有一行 method。它没有获得自动清理钩子或移交语义。

**userCopy**

```csharp
interface Copy { int Read(); }
unique type Token : Copy {
    int Value;
    pub int Read() { return this.Value; }
}
int Score<borrow T>(T x) where T : Copy { return x.Read(); }
int Main() {
    let t = Token(42);
    return Score(t);
}
```

同一程序把 Copy 换为 Move、Drop、Send、Sync、MustUse 均通过。userCopyAgain 尝试复制已实现用户 Copy 的独占值，仍报 E0203。marked 丢弃返回值仍成功。普通名称既不能授予资源权限，也不能让返回值承担新的处理义务。

## 5. 全部反例与对照

| 用例 | 旧版结论 |
| --- | --- |
| two、reverse、shape、one | 前两例通过。后两例即使存在同签名方法，仍因缺少显式实现报 E1502。shape 的 checker 给两条，种子给四条 |
| unbound、boundUnused、own | 前两例缺少正文约束报 E1502，未调用也要检查。own 把借用形参改为值形参，两次使用独占类型均报 E1001 |
| key、nonKey、eq、eqBorrow、hidden | Key 可以满足 Equatable。普通记录可比较但未标 key 不能满足 Key。加入列表字段失去结构比较能力。nonKey 和 hidden 报 E1501 |
| needKey、realKey | 仅有 Equatable 无法建立 Dictionary，E1501。改用 Key 通过 |
| reader、explicit | 仅凭接口实现和返回目标无法推导，E1002。写全泛型实参通过 |
| conflict | 两份接口对同名方法的结果要求不同，未调用也报 E1502 |
| moved、again、copyUnique | 一次显式移交通过，移交后再用报 E0205，直接复制报 E0203 |
| discard、throw、needs | 普通枚举返回值可直接忽略，可失败调用报 E0801。旧版不认识候选 must_use 声明，E0005 |
| fake、fakeKey | 无声明的 Send 在 checker 报 E0103，种子报 E1502。现有预定义的 Key 已有固定身份，用户同名例的首个错误均为 E0101，后续诊断不同 |

<details>
<summary>其余独立的 main.lite 输入</summary>

**key**

```csharp
bool Same<T>(T left, T right) where T : Equatable {
    return left == right;
}
bool Compare<K>(K a, K b) where K : Key {
    return Same(a, b);
}
key type NameId { int Index; }
int Main() {
    if (Compare(NameId(7), NameId(7))) { return 42; }
    return 1;
}
```

**needKey**

```csharp
int Read<K>(K key) where K : Equatable {
    let table = Dictionary<K, int>();
    return table.TryGet(key) ?? 42;
}
int Main() { return Read(7); }
```

**discard**

```csharp
enum Report { Success(int), Failure }
Report Run() { return Report.Failure; }
int Main() { Run(); return 42; }
```

**throw**

```csharp
enum Fault { Stop }
int Run() throws Fault { throw Fault.Stop; }
int Main() { Run(); return 42; }
```

**moved**

```csharp
unique type Token { int Value; }
int Read(move Token item) { return item.Value; }
int Main() {
    let t = Token(42);
    return Read(move t);
}
```

**reader**

```csharp
interface Reader<T> { T Read(); }
type Number : Reader<int> { pub int Read() { return 42; } }
T Get<borrow R, T>(R r) where R : Reader<T> { return r.Read(); }
int Main() { let result: int = Get(Number()); return result; }
```

**userMove**

```csharp
interface Move { int Read(); }
unique type Token : Move {
    int Value;
    pub int Read() { return this.Value; }
}
int Score<borrow T>(T x) where T : Move { return x.Read(); }
int Main() {
    let t = Token(42);
    return Score(t);
}
```

**userDrop**

```csharp
interface Drop { int Read(); }
unique type Token : Drop {
    int Value;
    pub int Read() { return this.Value; }
}
int Score<borrow T>(T x) where T : Drop { return x.Read(); }
int Main() {
    let t = Token(42);
    return Score(t);
}
```

**userSend**

```csharp
interface Send { int Read(); }
unique type Token : Send {
    int Value;
    pub int Read() { return this.Value; }
}
int Score<borrow T>(T x) where T : Send { return x.Read(); }
int Main() {
    let t = Token(42);
    return Score(t);
}
```

**userSync**

```csharp
interface Sync { int Read(); }
unique type Token : Sync {
    int Value;
    pub int Read() { return this.Value; }
}
int Score<borrow T>(T x) where T : Sync { return x.Read(); }
int Main() {
    let t = Token(42);
    return Score(t);
}
```

**userMustUse**

```csharp
interface MustUse { int Read(); }
unique type Token : MustUse {
    int Value;
    pub int Read() { return this.Value; }
}
int Score<borrow T>(T x) where T : MustUse { return x.Read(); }
int Main() {
    let t = Token(42);
    return Score(t);
}
```

**fake**

```csharp
int F<T>(T a) where T : Send { return 42; }
int Main() { return F(1); }
```

**conflict**

```csharp
interface Source { int Read(); }
interface Decoder { string Read(); }
void Print<borrow T>(T x) where T : Source, Decoder { }
int Main() { return 42; }
```

**ambiguousMove**

```csharp
interface Copy { int Read(); }
int F<borrow T>(T x) where T : Copy {
    let y = x;
    return y.Read();
}
int Main() { return 42; }
```

</details>

<details>
<summary>从原始输入各自派生的 29 份变体</summary>

每条差异独立应用于指定原始输入。保留其他行和末尾 LF。

```diff
--- two
+++ reverse
@@ -9,1 +9,1 @@
-int Read<borrow T>(T item) where T : Measure, Inspect {
+int Read<borrow T>(T item) where T : Inspect, Measure {
--- two
+++ shape
@@ -4,1 +4,1 @@
-unique type Page : Measure, Inspect {
+unique type Page {
--- two
+++ one
@@ -4,1 +4,1 @@
-unique type Page : Measure, Inspect {
+unique type Page : Measure {
--- two
+++ unbound
@@ -9,1 +9,1 @@
-int Read<borrow T>(T item) where T : Measure, Inspect {
+int Read<borrow T>(T item) {
--- two
+++ own
@@ -9,1 +9,1 @@
-int Read<borrow T>(T item) where T : Measure, Inspect {
+int Read<T>(T item) where T : Measure, Inspect {
--- two
+++ boundUnused
@@ -9,7 +9,7 @@
-int Read<borrow T>(T item) where T : Measure, Inspect {
-    return item.Score();
-}
-
-int Main() {
-    let page = Page(21);
-    return Read(page) + Read(page);
+int Read<borrow T>(T item) {
+    return item.Score();
+}
+
+int Main() {
+    let page = Page(21);
+    return 42;
--- write
+++ readOnly
@@ -10,1 +10,1 @@
-    var counter = Counter(20);
+    let counter = Counter(20);
--- write
+++ typed
@@ -11,1 +11,1 @@
-    Report(mut counter, 22);
+    Report(mut counter, "22");
--- write
+++ readReceiver
@@ -6,6 +6,6 @@
-void Report<T, borrow S>(mut S sink, T item) where S : Sink<T> {
-    sink.Put(item);
-}
-int Main() {
-    var counter = Counter(20);
-    Report(mut counter, 22);
+void Report<T, borrow S>(S sink, T item) where S : Sink<T> {
+    sink.Put(item);
+}
+int Main() {
+    var counter = Counter(20);
+    Report(counter, 22);
--- borrowInt
+++ valueInt
@@ -1,1 +1,1 @@
-int First<borrow T>(T value) {
+int First<T>(T value) {
--- key
+++ nonKey
@@ -7,1 +7,1 @@
-key type NameId { int Index; }
+type NameId { int Index; }
--- key
+++ eq
@@ -4,4 +4,4 @@
-bool Compare<K>(K a, K b) where K : Key {
-    return Same(a, b);
-}
-key type NameId { int Index; }
+bool Compare<K>(K a, K b) where K : Equatable {
+    return Same(a, b);
+}
+type NameId { int Index; }
--- needKey
+++ realKey
@@ -1,1 +1,1 @@
-int Read<K>(K key) where K : Equatable {
+int Read<K>(K key) where K : Key {
--- key
+++ hidden
@@ -4,6 +4,6 @@
-bool Compare<K>(K a, K b) where K : Key {
-    return Same(a, b);
-}
-key type NameId { int Index; }
-int Main() {
-    if (Compare(NameId(7), NameId(7))) { return 42; }
+bool Compare<K>(K a, K b) where K : Equatable {
+    return Same(a, b);
+}
+type NameId { int Index; List<int> Private; }
+int Main() {
+    if (Compare(NameId(7, [0]), NameId(7, [0]))) { return 42; }
--- discard
+++ needs
@@ -1,1 +1,1 @@
-enum Report { Success(int), Failure }
+must_use enum Report { Success(int), Failure }
--- moved
+++ again
@@ -5,1 +5,2 @@
-    return Read(move t);
+    let n = Read(move t);
+    return n + t.Value;
--- moved
+++ copyUnique
@@ -5,1 +5,2 @@
-    return Read(move t);
+    let again = t;
+    return Read(move again);
--- reader
+++ explicit
@@ -4,1 +4,1 @@
-int Main() { let result: int = Get(Number()); return result; }
+int Main() { let result: int = Get<Number, int>(Number()); return result; }
--- userCopy
+++ userCopyAgain
@@ -9,1 +9,2 @@
-    return Score(t);
+    let copy = t;
+    return Score(copy);
--- dropMethod
+++ userDropCall
@@ -7,0 +8,1 @@
+    p.Drop();
--- userMustUse
+++ marked
@@ -9,1 +9,2 @@
-    return Score(t);
+    Score(t);
+    return 42;
--- key
+++ eqBorrow
@@ -1,7 +1,7 @@
-bool Same<T>(T left, T right) where T : Equatable {
-    return left == right;
-}
-bool Compare<K>(K a, K b) where K : Key {
-    return Same(a, b);
-}
-key type NameId { int Index; }
+bool Same<borrow T>(T left, T right) where T : Equatable {
+    return left == right;
+}
+bool Compare<K>(K a, K b) where K : Equatable {
+    return Same(a, b);
+}
+type NameId { int Index; }
--- userCopy
+++ fakeKey
@@ -1,6 +1,6 @@
-interface Copy { int Read(); }
-unique type Token : Copy {
-    int Value;
-    pub int Read() { return this.Value; }
-}
-int Score<borrow T>(T x) where T : Copy { return x.Read(); }
+interface Key { int Read(); }
+unique type Token : Key {
+    int Value;
+    pub int Read() { return this.Value; }
+}
+int Score<borrow T>(T x) where T : Key { return x.Read(); }
--- imported
+++ localOnly
@@ -3,1 +3,1 @@
-type Token : cap.Send {
+type Token : Send {
--- imported
+++ localReq
@@ -7,1 +7,1 @@
-int Use<T>(T x) where T : cap.Send { return x.Read(); }
+int Use<T>(T x) where T : Send { return x.Read(); }
--- imported
+++ both
@@ -3,5 +3,5 @@
-type Token : cap.Send {
-    int Value;
-    pub int Read() { return this.Value; }
-}
-int Use<T>(T x) where T : cap.Send { return x.Read(); }
+type Token : Send, cap.Send {
+    int Value;
+    pub int Read() { return this.Value; }
+}
+int Use<T>(T x) where T : cap.Send, Send { return x.Read(); }
--- imported
+++ alias
@@ -1,7 +1,7 @@
-import marker as cap;
-interface Send { int Read(); }
-type Token : cap.Send {
-    int Value;
-    pub int Read() { return this.Value; }
-}
-int Use<T>(T x) where T : cap.Send { return x.Read(); }
+import marker as stuff;
+interface Send { int Read(); }
+type Token : stuff.Send {
+    int Value;
+    pub int Read() { return this.Value; }
+}
+int Use<T>(T x) where T : stuff.Send { return x.Read(); }
--- conditional
+++ reordered
@@ -3,1 +3,1 @@
-int Select<T>(T left, T right) where T : Key, Read {
+int Select<T>(T left, T right) where T : Read, Key {
--- conditional
+++ noKey
@@ -2,1 +2,1 @@
-key type N : Read { int Number; pub int Value() { return this.Number; } }
+type N : Read { int Number; pub int Value() { return this.Number; } }
```

</details>

## 6. 宿主语言对照

.NET SDK 11.0.101，net11.0，直接使用 Roslyn，未添加独立分析器。下例输出 `42 42 1`。同时满足 unmanaged 和 IDisposable 的结构体按值传参后，只修改了参数副本。移除接口声明但保留方法会报 CS0315。直接忽略 Check 的整数结果没有编译器警告，把该行替换为 `Task.FromResult(Check());` 则有 CS4014。

```cs
using System;
using System.Threading.Tasks;
struct Ticket : IDisposable {
    public int Id;
    public static int Calls;
    public void Dispose() { Id = -1; Calls++; }
}
class Demo {
    static void Finish<T>(T t) where T : unmanaged, IDisposable {
        t.Dispose();
    }
    static int Check() => 42;
    static async Task Main() {
        var first = new Ticket { Id = 42 };
        var copy = first;
        Finish(first);
        Check();
        await Task.CompletedTask;
        Console.WriteLine($"{first.Id} {copy.Id} {Ticket.Calls}");
    }
}
```

rustc 1.100.1，edition 2024。下例输出 `42 42 2 false true`。忽略 commit 的返回值触发 unused_must_use 警告，改成 `let _ = commit();` 后不再触发。Page 本身没有手写 Drop，所含字符串仍需清理。needs_drop 是允许保守实现的提示，不是判断某个类型是否直接实现 Drop 的方法。

```rust
use std::{cell::Cell, mem::needs_drop};
#[derive(Clone, Copy)]
struct Id(i32);
struct Page(String);
fn require_send<T: Send>() {}
fn require_sync<T: Sync>() {}
#[must_use]
fn commit() -> bool { false }
fn main() {
    let first = Id(42);
    let copy = first;
    let page = Page("AB".into());
    let next = page;
    require_send::<Cell<i32>>();
    require_sync::<String>();
    commit();
    println!("{} {} {} {} {}", first.0, copy.0, next.0.len(),
             needs_drop::<Id>(), needs_drop::<Page>());
}
```

- 移交后访问 page 报 E0382。要求 Cell<i32> 满足 Sync 或 Rc<i32> 满足 Send 均报 E0277。
- 另写 `struct Page(String); fn only<T: Drop>() {} fn main(){ only::<Page>(); }`，报 E0277。给派生 Copy 的 Id 显式实现 Drop，报 E0184。
- 本机 PATH 未找到 Go。Go 的类型集合、复制约定和结果检查依据[语言规范](https://go.dev/ref/spec#General_interfaces)与 [go vet](https://pkg.go.dev/cmd/vet)，未计入运行结果。

[泛型接口](../design/v0.5.0/interfaces.md) · [资源清理](../design/v0.6.0/resources.md) · [文档索引](../README.md)
