# v0.4.0 · 文件系统、路径和命令行参数

**已批准并实现。** [决策 0024](../../decisions/0024-paths-arguments-and-effects.md)已确定不可变路径、入口参数、只读文件访问和自动副作用推导。

从另一个工作目录运行 `resolver.exe "项目 甲\main.lite"`，应能按[免配置文件模式](../../decisions/0012-minimal-modules.md)加载同目录模块、识别内嵌标准库、保留可复查的来源信息。[项目模式](../../decisions/0025-directory-modules.md)从源码根定位目录模块。两种模式都遵守[项目快照](../../decisions/0023-name-and-symbol-identity.md)的身份边界。

## 从现有程序看缺口

以下是 Windows x64 上的 v0.3.0 实测。临时项目目录名含中文、空格和补充平面字符，启动程序时工作目录为另一个目录。入口含两行，使用 CRLF，含末尾换行，共 50 字节。

```csharp
import math;
int Main() {return math.Answer();}
```

| 实验 | 结果 |
| --- | --- |
| 工作目录的 `math.lite` 返回 99，入口旁边的同名文件返回 42 | Rust 种子构建的无 GC 程序返回 42 |
| 入口旁缺少该文件，或仅有 `Math.lite` | `E0601`，不回退到工作目录 |
| 依赖文件为 UTF-8 BOM、`// 中`、CRLF、非法字节 FF、`MORE` | `E0000` 位于 `math.lite` 的 [11,12)，共 16 字节。旧版另报一条衍生的 `E0604` |
| 把入口路径作为 `parser.exe` 的参数，先给空 stdin 再重定向同一份文件 | 两次均退出 0，汇总分别为 0 和 50 字节。该程序只消费 stdin |
| 声明 `int Main(List<string> args)` | 旧版报 `E0102`，该版本只接受无参入口 |

另用 .NET 11.0.1 和 Rust 1.100.1 读取同一组临时文件。对 `EF BB BF 41 0D 0A 00`，默认 `File.ReadAllText` 的结果转回 UTF-8 得到 `41 0D 0A 00`，`read_to_string` 保留七个字节。对 `41 FF 42`，前者得到含 U+FFFD 的文本，后者返回 `InvalidData`。实测只覆盖上述版本和调用方式。

## 接口

| 入口 | 职责 |
| --- | --- |
| `int Main()`、`int Main(List<string> args)` | 每个程序选一种，均在入口处理错误。参数排除程序名，保留空串、顺序、空格和 Unicode。无参入口不创建参数列表 |
| `std.path` | 不可变 `path.Path`，私有构造。通过 `path.Parse` 校验路径表达，提供显式基准解析、取父目录、文件名和单段拼接。所有操作只处理路径，不访问磁盘 |
| `std.env` | 先提供 `env.CurrentDirectory()`。入口需要时读取一次，将目录作为明确的参数传递 |
| `std.fs` | 先提供 `ReadBytes`、`ReadUtf8`、`ReadDir`。读取函数接收路径，明确报告 I/O 失败。文件由实现临时打开，各出口关闭。写入、删除、进程执行与长期持有的文件句柄另行评审 |
| `std.io` | 保留标准流和已有词法、解析工具的管道用法。解析项目需提供入口，缺少参数时报用法错误，不静默读空输入 |

Windows 入口通过宽字符参数接收操作系统传入的参数，逐项严格转换并构造不可变列表。无法表示为合法字符串时在调用用户入口前明确报错，不用替换字符猜测路径。参数列表包含原始选项和位置参数，`--` 等解释由具体 CLI 负责。不要在诊断中回显整个参数列表。

### 首批签名

以下为接口摘要，省去所在模块内的限定名与函数体。公开错误枚举由调用者穷尽处理或显式映射。`std.fs` 依赖 `std.path` 和 `std.io` 的公开数据类型，单独导入不会触发 I/O。

```text
std.path
  Path Parse(string text) throws PathError
  Path Resolve(Path baseDirectory, Path input) throws PathError
  Path Join(Path parent, string segment) throws PathError
  Path? Parent(Path value)
  string FileName(Path value)
  string ToString(Path value)
std.env
  path.Path CurrentDirectory() throws EnvError
std.fs
  List<byte> ReadBytes(path.Path file, int maxBytes) throws FsError
  string ReadUtf8(path.Path file, int maxBytes) throws FsError
  List<DirEntry> ReadDir(path.Path directory) throws FsError
  bool IsReparsePoint(path.Path file) throws FsError
  string FileIdentity(path.Path file) throws FsError
```

`PathError` 区分无效路径、非法单段和无效基准。`Parent` 到根为 `None`，根的 `FileName` 为空串。`DirEntry` 暴露原名和文件、目录、重解析点或其他类别，排除 `.` 和 `..`，排序由加载者负责。`EnvError` 保留系统错误或无法表示的名称。`FsError` 区分不存在、拒绝访问、错误种类、无效编码、超限、非法上限及其他系统错误，保留系统码或 `io.ByteRange` 等相关数据。上限非负，0 只接受空文件。每次调用交付独立拥有的结果，目录枚举也要在失败或提前退出时关闭句柄。

最后两项用于拒绝链接和检测同一实际文件的多个路径，均计入 `fs.read`。身份只用于本次加载期间的相等性检查。

### 路径、模块与文件身份

把入口参数先转为路径，相对路径相对于启动时工作目录解析。拒绝含糊的驱动器相对路径，例如 `C:main.lite`。单段拼接拒绝空段、分隔符、根路径、`.`、`..` 和内嵌零字节。词法路径相等不保证指向同一文件，链接、重解析点和文件替换需要在访问层单独处理。

模块名先经过语言规则校验。免配置模式的 `math` 对应入口旁的 `math.lite`。项目模式的 `syntax.ast` 对应源码根下 `syntax/ast/` 内的全部直接源码文件。两种模式下 `std.io` 都由受信任的标准库提供者解析。每份快照按需枚举各相关目录一次，按精确名称建立索引，不能让 Windows 的大小写折叠改变模块身份。符号 ID 分配按确定的导入和声明顺序进行，不依赖目录枚举次序。快照还需包含缺失依赖后来出现的情况。

### 读取和失败

- `fs.ReadBytes` 返回 `List<byte>`，按实际读取的字节交付。先验证其成本，再评估专用字节类型。
- `fs.ReadUtf8` 返回拥有存储的 `string`。成功时保持合法 UTF-8 输入的每个原始字节，包括 BOM、CRLF、零字节与 0x1A。非法编码保留首个错误区间和输入总长度，复用 `io.ByteRange` 的语义。允许直接读入字符串缓冲，避免先构造公开列表再复制整份文件。
- 两个调用都显式接收字节上限。解析器先取每文件 64 MiB，另测整个项目的累计成本。达到上限后确认 EOF，超限或部分读取失败不交付残缺内容。通用 API 不应把文件不存在、拒绝访问和空文件混为一谈。
- [名称解析器](resolver.md)使用静态 `SourceProvider` 的 `ListFiles` 和 `ReadSource` 统一目录与只读内存来源。文件模式以入口目录为根，项目模式按[清单](modules.md)定位源码根。仅确定缺失时返回 `None`，空文件返回 `Some("")`。非法 UTF-8 与真实 I/O 错误分别保留原因。已知损坏的模块避免衍生“成员未公开”误报。
- CLI 成功返回 0。缺失导入、不可见声明、非法源码编码等源码诊断返回 1。命令错误、入口无法打开、权限、读取或输出故障返回 2。约定的源码读取上限被突破时，同标准输入超限一样返回 2。

### AI 与成本验证

保留已有标准流 `io` 字段，另用 `effects` 报告可达调用可能触及的外部操作。

| 调用场景 | 摘要行为 |
| --- | --- |
| 带参数的 `Main` 调用 `Run(args)` | 入口标记 `env.args`。单独调用 `Run` 并传入列表，不因此产生该标记 |
| `path.Resolve(baseDirectory, input)` | 显式基准下只计算路径。读取工作目录的调用点另标记 `env.cwd` |
| 磁盘加载器枚举目录并读取依赖 | 具体实例和可达调用方包含 `fs.list`、`fs.read` |
| 内存加载器只查询已有快照 | 不因同一个接口另有磁盘实现而带上文件访问标记 |
| 尚未选定提供者的泛型函数 | 保留对接口方法的依赖，不能用空列表承诺没有外部访问 |

用等内容的磁盘与内存输入对比语义结果，检查内存路径不依赖真实文件，标准库不会被同名外部文件覆盖。

以中文路径、空参数、起始短横线、BOM 和 CRLF、空文件、损坏依赖、截断读取、上限边界、菱形依赖只读一次、目录次序变化和重建快照为验收样例。确认原始字节偏移可直接用于补丁。比较首次读取与重复加载的分配、复制、句柄清理和链接对象。用一个无参纯计算程序确认可选运行库不会无条件进入产物。

[自举路线](../self-hosting.md) · [身份管理](identity.md) · [文档索引](../../README.md)
