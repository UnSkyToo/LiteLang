# 所有权与控制流的 v0.4.0 前置实验

**已在 Windows x64 实测。** 基线 `v0.4.0@dd9983c`。对临时副本运行 `lite check main.lite --no-gc --json`。原生正例另用 `lite build main.lite --no-gc --test-runtime --json` 构建并执行。项目副本使用 `--project lite.toml --all-targets` 检查，单独构建 `--target resolver`。新分析器和借用规则仍在[讨论](../design/v0.5.0/ownership-flow.md)。

## 同一行的两次移交

原文使用 UTF-8、无 BOM、LF，含末尾换行，193 字节。

```csharp
void Take(move ListBuilder<int> b, int n) {
    print($"{n}");
}

int Main() {
    var b = ListBuilder<int>();
    foreach (let n in [20, 22]) {
        Take(move b, n);
    }
    return 42;
}
```

| 输入变化 | v0.4.0 结果 | 说明 |
| --- | --- | --- |
| 原程序 | `E0205`，主位置和 `moved_here` 同为 [163,164) | 第一轮已经移交，回到同一个调用时不再持有 `b` |
| 每次调用后写 `b = ListBuilder<int>();` | 打印 20、22，退出 42 | 新一轮有新的所有者 |
| 列表改为 `[20]` | 只打印 20，退出 42 | 已知一次遍历，无回边 |
| 每次调用后立即 `break;` | 只打印 20，退出 42 | 没有下一轮，但丢失了第二次处理 |

三个可运行版本的退出存活块均为 0。后两个版本不符合处理两个输入的目标。仅凭编译成功和退出码无法决定如何修复。若继续使用的需求是积累同一份数据，每轮重新初始化也可能错误。

## 分支合流和借用

以下片段分别置于有 `bool flag` 参数的函数中，预先声明 `var b = ListBuilder<int>();` 并追加 41。`Take(move ListBuilder<int> items)` 消费参数，`Use` 消费后返回 `true`。普通正例分别以 `false` 和 `true` 调用。

| 片段 | 结果 |
| --- | --- |
| `if (flag) { Take(move b); } b.Add(1);` | `E0205` |
| `if (flag) { Take(move b); return; } b.Add(1);` | 原生通过，移交路径不参与合流 |
| `if (flag) { Take(move b); b = ListBuilder<int>(); } b.Add(1);` | 原生通过，合流时两条路径都持有有效值 |
| `if (flag) { Take(move b); } else { Take(move b); } b.Add(1);` | `E0205`，当前诊断只列一个移交位置 |
| `if (flag) { Take(move b); } if (!flag) { b.Add(1); }` | `E0205`，现有合流分析没有保留两次判断的逻辑关联 |
| `flag && Use(move b); b.Add(1);` | `E0205` |
| `false && Use(move b); b.Add(1);` | 原生通过 |
| `while (flag) { Take(move b); break; } b.Add(1);` | `E0205`，跳出循环不归还所有权 |
| `foreach (let n in b) { b.Add(n); }` | `E0204`，遍历持有只读借用 |
| `b.Add(b.Count);` | `E0204`，可写接收者与后续读取冲突 |
| `let old = b.Count; b.Add(old);` | 原生通过 |
| `b.Add(b[0]);` | 在相同主位置得到两条 `E0204`，需复核诊断去重与访问路径 |

另测 `Touch(mut int a, mut int b)`。同一可变记录的 `mut p.A` 与 `mut p.B` 可以同时传入。重复借用 `mut p.A` 或将同一局部 `mut x` 传入两次，都得到 `E0204`。

## 第二个实参失败时由谁清理

```csharp
enum Fault { Argument, Callee }

int Step(int mode) throws Fault {
    print("step");
    if (mode == 1) { throw Fault.Argument; }
    return 2;
}

int Take(move ListBuilder<int> b, int x, int mode) throws Fault {
    print("take");
    if (mode == 2) { throw Fault.Callee; }
    return b[0] + x;
}

int Run(int mode) throws Fault {
    var b = ListBuilder<int>();
    b.Add(40);
    return Take(move b, Step(mode)?, mode)?;
}

int Main() {
    foreach (let mode in [0, 1, 2]) {
        match (Run(mode)) {
            Ok(value) => { print($"{value}"); }
            Err(error) => {
                match (error) {
                    Fault.Argument => { print("argument"); }
                    Fault.Callee => { print("callee"); }
                }
            }
        }
    }
    return 0;
}
```

整体执行退出 0，运行库计数 `calls=11 live=0`。将循环输入分别替换成每个模式的单元素列表，逐一确认输出与退出存活块。

| 模式 | 依次打印的行 | 需要解释的路径 | 存活块 |
| --- | --- | --- | ---: |
| 0 | `step`、`take`、`42` | 进入 `Take`，正常返回 | 0 |
| 1 | `step`、`argument` | `Step` 失败，未进入 `Take`，调用方要清理已经移入临时位置的值 | 0 |
| 2 | `step`、`take`、`callee` | 已进入 `Take`，被调方接管后失败 | 0 |

分别在 `Take` 正常返回后和匹配到被调方失败的分支中追加 `b.Add(0)`，均报 `E0205`。计数证明本例退出时没有残留分配。要验证每一步实际清理顺序，还需对照控制流和逐资源探针。

## 真实自举工程的排序函数

在 `selfhost/src/semantics/resolve/order.lite` 的 `Ordered` 中，原版先取 `let count = rows.Count;`，再调用 `Sort(mut rows, mut left, 0, count);`。

| 单项改动 | 三目标检查 |
| --- | --- |
| 内联为 `Sort(mut rows, mut left, 0, rows.Count);` | `E0204`，后续读取与首个可写实参重叠 |
| 第二个可写实参也传 `rows` | `E0204` |
| 空表时执行 `let consumed = List<Order>.From(move rows);` 后继续 | 后续读取、传参和移交各报一处 `E0205` |
| 空表时直接 `return List<Order>.From(move rows);` | 通过 |

原版与提前返回版各自构建独立名称解析器，输入同一份未修改的三目标工程、空文件、正确函数、重复声明、缺失导入和残缺表达式。六组退出码均为 0、0、0、1、1、1，各组两版 stdout 逐字节一致。全项目输出 15,829 条事件。所有运行 `live=0`。

## 缓冲区与跨语言对照

用 `ListBuilder<byte>` 保存 AB，先 `ToList()` 再清空复用以保存 CD。另一个版本用 `List<byte>.From(move b)` 移交后新建构建器。两版都分别读回 AB、CD，退出 42，`calls=4 live=0`。若移交后直接 `Clear()` 则报 `E0205`。这里只检验快照内容和移交后的访问权限，未测缓冲地址或载荷复制量，不能代替[完整队列实验](queue-buffer.md)。

本机 Roslyn 5.12、.NET 11.0.1 允许 `Touch(ref x, ref x)`，初值 39，依次加 1 和 2 得 42。只在一条分支赋值后读取局部变量报 `CS0165`，另一条路径直接返回时通过。返回栈上 `Span<int>` 报 `CS8352`。

本机 rustc 1.100.1、Edition 2021 对同一变量两次取 `&mut` 报 `E0499`，拆借元组两个字段通过。`v.push(v.len())` 得到 `[42, 1]`，`Vec::push(&mut v, v.len())` 报 `E0502`。在最后一次使用元素借用之后追加通过，反过来在追加之后再次使用该借用报 `E0502`。分支或循环中可能重复移交 `String` 报 `E0382`。本机未安装 Go，Go 对照依据官方规范与编译器源码。

[所有权与控制流草案](../design/v0.5.0/ownership-flow.md) · [文档索引](../README.md)
