# Windows x64 IO 定向复核

在仓库根目录用 PowerShell 7 运行。下例的 `$source` 指构建该编译器使用的源目录，`$kit` 指与该源码配套的 C1 或后续安装目录。核验安装目录和原文的对应关系由自举清单负责。命令不会修改安装目录。

```powershell
./tools/v08/io/verify.ps1 -Native "$kit/native.exe" -Source $source
./tools/v08/io/probes.ps1 -Kit "$kit/toolchain"
```

第一条用内嵌标准库构建普通 LiteLang 客户端。第二条为独立 C 对照，需要 MSVC、Windows SDK 和当前工作树中与运行库清单一致的 C 原文。新运行写入 `target/v08/IO` 的独立目录。若需要单独构建四份归档，使用 `./tools/setup-runtime.ps1 -Isolated -Destination <不存在的新目录>`，传新目录给第二条命令。

## 调用与失败

- [字段与游标](fields.lite)保留旧的 `BinaryError.OutOfBounds`。新接口以视图起点为零，区分负长、超限、截断和非法 UTF-8。位置与长度都以字节为单位。`ReadTextLE` 一次读完 u32 小端长度和正文，任一步失败都不推进游标。游标不保存输入，调用者应在同一视图上继续读。
- [分段读写](stream.lite)中每次读取取得独立的 `List<byte>`，一块最多 16 KiB。短读仍有数据，空块且 Eof 为真才结束。`io.Read` 拒绝无进度或超出请求的实现。读取底层流后，调用者按已返回的块累计消耗量，无法靠复位游标撤销 IO。
- `io.WriteAll` 同步借用字节视图，返回 Written 和 Code。零表示成功，−1 表示没有进度，−2 表示写入器报告了越界的数量。写入 AB 后复用缓冲写 CD，实际文件须为 ABCD。Flush 只刷新暂存文件。写入或刷新失败后不能提交此前的前缀。
- `fs.CommitReport` 和 `fs.AbortReport` 消费写入器。State 为 0 时未发布，1 时已发布，2 时必须核查目录。Stage 与 Code 记录主操作，CleanupCode 单列清理错误。发布成功后关闭失败仍为 1。旧 Commit 和 Abort 维持单错误签名。[重复移交](consumed.lite)应拒绝第二次消费，并关联第一次移交的字节区间。
- [进程](child.lite)的 Start 为每个作业创建监督线程、独立 Windows Job 和三条管道，复制非空标准输入。返回后可释放 RunSpec。Poll 观察结果是否就绪，Wait 或 Cancel 消费 Child。调用方负责协作通知和宽限，Cancel 执行强制回收。已退出的根进程保留实际退出码。清理预算为 5 秒，回收未确认返回 ProcessError 的阶段 5。只依赖自动析构无法观察清理结果。
- [独立进程对照](async.c)要求两个子进程互相观察启动标记，另验 1 MiB 输入、双向输出、超时后代和取消。首次运行同一树及双向输入后取句柄基线，后续各步严格等于基线。故障注入在实际终止后模拟丢失确认。[系统原语](measure.c)另验 QPC、UTC 纪元两侧与越界、系统随机失败、工作集和已有摘要算法。

## X08 受控实验

[snapshot.lite](snapshot.lite) 用 4,096 条固定记录对照流式文件摘要、全量字节摘要和独立字节数组。每条为 ASCII LIT1、小端 64 位标识、小端 32 位长度 7 与 UTF-8 文本“中😀”。切到 22 或 24 字节、错开一字节都拒绝。格式仅供实验。

保存端复用容量 23 的构建器，每条显式制作独立快照。一次写入共复制 94,208 个字节元素。整文件读回再复制 94,208 个元素。dev 探针核对两者合计，另记文本复制和分配。FileDigest 走固定 65,536 字节暂存区。这里比较的是显式缓冲与复制量，没有测量整个进程的峰值，也没有证明底层地址不变。继续保留显式快照，暂缓引入可逃逸的可变缓冲视图。X05 由 B 独立对照归档，发布前仍需重读并复核格式与摘要。
