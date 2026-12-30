# 标准库数据处理、流式摘要与迭代

**[决策 0056](../../decisions/0056-data-processing-and-iteration.md)已选定七项方向，新增接口尚未正式实施。** 延续[编译器数据库](../../decisions/0055-compiler-database-and-identities.md)和[滚动自举](../../decisions/0052-bootstrap-handoff-and-default.md)。新接口使用候选名称，能在 v0.6.0 上运行的原型及测量见[前置实验](../../experiments/data-processing-v0.6.0.md)。

## 1. 按输入、输出和调用者责任组织能力

| 层次 | 本版建议 | 由哪个调用点验证 |
| --- | --- | --- |
| `std.binary` | 保留明确端序与受检访问，新增游标、分段写入和有界字段 | [对象与可执行格式](../../../selfhost/src/driver/formats.lite) |
| `std.hash` | 对相同原始字节提供一次性及分段摘要 | [制锁](../../../selfhost/src/driver/lock.lite)和工作区输入 |
| 集合与视图 | 明确容量单位、批量追加、借用、快照与移交 | [MFreeze](../../../selfhost/src/backend/mir_helpers.lite)与控制流合流 |
| `std.seq` | 具名算法、短路查询、写入目标及小型迭代试验 | 诊断筛选、符号查找与依赖扫描 |
| 编译器内部 | 声明键、领域、版本、规范顺序、指纹的观测范围与失效 | [查询依赖](incremental-queries.md) |

通用库不能决定哪些声明等价，或把某种布局和排序作为语言默认。首个调用点先用前一代支持的 LiteLang 源码模块验证。新 `std` 入口要同步检查装载、嵌入、锁文件、平台桥、两个前端和两条生成路径。增加新标准模块本身也会改变可装载的模块集合，不能假定旧种子已经包含它。

## 2. 有状态的原始字节摘要与有边界的语义编码

保留 [fs.TextDigest 和 fs.FileDigest](../../../std/fs.lite) 的现有输出。`runtime/write.c` 已用系统提供的 SHA-256 增量处理文件，每次最多读取 64 KiB。新需求是让调用者在构造数据时直接分批喂入摘要，避免拼出整份字符串或先写临时文件。候选接口如下，均未实现。

```text
hash.BeginSha256() → Sha256Builder throws HashError
state.AppendBytes(ListView<byte>) throws HashError
state.AppendUtf8(StringView) throws HashError
hash.Finish(move state) → Digest256 throws HashError
digest.ToHexLower() → string
```

- 以受信任工厂建立独占状态。追加时同步读取借用区间，不能保存借用，调用后允许复用原缓冲。成功结束后交出独立摘要，失败也消费状态。追加失败后只可清理，不得以残缺前缀报告成功。早退和未结束的状态自动清理，不引入追踪 GC。
- 原始摘要不关心调用分块。对同一串字节，整段、逐字节和任意切块应得到相同结果。UTF-8 视图必须满足现行边界，任意切分走字节接口。空输入、空片段、NUL、跨缓冲的多字节字符、句柄失败和重复结束均需测试。
- 编译器自己定义领域、格式版本、字段标签或固定次序、可变长度、可选值标志和集合顺序。先把语义字段写成确定的字节流，再送入相同的摘要接口。不要在每次 Append 时自动加长度，否则一次底层写入被拆成两次就改变了结果。
- 旧版 `StdDigest` 按固定顺序拼接标准模块原文。切换到流式实现时先保持同一字节序列和旧锁。增加模块名和字段边界属于新的编码版本，显式迁移。集合查找使用既有 Key 机制，小型结果直接比较，持久化或大型摘要另行选择，缓存命中不授予写权限。

## 3. 受检二进制读写

扩展现有 [std.binary](../../../std/binary.lite)。保留绝对偏移读写，首批建议小端 i32、u16、单字节和长度前缀 UTF-8。外部格式要求其他字节序时再补同名端序变体。禁止按宿主结构体内存原样写出。长度按字节计算，避免把字符个数、容器容量与实际有效字节混用。

```text
binary.ReadI32LE(bytes, offset)                  已有
binary.AppendI32LE(mut bytes, value)            已有
binary.ReadNextI32LE(bytes, mut cursor)         候选
binary.ReadUtf8(bytes, mut cursor, maxBytes)    候选，返回独立字符串
binary.ReadRange(bytes, mut cursor, maxBytes)   候选，返回区间，调用方从原列表借用
```

游标只保存位置与限额，视图在调用时传入。单个字段先校验长度、余量、编码和预算，成功后再推进。失败保留该字段开始的位置。负长度、截断、超限和无效编码须可区分。先检查剩余容量再计算终点。被截断的外部输入不得触发未受控下标访问或巨额预留。首版允许格式内的长度限于非负 int。超出范围明确拒绝。

先让同一套编码规则服务字节列表、文件与摘要。可以用静态接口和借用泛型试验少量写入目标，必须明确写入失败及部分输出，避免为了序列化引入反射或动态分派。允许分批提交给摘要，禁止为每个整数都构造中间列表。

## 4. 容量管理沿用现有契约

[列表](../v0.3.0/collections.md)、[字典与集合](../v0.4.0/collections.md)的 `Reserve(n)` 表示**至少 n 个元素的总容量**，不缩小、不改变 Count。新增时优先提议 `ReserveAdditional(n)`，等价于受检的 `Reserve(Count + n)`，名称要保留两种单位的差别。字符串构建器另用 `ReserveBytes` 表明以 UTF-8 字节计数。批量追加时先校验来源与总量。容量不能赋予访问尚未初始化的槽的权限。

已知结果数量可一次预留。过滤后大小不确定时不默认按输入长度为每个结果预留。估算只用于性能，必须有上限。清空后保留容量利于重复写入，移交时也可能带走过多剩余容量。先记录扩容、容量、峰值与长期驻留，再评审主动压缩。现有运行库分配失败可能致命，尚无法承诺可恢复的 `TryReserve`。

## 5. 低复制访问让调用方能看出代价

- 同步读取用 `list[a..b]`、`StringView`、`TryGetView`。区间视图避免整段复制，下标仍按值取得元素。大记录和含资源字段的访问另测。遍历构建器期间不得对来源扩容、清空、移交或产生冲突写入。
- 独立持有用 `Slice`、`ToOwned` 或 `ToList`。完整交接用 `List<T>.From(move b)`。字段属于独占对象时优先整体解构并核对全部字段，保持部分移动禁令。
- 优先补写入端按视图追加字节或文本的接口，让调用方无需先生成拥有值。追加仍要将数据写入目标，不承诺任意操作零复制。保存长期数据时必须取得所有权。
- [MFreeze](../../../selfhost/src/backend/mir_helpers.lite) 可试用移交。[MIR 合流](../../../selfhost/src/backend/mir_flow.lite) 需要核对旧状态与后续修改是否同时存在，不得机械替换快照。用[缓冲区复用](../../experiments/queue-buffer.md)验证延迟消费、存储归属与清理。

## 6. 给迭代器一个小而明确的试验边界

首版保留现有内建 `foreach` 的顺序、借用与控制流规则。对有限集合先提供同步访问，使用命名的 `VisitWhile` 表示回调 true 继续、false 停止。也可以选择一个两分支枚举改善可读性。停止后不再访问后续元素，回调不逃逸。需要恢复读取或组合多个来源时，试用 `mut T? Next()` 的静态接口。普通结束后重复调用依旧返回 None。依赖可失败输入的遍历不能将 I/O 故障折成 None。

[拉取原型](../../experiments/data-processing-v0.6.0.md)只保存位置与上限。不能由此推出可以保存 `ListView<T>` 或借用回调。暂缓任意自定义 foreach、生成器状态机、可逃逸借用和异步迭代。已有 `yield` 负责退出当前结果块，不复用为挂起迭代器的语义。

## 7. 先提供可预测的序列算法

建议 `std.seq` 先做 `Any`、`All`、`Find`、`VisitWhile` 和少量明确写入或形成新集合的函数，例如 `FilterInto`、`MapToList`。普通只读谓词仍可能有副作用。约定输入顺序、调用次数、空输入结果、第一次命中、可失败回调的退出路径及已经写入的前缀。`Map<T,U>` 在上下文不充分时显式指定两个实参，沿用现有推导规则。

一个需要早停的查询应保证没有后续回调。一个承诺生成全部结果的操作必须执行必要的后续调用。将两步改成一次遍历之前，须证明次序和错误行为允许。暂缓 LINQ 查询表达式、持有任意闭包的惰性链、自动重复枚举、隐式物化和查询提供者。优先把一段真实编译器循环改写为普通代码，再判断链式语法是否值得引入。

## 放行与依据

先比较旧种子可执行的原型和手写循环，再单独验收新运行库能力。固定同一批输入，核对原始输出、失败位置、遍历顺序、回调与清理、分配、峰值、exe 体积和禁用 GC 的链接依赖。新平台能力通过自举兼容验证之前，不放入前一版必须直接编译的必要路径。

- .NET 的 [IncrementalHash](https://learn.microsoft.com/en-us/dotnet/api/system.security.cryptography.incrementalhash)、[BinaryPrimitives](https://learn.microsoft.com/en-us/dotnet/api/system.buffers.binary.binaryprimitives)、[List 容量](https://github.com/dotnet/runtime/blob/main/src/libraries/System.Private.CoreLib/src/System/Collections/Generic/List.cs)和 [Where](https://learn.microsoft.com/en-us/dotnet/api/system.linq.enumerable.where)。
- Rust 的 [Hash 可移植性](https://doc.rust-lang.org/std/hash/trait.Hash.html)、[Vec](https://doc.rust-lang.org/std/vec/struct.Vec.html)、[迭代器](https://doc.rust-lang.org/std/iter/)和生态库 [sha2](https://docs.rs/sha2/latest/sha2/)。
- Go 的 [hash.Hash](https://pkg.go.dev/hash)、[encoding/binary](https://pkg.go.dev/encoding/binary)、[slices.Grow](https://pkg.go.dev/slices#Grow)和 [iter](https://pkg.go.dev/iter)。

[前置实验](../../experiments/data-processing-v0.6.0.md) · [数据库设计](compiler-database.md) · [文档索引](../../README.md)
