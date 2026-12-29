# 类型布局、调用和具体实例的 v0.5.0 前置实验

**已复测，Windows x64，v0.5.0@2bbf492。** 先读取现有产物，再在临时目录试验两处 LLVM IR 改写。没有修改编译器、运行库、自举源码或发布包。[ABI 设计](../design/v0.6.0/abi.md)中的通用算法尚未实现。

## 1. 枚举布局如何影响真实词法器

使用 [scanner 定义](../../selfhost/src/syntax/scanner/scan.lite)和 `selfhost/.lite/lexer/program.ll`。按 `tools/llvm.py` 的目标 `x86_64-pc-windows-msvc`，使用 llvmlite 0.46.0 与 LLVM 20.1.8。给模块设置目标数据布局并验证，用 TargetData 读取分配大小、ABI 对齐及各元素偏移。未改写时输出的 COFF 对象与仓库现有 `program.obj` 逐字节一致。

| 类型 | 当前大小 / 对齐 | 当前偏移 | 紧凑试验大小 / 对齐 | 试验偏移 |
| --- | --- | --- | --- | --- |
| `Span` | 8 / 4 | 0、4 | 8 / 4 | 0、4 |
| `TokenKind` | 16 / 8 | 标签 0、载荷 8 | 8 / 4 | 标签 0、载荷 4 |
| `Token` | 24 / 8 | Kind 0、Location 16 | 16 / 4 | Kind 0、Location 8 |
| `LexStep` | 32 / 8 | 标签 0、载荷 8 | 20 / 4 | 标签 0、载荷 4 |

`TokenKind` 最大载荷是 4 字节 `char`。只改写下列两份私有 LLVM 类型定义。`Token` 仍按声明顺序组合 `TokenKind` 和 `Span`。`LexStep` 的最大载荷随 `Token` 缩至 16 字节。未改动 C 边界和源语言的枚举序号。

```llvm
; original
%T.syntax$scanner$TokenKind = type { i32, [1 x i64] }
%T.syntax$scanner$LexStep = type { i32, [3 x i64] }
; experimental replacements
%T.syntax$scanner$TokenKind = type { i32, [1 x i32] }
%T.syntax$scanner$LexStep = type { i32, [4 x i32] }
```

每次独立解析和验证模块。四组均用 `create_target_machine(opt=2, codemodel="default")`。标为 O2 的两组额外运行速度等级 2、尺寸等级 0 的默认模块优化流水线并重新验证。用相同的 `core.obj`、`io.obj` 和现有 MSVC 链接参数生成 exe。分别用 `tools/conformance.py --stress` 对照同一版 Rust 词法参考与种子。计数包含 I/O 探针和回归用例，复跑同一批输入不扩大语料规模。

| 布局及模块优化 | program.obj 字节 | 其中 COFF .text 原始字节 | lexer.exe 字节 | 词法及 I/O |
| --- | ---: | ---: | ---: | ---: |
| 原版，现行路径 | 31,414 | 19,206 | 172,544 | 959 / 959 |
| 紧凑，现行路径 | 31,238 | 19,030 | 172,544 | 959 / 959 |
| 原版，另开 O2 | 23,655 | 10,423 | 164,352 | 959 / 959 |
| 紧凑，另开 O2 | 23,539 | 10,327 | 164,352 | 959 / 959 |

测量支持这两个枚举按载荷对齐的可行性。每组布局下的模块优化效果和同一优化设置下的布局效果必须分开比较。未测运行时间、堆峰值或其他程序。`Token` 的槽位减小三分之一，不代表词法器会同时存储全部 Token，也不保证 exe 缩小。

### 不能把上述替换批量应用到运行库

用 `cl.exe /std:c11 /O2 /MT` 编译临时 C 探针，包含 `runtime/lite.h`，按 `sizeof`、`_Alignof` 和 `offsetof` 核对。当前私有 C 接口通过指针访问这些槽。

| 用途 | MSVC 的大小 / 对齐 / 偏移 | LLVM 的大小 / 对齐 / 偏移 |
| --- | --- | --- |
| `LiteView` / `%View` | 16 / 8 / data 0、len 8 | 16 / 8 / 0、8 |
| `LiteIoError` / `std.io.OutputError` | 16 / 4 / tag 0、value 8、end 12 | 16 / 8 / 标签 0、载荷 8 |
| `LiteInputError` / `std.io.InputError` | 24 / 4 / base 0、input_length 16、padding 20 | 24 / 8 / 标签 0、载荷 8 |

这里检查各端实际读写的字段和调用方提供的地址。C 声明的类型对齐与 LLVM 侧要求不同，不能反过来假设任意 C 侧缓冲区都满足 8 字节对齐。仅试算将两种错误改用 4 字节载荷对齐，结果会分别成为 8 和 16 字节，载荷均移到偏移 4。此试算没有与旧 C 运行库链接。标准 I/O、路径、文件系统和环境错误都需要独立核对。

## 2. 记录布局和空类型

下列三个完整样例都单独保存为 UTF-8、无 BOM、LF 且含末尾换行的 `main.lite`。执行 `lite build main.lite --no-gc --test-runtime --json`，运行生成的 `main.exe`，读取 `.lite/main/program.ll` 与 `instances.json`。两套类型检查器也都从源文件执行 `main.lite --no-gc`。以全部事件字段及重复次数对照，忽略行序和 Summary 内部统计。

```csharp
type Loose { byte Code; int Count; bool Valid; }
type Tight { int Count; byte Code; bool Valid; }
type Empty {}
enum State { Ready, End }
enum Value { Small(byte), Wide(int) }

Loose Build(int x) { return Loose(b'A', x, true); }

int Read(Loose a, Tight b, int? maybe) {
    return a.Count + b.Count + (maybe ?? 0);
}

int Main() {
    let xs = [Empty(), Empty()];
    let s = State.Ready;
    let v = Value.Wide(0);
    return Read(Build(20), Tight(20, b'B', false), Some(xs.Count));
}
```

| 类型 | 大小 | 对齐 | 依声明顺序的字段偏移 |
| --- | ---: | ---: | --- |
| Loose | 12 | 4 | 0、4、8 |
| Tight | 8 | 4 | 0、4、5 |
| State | 4 | 4 | 无载荷，直接用 i32 |
| Value、普通 int? | 16 | 8 | 0、8 |

在 C 侧分别使用 `uint8_t`、`int32_t`、`_Bool` 按相同顺序声明记录，得到相同的两组尺寸、对齐和偏移。没有验证 C 与 LiteLang 的按值调用兼容。空记录在 IR 中无字段，列表构造调用传入步长 1 和对齐 1。样例 487 字节，两端均有 83 条一致明细，返回 42，`calls=2 live=0`。

## 3. 可失败调用的实际参数

```csharp
enum Fault { Bad }
mutable type Acc { mut int Total; }

int Add(int a, int b) { return a + b; }
int Apply(int x, borrow fn(int) -> int fn) { return fn(x); }

int Read(mut Acc acc, move ListBuilder<int> xs, int n) throws Fault {
    if (n < 0) { throw Fault.Bad; }
    acc.Total += xs[0];
    return Add(acc.Total, n);
}

int Main() {
    var acc = Acc(0);
    var xs = ListBuilder<int>();
    xs.Add(20);
    let k = 2;
    let n = Apply(20, [k] x => x + k);
    return match (Read(mut acc, move xs, n)) {
        Ok(v) => v,
        Err(_) => 8
    };
}
```

555 字节，123 条一致明细。当前签名节选如下，局部名字只对该次输出有意义。

```llvm
define internal i32 @F.Add(ptr %arg0, ptr %arg1)
define internal i32 @F.Read(ptr %out, ptr %error, ptr %arg0, ptr %arg1, ptr %arg2)
```

按原编译参数用 LLVM 导出汇编。`Read` 调用前，RCX 是成功结果槽，RDX 是错误槽，R8 是可写的 `acc` 地址，R9 是已准备移交的 `xs` 槽地址，调用前 `[rsp+32]` 是 `n` 的地址。调用后检查 EAX。正常版返回 42。将 `move xs, n))` 改为 `move xs, -1))`，错误由 `Err` 处理，返回 8，两端 122 条明细一致。两版均记录 `calls=2 live=0`。

另在未启用探针的副本上只改 `Add` 的两个参数。把两次 i32 读取移到调用侧，调用与定义同时改为 `i32, i32`，不改变检查溢出的加法及其故障分支。保持编译和链接参数一致。汇编从通过 RCX、RDX 指向的内存读取变为使用 ECX、EDX 中的值。两种参数传递均得到 42 和 8，四个 exe 均为 142,848 字节。失败版未执行 `Add`，只作错误出口对照。不能据此声称直接传值普遍更快。

## 4. 布局相同的实例

```csharp
T First<T>(T a, T b) { return a; }

int Main() {
    let x = First(19, 7);
    let y = First<int>(18, 9);
    let text = First("ab", "xyz");
    let xs = First([1, 2, 3], [4]);
    return x + y + text.ByteLength + xs.Count;
}
```

226 字节，65 条一致明细，返回 42，`calls=4 live=0`。通过实例清单还原类型实参，再核对 LLVM 调用目标。

| 实例 | 调用位置数 | 当前返回表示 | 取得结果的动作 |
| --- | ---: | --- | --- |
| `First<int>` | 2 | i32 | 读取整数 |
| `First<string>` | 1 | ptr | `lite_retain` |
| `First<List<int>>` | 1 | ptr | `lite_list_retain` |

后两者的 LLVM 函数类型都是 `ptr(ptr, ptr)`，需要的资源操作不同。另测 `tests/checker/hand/method_instances/main.lite`，两端 74 条明细一致，返回 42，`calls=0 live=0`。`Store<int>.Read<Low>` 与 `Store<int>.Read<High>` 的所属类型实参相同，方法实参都是零大小、对齐 1 的空记录，但直接调用目标分别为 `Low.Get` 与 `High.Get`。前者两处调用只登记一个实例。

[布局与调用设计](../design/v0.6.0/abi.md) · [文档索引](../README.md)
