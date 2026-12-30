# 推导前置实验 · 相同结果与不同的转换位置

**Windows x64，v0.6.0@5593cf4 实测。** 正式工具包与样例包中的程序分别在临时目录中运行。[候选语义](../design/v0.7.0/lambda-inference.md)尚未实现。拒绝结果描述的是旧版，不作为新版必须保留的期望。

## 1. 24 组调用

以下公共代码使用 UTF-8、无 BOM、LF、含末尾换行，共 408 字节。每行试验仅追加一行 `int Main() { BODY }` 和末尾 LF，把 BODY 换成表中代码。`ApplyOr` 的 fallback 参数仅用于提供独立的类型证据。

```csharp
int Next(byte x) { return x.ToInt(); }
U Apply<T, U>(T x, borrow fn(T) -> U f) { return f(x); }
U ApplyOr<T, U>(T x, U fallback, borrow fn(T) -> U f) { return f(x); }
List<T> Empty<T>() { return []; }
T Pick<T>(T a, T b) { return a; }
List<U> Map<T, U>(List<T> items, borrow fn(T) -> U f) {
    var b = ListBuilder<U>();
    foreach (let item in items) { b.Add(f(item)); }
    return List<U>.From(move b);
}
```

```powershell
lite.exe check main.lite --json --no-gc --json-version 2
checker.exe main.lite --no-gc
```

| 代号 | BODY | Rust 种子 | LiteLang checker |
| --- | --- | --- | --- |
| named | `return Apply(b'*', Next);` | 通过 | 通过 |
| lambda | `return Apply(b'*', x => x.ToInt());` | E1002 | E1002、E1701 |
| explicit | `return Apply<byte, int>(b'*', x => x.ToInt());` | 通过 | 通过 |
| annotated | `let f: fn(byte) -> int = x => x.ToInt(); return Apply(b'*', f);` | 通过 | 通过 |
| bare | `let f = x => x.ToInt(); return f(b'*');` | E1701 | E1701 |
| arg | `return ApplyOr(b'*', 0, x => x);` | 通过 | 通过 |
| target | `let y: int = Apply(b'*', x => x); return y;` | E1002 | E1002、E1701 |
| prefix | `return Apply<byte>(b'*', x => x.ToInt());` | E1001 | E1001、E1701 |
| hole | `return Apply<_, int>(b'*', x => x);` | E1001 | E0103、E1701 |
| byte | `return Apply<byte, byte>(b'*', x => x);` | 通过 | 通过 |
| promoted | `return Apply<byte, int>(b'*', x => x);` | 通过 | 通过 |
| empty | `let xs: List<int> = Empty(); return xs.Count;` | E1002 | E1002 |
| mixed | `return Pick(b'*', 66);` | E1002 | E1002 |
| list | `let xs: List<int> = Map([b'*'], x => x); return xs[0];` | E1002 | E1002、E1701 |
| listByte | `let xs: List<int> = Map<byte, byte>([b'*'], x => x); return xs[0];` | E0104 | E0104 |
| listInt | `let xs: List<int> = Map<byte, int>([b'*'], x => x); return xs[0];` | 通过 | 通过 |
| none | `let x: int? = Apply(0, n => None); return x ?? 42;` | E1002 | E1002、E1701、E1101 |
| explicitNone | `let x: int? = Apply<int, int?>(0, n => None); return x ?? 42;` | 通过 | 通过 |
| noInput | `return Apply(None, x => 42);` | E1002、E1002 | E1002、E1101、E1701 |
| body | `return Apply(42, x => x.Missing());` | E1002 | E1002、E1701 |
| typed | `return Apply<int, int>(42, x => x.Missing());` | E0108 | E0108 |
| compose | `return Apply(Apply(b'*', x => x.ToInt()), y => y);` | E1002 | E1002、E1002、E1701、E1701 |
| block | `return Apply(42, n => { if (n > 0) { return n; } return 0; });` | E1002 | E1002、E1701 |
| hint | `return ApplyOr(42, 0, n => { if (n > 0) { return n; } return 0; });` | 通过 | 通过 |

两端接受与拒绝的结论一致，均接受 9 份。对这 9 份分别用两个原生路径构建并运行，每次使用独立目录并运行本次 `output`。18 次均退出 42，stdout 为空，运行库探针 `live=0`。下列命令将程序名换成 `native.exe` 即为另一端。

```powershell
lite.exe build main.lite --no-gc --test-runtime --profile dev --debug none --linker lld --no-cache --json --json-version 2
```

### 值相同不能证明推导等价

读取独立 checker 的 Call 与 Conversion 记录，使用文件原始字节半开区间。

| 输入 | 实例 | 实际发生 byte 到 int 提升的位置 |
| --- | --- | --- |
| byte | `Apply<byte, byte>` | 包含整个调用的 [428,459)，在 Main 返回位置提升 |
| promoted | `Apply<byte, int>` | Lambda 体中 `x` 的 [456,457)，调用结果已经是 int |
| arg | `ApplyOr<byte, int>` | Lambda 体中 `x` 的 [450,451)，参数 0 为 U 提供 int 依据 |

`listByte` 与 `listInt` 把这个差别放大到容器边界。前者已生成的 `List<byte>` 不能隐式变成 `List<int>`。后者在映射每个值时按已确定的回调返回类型提升，直接产生 `List<int>`。

### 诊断差异

`lambda` 缺 U 时两端均有 E1002，独立端另报 E1701。`body` 中的无效成员在两端均未得到 E0108，`typed` 显式补足后两端均报 E0108。建议当接收者已有足够依据时优先定位成员错误。缺少期望签名引起的派生诊断要与独立的参数数量、权限或返回错误区分。参见[上轮方法链](call-chains-v0.6.0.md)。

## 2. 下划线已有兼容负担

在 v0.6.0 分别使用两个构建入口及独立 checker 检查下列源码。构建时沿用第 1 节的 dev 和 LLD，去掉 `--test-runtime`。

```csharp
type _ { int Value; }
T Same<T>(T x) { return x; }
int Main() { return Same<_>(_(42)).Value; }
```

Rust 种子可以构建，执行返回 42。独立 checker 与 native 均拒绝，含 E0101 和 E0103。将三处单独的 `_` 统一改名为 `Placeholder` 后，三端均接受，两个程序均返回 42。另测单独声明 `type _ {}` 和函数类型形参 `Same<_>`，种子接受，独立两端均报 E0101。

若采用 `_` 作调用类型实参占位符，需要显式处理旧声明与使用，不能按当前是否找到同名类型切换解释。旧版遇到未知 `_` 的报错也有差异，见上表 hole 行。

## 3. 其他语言的本机对照

Roslyn 使用 .NET SDK 11.0.101 的 `csc.dll` 和 net11.0 引用程序集，只编译库。Rust 使用 rustc 1.100.1、edition 2024，仅输出 metadata。以下只核对编译成败。Go 未在本机运行，依据[语言规范](https://go.dev/ref/spec#Type_inference)讨论。

| 语言 | 输入要点 | 结果 |
| --- | --- | --- |
| C# | `Apply<T,U>(T x, Func<T,U> f)` 返回 U，调用 `Apply((byte)42, x => (int)x)` | 通过 |
| C# | 同一函数改成 `Apply<byte>((byte)42, x => (int)x)` | CS0305 |
| C# | `Empty<T>()` 返回 `T[]`，赋值 `int[] xs = Empty();` | CS0411 |
| C# | `var f = (int x) => x + 1;` 与 `var f = x => x + 1;` | 前者通过，后者 CS8917 |
| Rust | `apply<T,U>(x:T, f:impl Fn(T)->U)->U`，调用 `apply::<_,i32>(42u8, \|x\| x as i32)` | 通过 |
| Rust | `empty<T>()` 返回 `Vec<T>`。`let xs: Vec<i32> = empty();`，或未标注后调用 `xs.push(42u8)` | 均通过 |
| Rust | `let y: i32 = apply(42u8, \|x\| x);` | E0308，目标类型不会自动提供任意数值转换 |

[推导讨论稿](../design/v0.7.0/lambda-inference.md) · [现有推导规则](../design/v0.5.0/inference.md) · [文档索引](../README.md)
