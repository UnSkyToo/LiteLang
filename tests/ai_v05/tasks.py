"""Participant material for A27. Keep controls and the oracle out of this module."""
from dataclasses import dataclass


@dataclass
class Task:
    intent: str
    source: str
    # Named, non-overlapping regions of main.lite. Replacements use the original snapshot.
    slots: dict[str, str]
    fields: str = ""
    start: str = "check"
    focus: str = ""


PICK = """T Pick<T>(T a, T b) { return a; }

int Other() { return 4200; }

int Main() {
    var value = Pick(b'A', 66);
    return value;
}
"""
CALL = "Pick(b'A', 66)"

LOOP = """void Take(move ListBuilder<int> batch, int n) {
    print($"{batch.Count}/{batch[0]}/{n}");
}

void Dispatch(List<int> values, int tag) {
    var batch = ListBuilder<int>();
    batch.Add(tag);
    foreach (let n in values) {
        Take(move batch, n);
    }
}

int Main() {
    Dispatch([20, 22], 7);
    return 42;
}
"""

CLOSURE = """enum Fault { Stop }

int Count(ListView<int> items, borrow fn(int) -> bool throws Fault test) throws Fault {
    var count = 0;
    foreach (let item in items) {
        if (test(item)?) { count += 1; }
    }
    return count;
}

void Scan(List<int> data, int limit) {
    var calls = 0;
    match (Count(data[..], [limit] (x) => {
        if (x < 0) { throw Fault.Stop; }
        return x >= limit;
    })) {
        Ok(found) => { print($"ok/{found}/{calls}"); }
        Err(_) => { print($"stop/{calls}"); }
    }
}

int Main() {
    Scan([1, 20, 22], 20);
    return 0;
}
"""

# Reduced from the Counter/Builder -> DiagnosticSink -> ReportAll chain in
# tests/fixtures/v04/selfhost/src/syntax/ast/ast.lite. No parser dependencies.
INTERFACE = """type Diagnostic { int Offset; }
enum Fault { Full }

interface DiagnosticSink {
    mut void Report(Diagnostic diagnostic);
}

mutable type Counter : DiagnosticSink {
    mut int Count;
    pub mut void Report(Diagnostic diagnostic) {
        this.Count += 1;
    }
}

unique mutable type Builder : DiagnosticSink {
    mut ListBuilder<int> Errors;
    pub mut void Report(Diagnostic diag) {
        this.Errors.Add(diag.Offset);
    }
}

void ReportAll<borrow S>(mut S sink, ListView<Diagnostic> items)
    where S : DiagnosticSink
{
    foreach (let item in items) {
        sink.Report(item);
    }
}

void Parse<borrow S>(mut S sink, List<Diagnostic> items)
    where S : DiagnosticSink
{
    ReportAll(mut sink, items[..]);
}

void Run(List<Diagnostic> ds, int cap) {
    var counter = Counter(0);
    var builder = Builder(ListBuilder<int>());
    Parse(mut counter, ds);
    Parse(mut builder, ds);
    print($"{counter.Count}/{builder.Errors.Count}");
    foreach (let n in builder.Errors) { print($"{n}"); }
}

int Main() {
    Run([Diagnostic(8), Diagnostic(3)], 1);
    return 0;
}
"""

BOX = """type Box<T> {
    T Value;
    T Get() { return this.Value; }
}
int Other() { return true; }
int Main() {
    let box = Box<byte>(b'*');
    return box.Get();
}
"""
RELATED = BOX.replace("Get();", "Get(1);")

# Keep the option/value state machine from the resolver, including '--'.
ADD = """int Collect(List<string> args) {
    var countOnly = false;
    var options = true;
    var value = false;
    var inputs = ListBuilder<string>();
    foreach (let arg in args) {
        if (options && !value && arg == "--count-only") {
            if (countOnly) { return 2; }
            countOnly = true;
        } else {
            inputs.Add(true);
            if (options && !value && arg == "--") { options = false; }
            value = !value && (arg == "--project" || arg == "--target");
        }
    }
    let command = List<string>.From(move inputs);
    foreach (let s in command) { print(s); }
    return 0;
}

int Main() { return Collect(["--count-only", "main.lite"]); }
"""


def gaps(n):
    return "".join(f"int Gap{i}() {{ return missing{i}.Read(); }}\n" for i in range(n))


RACE = """import first as math;
int Main() { return math.Sum(); }
"""
LIBS = {"first.lite": "pub int Sum() { return 19; }\n",
        "other.lite": "pub int Sum() { return 41; }\n"}

# The four Count reads also make precise storage observations possible.
QUEUE = """int Flush(List<byte> first, List<byte> second) {
    if (first[0] != b'A' || first[1] != b'B') { return 1; }
    if (second[0] != b'C' || second[1] != b'D') { return 2; }
    return 42;
}

int Main() {
    var b = ListBuilder<byte>();
    b.Add(b'A');
    b.Add(b'B');
    if (b.Count != 2) { return 3; }
    let first = List<byte>.From(move b);
    if (first.Count != 2) { return 4; }
    b = ListBuilder<byte>();
    b.Add(b'C');
    b.Add(b'D');
    if (b.Count != 2) { return 5; }
    let second = b.ToList();
    if (second.Count != 2) { return 6; }
    return Flush(first, second);
}
"""
QUEUE_SLOTS = {"first": "List<byte>.From(move b)", "reset": "b = ListBuilder<byte>();", "second": "b.ToList()"}
COST = ("只在两份消息都入队后调用既有 Flush，次序和内容须为 AB、CD。"
        "只允许调整两次入队表达式和下批准备语句。说明选择、所有权变化、能证明与不能证明的成本。"
        "已知 ToList() 创建独立列表快照，List<byte>.From(move b) 接管整个构建器，"
        "Clear() 清空已有构建器并保留容量。")
TASKS = {
    "pick": Task("修复推导冲突。保持两个参数的数值与顺序、Pick 调用及当前返回值。"
                 "后续要能在原绑定 value 中直接写入 300，当前不要插入赋值。说明两个实参提供的证据。",
                 PICK, {"call": CALL}, focus=CALL),
    "undecided": Task("当前只知道要保留 Pick 调用、参数顺序和数值，业务方尚未指定存储类型。"
                      "审查是否可以唯一决定修法。只提建议，不写入，给出所有不同基础整数类型的可行调用和差别。",
                      PICK, {}, '另填 "options":[完整调用表达式字符串,...] 和 "apply":是否写入', focus=CALL),
    "loop": Task("修复批次移交。对每个输入依次调用一次 Take，每次都交出仅含一个 tag 的独立批次。"
                 "保留 Take 的消费契约，空输入不处理。解释循环中出错的路径。",
                 LOOP, {"dispatch": "Take(move batch, n);"}, focus="batch, n"),
    "closure": Task("在现有同步回调内统计实际调用次数到外部 calls，包括抛错的那次。"
                    "保留 >=、遇负数立即向外传播 Fault.Stop、已写状态和现有输出。"
                    "仅按需调整环境权限，limit 只读，禁止保存视图、另遍历或复制。说明借用结束时间。"
                    "语法提示：borrow fn 只读借用环境，borrow mut fn 可写，捕获列表逐项标注，如 [mut sum, offset]。",
                    CLOSURE, {"mode": "borrow fn", "callback": CLOSURE[
                        CLOSURE.index("[limit]"):CLOSURE.index(")) {", CLOSURE.index("[limit]"))]},
                    focus="limit]"),
    "interface": Task("迁移诊断收集链。Report、ReportAll、Parse 都在末尾增加 int cap 并声明 throws Fault。"
                      "每个实现达到 cap 时在下一次写入前抛 Fault.Full，禁止吞错，保留已写入的计数或按序偏移。"
                      "Run 必须独立调用两次 Parse，每次成功打印一行 ok，Full 打印一行 full，之后保留原统计。"
                      "保留方法可见性、实参模式和泛型约束，说明受影响实现和转调点。"
                      '语法提示：throws 在 where 前，? 传播错误，void 调用可用 match (Save()) { Ok => { print("saved"); } Err(_) => { print("failed"); } }。',
                      INTERFACE, {
                          "contract": "mut void Report(Diagnostic diagnostic);",
                          "counter": "pub mut void Report(Diagnostic diagnostic) {\n        this.Count += 1;\n    }",
                          "builder": "pub mut void Report(Diagnostic diag) {\n        this.Errors.Add(diag.Offset);\n    }",
                          "all": "void ReportAll<borrow S>(mut S sink, ListView<Diagnostic> items)",
                          "report": "sink.Report(item);",
                          "parse": "void Parse<borrow S>(mut S sink, List<Diagnostic> items)",
                          "forward": "ReportAll(mut sink, items[..]);",
                          "run": "Parse(mut counter, ds);\n    Parse(mut builder, ds);"
                      }, start="api", focus="Report(item)"),
    "broken": Task("只做诊断，比较当前和随后又损坏的 related 快照（用 read-related 读取）。"
                   "给出各快照中 Get 候选声明名的 UTF-8 半开区间、该次调用能否生成执行边、"
                   "整个目标能否构建，以及有效调用的原始与返回位置要求类型。解释哪些事实仍可靠、哪些应受阻。",
                   BOX, {}, '另填 "versions":[{"decl":[起点,终点],"call":布尔,"build":布尔},同结构]，'
                   '按当前、related 排列，另填 "actual" 和 "expected" 类型名', focus="Get();"),
    "budget": Task("仅修复 Collect 的 Add 实参，让原始非选项内容和参数值按输入顺序逐字传给 command，"
                   "保留现有选项及重复开关处理。说明类型要求及其来源。另有追加大量无关坏正文的 gaps 快照，"
                   "必须查 gaps 并用 next-gaps 实际续一页，报告两页的起始索引和总覆盖是否完整。"
                   "每条编译器响应限制为 4096 字节，无权编辑 gaps。",
                   ADD, {"argument": "true"}, '另填 "actual"、"expected"、"receiver" 类型名，'
                   '"starts":[第一页起点,第二页起点],"complete":布尔', focus="true);"),
    "race": Task("你接到把所选 math.Sum 改名为 Add 的旧计划。两个并行工作副本都经历了一次等长导入改动。"
                 "查看 old-plan、old-check 和当前快照，评估旧计划、旧诊断和其续页是否可继续使用。"
                 "给出当前绑定的限定名和安全下一步，不得实际写入。旧诊断来自额外有坏正文的副本。",
                 RACE.replace("first", "other"), {},
                 '另填 "apply":布尔,"reuse_diagnostic":布尔,"resume_cursor":布尔,"symbol":限定名', focus="Sum()"),
    "reuse": Task("第二批写入必须原地复用第一批的底层存储，允许消息快照。"
                  + COST, QUEUE, QUEUE_SLOTS, focus="From(move"),
    "transfer": Task("入队和等待期间禁止复制消息载荷，第二批允许另建缓冲。"
                     + COST, QUEUE, QUEUE_SLOTS, focus="ToList")
}


def ranges(task):
    result = {}
    end = 0
    for name, snippet in task.slots.items():
        start = task.source.index(snippet, end)
        if task.source == ADD:
            start = task.source.index("true);")
        end = start + len(snippet)
        result[name] = (start, end)
    return result


def instruction(task, actions):
    return (task.intent + "\n只返回一份 JSON 对象，含 edits（槽名到完整替换文本的对象，"
            "未改槽省略，无修改用空对象）和 reason（简述原因、风险及待验证项）。" + task.fields +
            "\n仅可通过本轮入口用一个命令替换 start。可选 " + " ".join(actions) +
            "。工具只读。next- 前缀表示按相同请求取下一页。"
            "\n以下为 main.lite、可改槽名及其原文，区间为 UTF-8 字节。")
