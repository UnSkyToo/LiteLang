# 构建驱动需要的标准库

**[决策 0047](../../decisions/0047-driver-standard-library.md)已采纳，v0.6.0 的实现与复核见[验收记录](../../experiments/v0.6.0-windows-x64.md)。** [决策 0046](../../decisions/0046-native-backend-and-bootstrap.md)确定原生构建的方向。以下接口签名是伪代码。保留[不可变路径、入口和副作用](../../decisions/0024-paths-arguments-and-effects.md)、[类型化失败](../../decisions/0007-typed-throws.md)与 [MIR 资源责任](resources.md)。[前置实验](../../experiments/driver-v0.5.0.md)区分现有工具行为与新方案的验收目标。

## 从一次构建决定边界

`src/native.rs` 需要创建目录、写 LLVM 文本、启动工具、读取诊断、验证新产物和发布程序。`src/cli.rs` 还要交付实例清单。真实输入覆盖多兆字节的 IR、目标文件中的任意字节、中文路径、同目标的并行构建和工具退出异常。标准库负责通用 I/O 与资源契约。LLVM、COFF、MSVC、SDK 的选择和构建是否成功由驱动判断。

| 模块 | 首批需要 | 暂缓 |
| --- | --- | --- |
| `std.path` | 复用 `Path`、显式基准和单段拼接 | 隐式字符串转路径、按路径字符串推断文件身份 |
| `std.binary` | 受检、显式端序的字节读取和写入 | 原生记录内存转储、通用序列化框架 |
| `std.fs` | 文件前缀、写入、目录、独占的暂存写入器和临时目录 | 通用文件映射、任意目录树递归删除 |
| `std.process` | 结构化的同步调用、流策略、退出状态和超时 | Shell 脚本语言、任意管道、后台进程通用 API |
| `std.env` | 单项查询、当前程序路径、显式子进程环境 | 隐式枚举全部环境、修改进程全局环境或工作目录 |

原始路径、启动参数与工具输出不能混用编码规则。继续使用现有 `std.io` 的标准流能力。自举生成器在获得文件写入能力前，仍可输出 UTF-8 到 stdout，由外部驱动按字节保存并核对退出状态。

## 1. 复用字节集合，补齐边界明确的二进制操作

```text
fs.ReadBytes(file, maxBytes) -> List<byte> throws FsError     // 已有
fs.ReadPrefix(file, count) -> List<byte> throws FsError
binary.ReadU16LE(data: ListView<byte>, offset) -> int throws BinaryError
binary.ReadI32LE(data: ListView<byte>, offset) -> int throws BinaryError
binary.AppendI32LE(mut output: ListBuilder<byte>, value: int)
```

拥有值用 `List<byte>`，只读参数用 `ListView<byte>`，追加用 `ListBuilder<byte>`。不隐式把文件当文本。复用[现有视图规则](../v0.3.0/collections.md)，不能将借用视图长期存入请求。先绑定读取结果，再借出区间。只读视图不能被工具调用保留到其期限之外。

`ReadBytes` 要求整份文件不超过上限，超限不给残缺文件。`ReadPrefix` 只读至多指定长度，到 EOF 可以更短。读取字段时先验证偏移和剩余长度，不能用会溢出的 `offset + width` 代替边界检查。首版无符号 16 位可无损放进现有 int。更宽的无符号字段先保留原始字节或做明确的受检转换。暂缓为此引入通用指针和整数体系变更。

[实测](../../experiments/driver-v0.5.0.md)中，只为确认 AMD64 的机器字段而读取整个 checker 对象，会在现有实现中复制 1,208,574 个列表元素。前缀接口可减少读取量。验证程序身份、完整性、符号和重定位仍需其他证据。若后续完整读取成为瓶颈，再验证直接读入列表后移交的实现。

## 2. 文件写入与可失败的完成操作

```text
fs.WriteUtf8(path, text, mode) throws WriteError
fs.WriteBytes(path, data: ListView<byte>, mode) throws WriteError
fs.BeginWrite(path, mode) -> FileWriter throws WriteError
writer.WriteUtf8(text) throws WriteError
writer.WriteBytes(bytes) throws WriteError
fs.Commit(move writer) throws WriteError
fs.Abort(move writer) throws WriteError
```

- 新建模式 `CreateNew` 要在最终安装时排他地确认名称未占用，遇到竞争不能覆盖。`CreateOrReplace` 明确允许创建或替换。首版不提供模糊的 `overwrite: bool`，不自动建父目录。建目录用单独的 `EnsureDirectory`。
- 文本写出采用 UTF-8，保留调用者给出的字节，包括已有的 BOM、换行和 NUL。不自动增删 BOM 或转换换行。字节写出不检查文本编码。写入循环处理短写、零进展和关闭失败，不能忽略已提交的前缀。
- 两类入口共用暂存和提交语义。小文件可一次写入，生成多兆字节 IR 时可分段顺序写入。写入器是独占资源，第一次写入失败后禁止把残缺内容提交。`Commit` 和 `Abort` 消耗写入器，失败也不能复用。丢弃未提交的写入器时只尽力撤销，绝不隐式发布。
- 明确区分执行写入、刷新到操作系统、关闭、发布可见和断电持久化。首版不承诺断电持久化。用同卷暂存和平台替换原语，禁止静默降级为跨卷复制再删除。不支持所请求保证时报告错误。失败时报告未发布、已发布或状态待复核，附失败阶段及系统码。
- 保留既有 `FsError` 及其穷尽匹配。写入和提交用独立错误类型。自动清理只能保底，必须检查的关闭或发布错误通过显式调用返回，不能被析构吞掉。

## 3. 每次构建独占临时目录

```text
fs.CreateTempDirIn(parent, prefix) -> TempDir throws TempError
work.Path() -> path.Path
fs.CloseTempDir(move work) throws TempError
fs.KeepTempDir(move work) -> path.Path throws TempError
```

优先把构建工作目录建在目标所在卷的受控目录。随机后缀配合排他创建，冲突重试。路径只用于定位，`TempDir` 代表本次创建的目录及清理责任。仅能由受信任的工厂创建。清理先等待关联进程退出和句柄关闭，再检查目录身份，避免跟随重解析点或删除被替换的外部目录。无法确认时保留现场并报告。显式保留操作把后续管理责任交给调用者。

`FileWriter` 和 `TempDir` 可作为少量受信任的独占资源，由运行库提供释放原语，接入既有 `move` 与清理展开。现有 `src/platform.rs` 对外部参数模式有限制，不能靠添加几个 `std/*.lite` 声明实现。需同步验证受信任来源、两套前端、调用模式、所有权接管、C ABI 和副作用。若暂时只实现内部保管句柄的一次性函数，必须标出分段写入和目录自动清理尚未具备。

## 4. 直接启动程序，区分宿主失败与工具失败

```text
process.Run(spec: RunSpec) -> RunResult throws ProcessError
RunSpec   = executable, args, workingDirectory, environment,
            stdin, stdout, stderr, timeout
RunResult = termination, stdout, stderr
```

调用者传已解析的可执行文件路径、`List<string>` 和单独的工作目录。参数列表不含 argv[0]。每个元素是一个参数，不要求调用者预加引号。空串、空格、尾反斜杠、引号及 Unicode 均须往返。参数、路径、环境名和值中的 NUL 拒绝。默认不通过 Shell、不开启字符串展开。Windows 适配层按支持的目标解析规则编码，显式指定可执行文件。批处理脚本和非标准参数解析器需要单独策略。工具自己的 `@file`、选项与响应文件规则仍由驱动处理。

- 返回 `Exited(code)` 包括非零退出。构建驱动判定该工具是否成功。Windows 退出状态保留全部 32 位，可用封装类型及十六进制显示，不能仅从高位推断崩溃。
- 达到超时且已按约定终止并回收时返回 `TimedOut`，保留可取得的诊断。找不到程序、无法启动、管道故障、等待或终止失败等是 `ProcessError`。超时无法确认回收时不得向调用者报告已安全结束。
- 首版提供同步接口。实现可在内部并发处理管道。构建驱动对工具树需要受控终止时，在 Windows 上可用 Job Object 管理受约束的子进程。不能提供所选终止保证时应明确拒绝或报错。不能因主进程退出就假定所有写句柄已关闭。

## 5. 标准流首先是字节，分别设置保留上限

建议输出策略区分 `Capture(maxBytes)`、`ToNewFile(path)`、`Inherit`、`Discard`。输入支持关闭、已有文件和有界字节数据。构建工具默认关闭无用 stdin。收集输出时，stdout、stderr 分别并行排空，处理 stdin 时也不能阻塞另两路。不能先等进程退出再读满管道。超时覆盖进程等待及收尾，异常时核对回收与清理。

截断只限制保留量，继续排空，并标明是否截断、总量是否已知和保留的字节范围。计量需处理计数溢出。按字节给出捕获结果，文本解码显式选择，截断可能切开 UTF-8 标量。两条管道内部顺序分别保留，不拼造跨流全序。诊断可以只保留一部分。作为构建输入的 LLVM IR 或 JSON 协议必须完整，优先写入暂存文件，超限、短写或解码失败就拒绝进入下一阶段。

## 6. 环境变量和工具发现

```text
env.Get(name: string) -> string? throws EnvError
env.ExecutablePath() -> path.Path throws EnvError
```

缺失返回 `None`，存在但为空返回 `Some("")`。非法名称、系统错误或无法表示的字符串分别保留错误。Windows 上按环境变量名的大小写规则处理重复键，不能让设置顺序悄悄决定结果。

程序启动时读取实际所需的具名配置，传入不可变的工具链计划。对子进程明确选择继承、仅给指定环境或基于选择集覆盖。推荐构建驱动只传确实需要的变量，保留 MSVC、SDK 和临时目录依赖。暂缓全局 `SetCurrentDirectory` 和全局环境修改。工具优先级建议为显式选项、具名配置、发行包位置、受控系统发现。已明确选择的工具失败时不切换实现。

## 7. 把发布状态和副作用交给驱动解释

1. 在单独的规划阶段解析目标、输入快照、工具和输出路径。纯参数组合与实际外部查询分开。`--plan` 若需要查询文件或具名环境，须声明这些读取，不能启动编译工具、写产物或创建工作目录。
2. 在独占目录生成 IR、对象、映射、实例清单、候选 exe，逐项验证本次产物。按准确的工具退出约定判断，不能仅看文件是否存在。旧产物绝不代替本次缺失输出。
3. 以输出目标为单位协调并发发布。发布前复核源码、工具、配置和预期旧版本。临时目录隔离只能避免中间文件互相覆盖，仍需阻止过期构建覆盖较新的成功结果。
4. 需要整体一致的文件集采用不可变版本目录，先完整安装，最后切换一个指向该版本的清单。消费者只读一次清单并使用该版本内的文件，旧代清理须避开活跃读者。保留当前 `main.exe` 直接路径时，先完成所有必需步骤，最后只替换这一个入口。配套报告按构建身份和内容摘要核对。多文件逐个改名没有整体原子性。切换或回读无法确认时要求复查。发布后的清理失败单列，不能误报旧版本仍在使用。
5. 延续 `fs.read`、`fs.list`、`env.cwd`、`env.args`，建议新增 `fs.write`、`fs.publish`、`fs.remove`、`env.read` 和 `process.run`。区分静态可能触发、计划将执行和实际完成。副作用摘要不授予操作系统权限，子程序未受约束的外部操作也不能从父程序摘要自动推知。
6. 失败报告包含目标、阶段、工具身份、输入版本、退出状态、受影响产物、发布状态、清理结果和下一步。对工具参数、环境值、路径和捕获日志按用途裁剪与脱敏。不得把整个环境或凭据放进 JSON、日志或缓存键。构建发布不绕过 `fix`、`rename` 的源码快照与多目标写入保护。

## 建议实施顺序和验收

先把 LLVM 文本交给外部驱动保存，开发不依赖尚未存在的语言能力。并行补二进制读取、受控写入、临时目录、环境查询与同步进程调用。最后让 LiteLang 驱动独立执行从 IR 到目标文件再到链接和发布的流程。已批准的交付范围见[整合规则](integration.md)。

验收覆盖[旧版对照](../../experiments/driver-v0.5.0.md)、同名竞争、不同卷、短写及关闭失败、空输出、两路超限、工具故障、超时回收、目录被替换、重解析点、两个并行构建和清单发布失败。用一个普通数据导出程序验证 UTF-8 与任意字节写入，编译器以外也能复用。核对 `--no-gc`、活动分配与未关闭的系统句柄，不能仅凭分配探针判断句柄已释放。

## 参考接口

- .NET 的 [File.WriteAllBytes](https://learn.microsoft.com/en-us/dotnet/api/system.io.file.writeallbytes)、[临时目录](https://learn.microsoft.com/en-us/dotnet/api/system.io.directory.createtempsubdirectory?view=net-10.0) 与 [ArgumentList](https://learn.microsoft.com/en-us/dotnet/api/system.diagnostics.processstartinfo.argumentlist)。
- Rust 的 [File](https://doc.rust-lang.org/std/fs/struct.File.html)、[Command](https://doc.rust-lang.org/std/process/struct.Command.html) 与第三方 [tempfile](https://docs.rs/tempfile/latest/tempfile/)。
- Go 的 [os](https://pkg.go.dev/os)、[os/exec](https://pkg.go.dev/os/exec) 和 [encoding/binary](https://pkg.go.dev/encoding/binary)。
- Windows 的 [ReplaceFileW](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-replacefilew)、[参数解析](https://learn.microsoft.com/en-us/cpp/c-language/parsing-c-command-line-arguments?view=msvc-170)、[作业对象](https://learn.microsoft.com/en-us/windows/win32/procthread/job-objects)。另见 [.NET 管道阻塞说明](https://learn.microsoft.com/en-us/dotnet/api/system.diagnostics.process.standarderror)。

[后端设计](backend.md) · [构建系统](build.md) · [文档索引](../../README.md)
