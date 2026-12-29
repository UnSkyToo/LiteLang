# 原生正确性前置实验 · 两个后端配置能否一起算错

**Windows x64，v0.5.0@2bbf492，已实测。** 本轮从当前 Rust 种子发射的 LLVM IR 出发，做有限的源程序变换、独立求值、优化对照及受控故障试验。LiteLang 检查器只提供前端事件。没有使用尚未实现的 LiteLang 自举发射器、MIR 验证器或自动缩减工具。[验证方案](../design/v0.6.0/verification.md)另行评审。

## 1. 不符合结构规则的 IR

在内存中构造一个函数。只有走 `yes` 时才定义 `%x`，但是 `join` 可以从另一条路径直接抵达。

```llvm
define i32 @NotDominated(i1 %c) {
entry:
  br i1 %c, label %yes, label %join
yes:
  %x = add i32 20, 22
  br label %join
join:
  ret i32 %x
}
```

LLVM 20.1.8 的文本解析接受该输入，`module.verify()` 以 `Instruction does not dominate all uses!` 拒绝。此反例未生成目标文件，没有执行。这里验证的是 LLVM 层的支配关系，LiteLang 的块内临时值规则还需要在 MIR 层独立验证。

## 2. 结构合法但行为错误的对照

在临时 IR 副本中把唯一的 i32 有符号小于比较从 `icmp slt` 改成 `icmp sle`。这是人为模拟的发射错误。原始 IR 和改动后的 IR 都通过 LLVM 验证。对照保持了相同输入、目标机器与 C 运行库。

从种子 60000 的 707 字节程序逐步缩小。保留谓词为“无实参时两边都退出 42、末行都是 sum 0、探针均无存活块，但改动版本出现额外的 visit 0”。把列表缩到只剩 1 会失去差异，保留 0 能继续复现。随后去掉无关的错误和构建器逻辑，再去掉循环和辅助函数。按候选逐个重建和检查，得到 113 字节的复现输入。没有证明它全局最短。

```csharp
int Main(List<string> args) {
    if (0 < args.Count) { print("visit 0"); }
    print("sum 0");
    return 42;
}
```

文件名 `main.lite`，UTF-8 无 BOM、LF、含末尾换行。以下输出每项一行。

| 版本 | Fast | O2 | Oz |
| --- | --- | --- | --- |
| 原始 | `sum 0` | `sum 0` | `sum 0` |
| 比较改为小于等于 | `visit 0 → sum 0` | `visit 0 → sum 0` | `visit 0 → sum 0` |

两行各自内部都一致，六次都退出 42。只看退出码、最终数值、LLVM 验证、探针或跨优化配置的一致性都会漏掉这个错误。独立期望和 stdout 首个差异能发现它。该故障没有出现在原版编译器中。

## 3. 有限随机程序和等价改写

用 CPython 3.11 的 `random.Random(seed)`，种子 60000 至 60023，生成 24 组参数。每份程序只接受参数数量，输入固定为 0、1、2、3 个独立的 `x`。无文件写入、外部工具调用、时钟或随机运行时输入。生成程序中的整数运算远离溢出边界，使用 `--no-gc`。种子 60000 生成的短路版全文如下。

```csharp
enum Fault { Bad }

bool Visit(int x) {
    print($"visit {x}");
    return x != 0;
}

int Step(int x, int n) throws Fault {
    if (n == 3 && x == 1) { throw Fault.Bad; }
    return (x + 4) + 5;
}

int Compute(int n) throws Fault {
    var b = ListBuilder<int>();
    foreach (let x in [5, 3, 8, 0, 3, 0, 2, 2, 1, 4, 8]) {
        if (x < n && Visit(x)) { b.Add(Step(x, n)?); }
    }
    let values = List<int>.From(move b);
    var total = 0;
    foreach (let value in values) { total += value; }
    return total;
}

int Main(List<string> args) {
    return match (Compute(args.Count)) {
        Ok(value) => { print($"sum {value}"); yield 42; },
        Err(_) => { print("error"); yield 13; }
    };
}
```

每组先取 0 至 4 各一次，再追加 0 至 9 个取值在 0 至 8 的整数并打乱。六种比较与算术组合均有覆盖，分布不均匀。下列代码固定本次实验的取样顺序，传入的 `seed` 是实际种子。可从上面的完整源码重建两种形式。

```python
import random

def parameters(seed):
    rng = random.Random(seed)
    values = list(range(5)) + [rng.randint(0, 8) for _ in range(rng.randint(0, 9))]
    rng.shuffle(values)
    comparison = rng.choice(["<", "<="])
    operator = rng.choice(["+", "-", "*"])
    scale = rng.randint(1, 11)
    extra = rng.randint(0, 6)
    bad = rng.choice([1, 2])
    return values, comparison, operator, scale, extra, bad
```

将 `foreach` 中的列表换成 `str(values)`，`x < n` 中的比较符换成 `comparison`，`(x + 4) + 5` 换成 `(x {operator} {scale}) + {extra}`，`x == 1` 中的 1 换成 `bad`。只替换这些指定位置。嵌套版本将短路行换成 `if (x {comparison} n) { if (Visit(x)) { b.Add(Step(x, n)?); } }`，保留原有缩进和换行。普通运行库另测短路版的 60000、60001、60002、60005、60006、60010 六个种子。跨生成器版本重放仍应保留完整源文件与预期。

- **独立求值。** 通过参数表和 Python 整数计算预期。按列表顺序跳过不满足门槛的元素。满足门槛就记录一次 visit，零值不加入总数。当 n 为 3 且当前值等于预设错误值时，记录 error 并立即退出 13。其余非零项累加 `(x op operand) + extra`。正常结束时打印 sum 和总数，退出 42。预期不读取任一编译器的输出。
- **改写。** 把短路条件改成外层门槛判断和内层 `if (Visit(x))`。两个判断各执行至多一次，顺序不变，作用域内没有跨边界保留的绑定。这里的等价关系只针对这个有界模板。
- **前端。** 两个检查器分别对 48 份源码执行 `main.lite --no-gc`。在同一源码上比较两端事件，按全部字段及重复次数比较明细，不要求行的物理顺序相同，不比 Summary 内部计量。48 份均通过且明细相同。
- **原生。** 每份用 `lite build main.lite --test-runtime --no-gc --json` 生成 IR 与运行库对象。按[优化实验](optimization-v0.5.0.md)的 Fast、O2、Oz 重新解析、验证和生成对象，使用 MSVC 重链接。比较退出码、完整 stdout、stderr 的预期探针格式和 `live=0`，不要求分配次数相等。每个子进程有超时，未把超时计为通过。
- **对照。** 24 对源码生成的原始 LLVM 文本均有差异。执行结果全部符合独立期望。带探针共 `24 × 2 × 3 × 4 = 576` 次，其中 432 次正常、144 次走类型化错误。按每种比较与算术组合的首次出现选择六份短路版，另用普通运行库复查 `6 × 3 × 4 = 72` 次，stdout 和退出码符合期望，stderr 为空。

这是同一前端、同一 LLVM、一个模板族的有限差分。576 次不是 576 份独立源码。模型与生成器共享输入参数，生成器或模型都可能错。未验证全部整数、GC、任意闭包、ABI 或任意优化等价性。

## 4. 已知的前端非一致项

另取[缺失 yield](lowering-v0.5.0.md)和[资源诊断](resources-v0.5.0.md)中的四个负例。重新检查后两个检查器均退出 1，种子构建也拒绝输入，新目录中没有生成 exe 或程序对象。下表为 UTF-8 字节半开区间。

| 诊断 | LiteLang 检查器 | Rust 参考程序 |
| --- | --- | --- |
| E0203 | [146,147)，有关联声明 | [146,147)，无关联 |
| E0205 | [171,178) | [171,172) |
| E0501 | [135,150) | [123,168) |
| E0704 | [34,73)，无关联 | [72,73)，关联整个块 |

这四组新增输入需要按语言与诊断契约裁定，不能用上述正例抵消。将来应保留原始输入、实际差异和独立手写的期望，复验后再关闭。未修改旧版编译器或历史验收结果。

[验证决策](../decisions/0050-native-verification-and-bootstrap.md) · [正确性验证](../design/v0.6.0/verification.md) · [文档索引](../README.md)
