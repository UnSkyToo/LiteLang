# 测试强度、输入缩减与独立重放

**Windows x64，v0.6.0@5593cf4 实测。** 使用现有开发包。被测算法和输入解码器由 LiteLang 编写。Python 3.11.9 仅作外部实验控制器，生成输入，计算独立期望，组织变异、缩减和复核。没有新增产品命令、测试语法、覆盖率仪表或随产品启动的 Python 依赖。设计见[原生测试与验证协议](../design/v0.7.0/testing.md)。

## 1. 同一批查询可以漏掉比较器错误

从[诊断排序](../../selfhost/src/semantics/check/report_order.lite)原样提取 ReportKey、ReportBefore、ReportLess、ReportLowerBound、ReportHasError。和[上轮有限枚举](contracts-v0.6.0.md)一样，以最小记录提供文件与正文范围。先验证原版，再分别在四份独立副本中替换一处。未改动产品源码、冻结语料或手写期望。

| 标识 | 唯一改动 | 只检查查询时的反例数，手写 / 生成 / 输入变体 | 再查比较器，三组反例数 |
| --- | --- | --- | --- |
| clean | 无 | 0 / 0 / 0 | 0 / 0 / 0 |
| late | 构造查找键时将 body.Start 增加 1 | 0 / 172 / 60 | 0 / 172 / 60 |
| closed | 右边界的 `<` 改成 `<=` | 0 / 44 / 25 | 0 / 44 / 25 |
| foreign | 删除文件名相等检查 | 0 / 41 / 14 | 0 / 41 / 14 |
| same | ReportLess 最后的 `a.End < b.End` 改成 `a.End <= b.End` | 0 / 0 / 0 | 2 / 494 / 124 |

每栏都是单个 release 入口的结果，另一入口逐条一致。三组各有 3、512、128 次输入，共 643 次，按完整输入去重后为 635 种。变体之间的反例可以重合。不要把行数相加当作独立缺陷数，也不要用四个精挑的变异体给整个项目估算变异分数。

第一层用线性统计判断分界位置，再直接遍历判断同文件半开区间内是否存在诊断。第二层额外检查严格排序的必要性质 `!ReportLess(x, x)`。查询时查找键的代码为空，本轮所有数据的代码都是 E1，文件和起点相同时，比较器在比较代码时就能决定方向，查询无法区分最后的 End 比较。直接检验比较器能区分该改动。只要存在一条记录，这个错误就会暴露。不能把第一层未检出直接判定为语义等价，实验也未测量机器指令覆盖率。

## 2. 记录原始输入与可继续缩减的边界

每行前三位分别为文件、起始、结束。文件号 0、1、2 分别对应 a、b、甲。余下每两位为一条诊断的文件号与起点，输入有序，允许重复。每行以一个 LF 结尾。输出为三个十进制整数，依次为分界下标、命中与否、自己排在自己前面的记录数。最后一项仅在执行参数包含 order 的测试模式中核对，本探针以存在一个额外参数为开关。解码器只接收本实验构造的有效格式。

从 512 组生成数据里，分别取首个至少 8 条诊断且产生指定差异的输入。对每个变异体固定源码和独立判据，先删分块，再缩小查询及元素的整数并保持排序。每轮选首个仍触发同类差异的候选，重新枚举，直到这一组局部操作都不能继续。每轮均重跑干净版本并核对独立期望。编译失败、超时、崩溃、输出格式错误均不能代替原差异。

| 变异体 | 零基生成序号 | 诊断条数 | 原始输入字节 → 缩减字节，含 LF | 缩减行，省略 LF | 正确输出 → 变异输出 |
| --- | ---: | --- | --- | --- | --- |
| late | 1 | 23 → 1 | 50 → 6 | `04404` | `0 0 0` → `1 0 0` |
| closed | 12 | 18 → 1 | 40 → 6 | `00505` | `0 0 0` → `0 1 0` |
| foreign | 25 | 12 → 1 | 28 → 6 | `00110` | `0 0 0` → `0 1 0` |
| same | 0 | 8 → 1 | 20 → 6 | `00000` | `0 0 0` → `0 0 1` |

同一变异体内以首个不同的性质和差异方向识别故障，数值和输入长度允许变化。closed 和 foreign 的短例得到同一实际输出，但前者把右端点计入，后者接受其他文件。报告必须保留变异位置或其他能区分原因的证据。缩减结果仅对本次规则局部不可再缩。允许同步修改多个坐标时还可能进一步简化。四条记录不能证明任意失败都能稳定缩减。

## 3. 复现

用开发包 native.exe 和 lite.exe 分别编译原版与四份变异体，各用 dev 和 release。每次从独立空目录开始，输入为 UTF-8 无 BOM、LF 且含末尾换行的 main.lite。下方列出两个组合，另交换 profile。只执行各次 JSON 的 output。

```powershell
native.exe build main.lite --no-gc --profile release --debug none --linker lld --no-cache --json --json-version 2
lite.exe build main.lite --no-gc --profile dev --debug none --linker lld --no-cache --json --json-version 2
```

- release 用相同的 643 行标准输入分别运行无参数与单参数 order 两种模式。每个目标分开验证退出 0、stderr 为空、输出行数和三列内容。计时与工具日志不混入程序标准输出。
- 以 native 的 release 构建做缩减。对每个变异体的原反例和缩减版组成 8 行，交给两端新构建的 dev 产物与既有 release 产物，启用 order。原版正确，对应变异体保留原始差异类别。
- 另按实验包重新构建 5 份 native release 产物，逐份复核全部输入和每个独立短例。实验包的 events.jsonl 是由实际结果派生的协议样例，没有作为产品的授权记录。输入、期望、事件、完整实验报告和源码分别保存，不打包可执行文件。

<details>
<summary>完整 LiteLang 探针</summary>

```csharp
import std.io;

type File { string Path; }
type Project { List<File> Files; }
type World { Project Project; }
type Site { int File; int Start; int End; }

type ReportKey { string File; int Start; string Code; int End; int Row; }

bool ReportBefore(string a, string b) {
    var i = 0;
    while (i < a.ByteLength && i < b.ByteLength) {
        if (a.ByteAt(i) != b.ByteAt(i)) { return a.ByteAt(i) < b.ByteAt(i); }
        i += 1;
    }
    return a.ByteLength < b.ByteLength;
}

bool ReportLess(ReportKey a, ReportKey b) {
    if (a.File != b.File) { return ReportBefore(a.File, b.File); }
    if (a.Start != b.Start) { return a.Start < b.Start; }
    if (a.Code != b.Code) { return ReportBefore(a.Code, b.Code); }
    return a.End < b.End;
}

int ReportLowerBound(World w, List<ReportKey> errors, Site body) {
    if (errors.Count == 0) { return 0; }
    let path = w.Project.Files[body.File].Path;
    let first = ReportKey(path, body.Start, "", 0, 0);
    var begin = 0;
    var limit = errors.Count;
    while (begin < limit) {
        let mid = begin + (limit - begin) / 2;
        if (ReportLess(errors[mid], first)) { begin = mid + 1; }
        else { limit = mid; }
    }
    return begin;
}

bool ReportHasError(World w, List<ReportKey> errors, Site body) {
    let begin = ReportLowerBound(w, errors, body);
    return begin < errors.Count && errors[begin].File == w.Project.Files[body.File].Path && errors[begin].Start < body.End;
}

int Digit(string text, int i) {
    return text.ByteAt(i).ToInt() - 48;
}

int Execute(string data, bool checkOrder) {
    let files = [File("a"), File("b"), File("甲")];
    let w = World(Project(files));
    var i = 0;
    while (i < data.ByteLength) {
        let body = Site(Digit(data, i), Digit(data, i + 1), Digit(data, i + 2));
        i += 3;
        var rows = ListBuilder<ReportKey>();
        while (i < data.ByteLength && data.ByteAt(i) != b'\n') {
            let f = Digit(data, i);
            let pos = Digit(data, i + 1);
            rows.Add(ReportKey(files[f].Path, pos, "E1", pos + 1, rows.Count));
            i += 2;
        }
        i += 1;
        let items = List<ReportKey>.From(move rows);
        let whereAt = ReportLowerBound(w, items, body);
        var found = 0;
        if (ReportHasError(w, items, body)) { found = 1; }
        var bad = 0;
        if (checkOrder) {
            foreach (let item in items) {
                if (ReportLess(item, item)) { bad += 1; }
            }
        }
        print($"{whereAt} {found} {bad}");
    }
    return 0;
}

int Main(List<string> args) {
    return match (io.ReadStdinUtf8()) {
        Ok(text) => Execute(text, args.Count != 0),
        Err(_) => 9
    };
}
```

</details>

<details>
<summary>生成、独立判断与缩减候选的完整规则</summary>

以下 Python 仅用于重放本次实验。依次连接 hand、generated、changed，用 encode 编码。生成器版本变化时以保留的实际输入为准。changed 只针对区间和排序关系变换，尚无运行覆盖反馈，不能当作完整覆盖引导模糊测试。

```python
import random
seed=7007
rng=random.Random(seed)
def site():
    f=rng.randrange(3)
    a,b=sorted([rng.randrange(10),rng.randrange(10)])
    return f,a,b
def point():return rng.randrange(3),rng.randrange(9)
hand=[(0,0,1,[]),(1,1,4,[(1,2)]),(2,4,8,[(2,1)])]
generated=[]
for _ in range(512):
    f,a,b=site()
    generated.append((f,a,b,sorted(point() for _ in range(rng.randrange(25)))))
changed=[]
for i in range(128):
    f,a,b,rows=generated[rng.randrange(len(generated))]
    rows=list(rows)
    if i%4==0:rows.append((f,min(a,8)))
    elif i%4==1:
        b=min(b,8);a=min(a,b)
        rows.append((f,b))
    elif i%4==2:
        b=a
        if rows:rows.append(rows[0])
    else:
        rows=[(file,n)for file,n in rows if file!=f]
    changed.append((f,a,b,sorted(rows)))

def encode(x):
 f,start,end,rows=x
 assert 0<=f<3 and 0<=start<=end<=9 and rows==sorted(rows)
 assert all(0<=file<3 and 0<=at<=8 for file,at in rows)
 return f'{f}{start}{end}'+''.join(f'{i}{j}' for i,j in rows)+'\n'
def expected(x):
 f,start,end,rows=x
 return (sum(pair<(f,start) for pair in rows),int(any(a==f and start<=i<end for a,i in rows)),0)
def signature(x,r):
 a=expected(x)
 if a[0]!=r[0]:return 'position.higher' if a[0]<r[0] else 'position.lower'
 if a[1]!=r[1]:return 'hit.extra' if r[1] else 'hit.missing'
 if r[2]:return 'order.self'
 return 'ok'

def reductions(x):
    f,a,b,rows=x
    n=len(rows)
    step=n
    while step:
        for i in range(0,n,step):yield (f,a,b,rows[:i]+rows[i+step:])
        step//=2
    for ff in range(f):yield (ff,a,b,rows)
    for aa in range(a):yield (f,aa,b,rows)
    for bb in range(a,b):yield (f,a,bb,rows)
    for i,(file,pos) in enumerate(rows):
        for low in range(file):yield (f,a,b,sorted(rows[:i]+[(low,pos)]+rows[i+1:]))
        for low in range(pos):yield (f,a,b,sorted(rows[:i]+[(file,low)]+rows[i+1:]))
```

</details>

控制器只把通过前置检查的序列交给算法。故障签名固定为该变异体和 signature 返回的首差异类别。每轮把 reductions 枚举的候选按顺序批量运行，遇到第一个可接受结果后从它重新开始。每个缩减步骤都保留当轮输入、候选数量和接受位置。这里没有测试外部状态、并发交错与不稳定故障，相关放行条件另见[验证设计](../design/v0.6.0/verification.md)。

[契约编程](../design/v0.7.0/contracts.md) · [文档索引](../README.md)
