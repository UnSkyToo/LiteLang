# std.random 的复核入口

[实现](../../../std/random.lite)供 C1 及后续版本使用。确定性流仅用于重放测试和基准。系统入口 `FromSystem()?` 返回可保存的 Seed，失败传播 `SeedError.System(code)`。开始探索前保存根种子和计划。重放时优先保存和读取原始输入字节，另行检查是否还能重新生成。历史生成器继续按旧记录回放。

## 调用与代价

[最小客户端](core.lite)以 `Pcg32V1(42u64, 54u64)?` 核对[公开演示六字](https://www.pcg-random.org/using-pcg-c-basic.html)和[参考初始化](https://github.com/imneme/pcg-c-basic/blob/master/pcg_basic.c)。`FromSeed(Seed(42u64))` 固定用 54。算法标识为 `pcg32-xsh-rr/1`、`setseq/1`，流号限 0 至 2⁶³−1，越界报 Stream。两个 u64 字段随 Rng 独占移交，基础字生成无需分配。只读借用可以观察类型，不能推进。[只读反例](readonly.lite)应报 E0202，[移交反例](moved.lite)应报 E0205。

[采样用例](sample.lite)固定每次状态推进。NextU64 先低后高，NextBool 和 NextByte 各耗一个新字，取最低一位和八位。`reject-high/1` 先在 i64 中算跨度 n，拒绝所有大于等于 ⌊2³²/n⌋ × n 的字，再取余。NextInt 左闭右开，空区间报 Range。ChooseIndex 要求正数，否则报 Count。跨度 1 仍消费一个字。Chance 要求 0 ≤ p ≤ q 且 q > 0，否则报 Probability。所有非法参数及 0、1 的确定概率都不消费状态。`fisher-yates-desc/1` 对长度 m 的可写构建器按 m 到 2 的顺序取下标，交换到当前末位。原地交换两个元素值，不保留构建器。

## lite.random/1

[具名流客户端](streams.lite)给出全部输入。[固定记录](vectors.txt)各行用一个 ASCII 空格分隔编号、摘要、State、Sequence 和前两个 u32 原始字。记录本身不包含候选快照或启动顺序。第一至第五行只变用途，第六行只变样本编号，第七与第八行暴露拼接歧义，第九行含 NUL 和两个 u64 最大值。

以不带终止符的 ASCII `lite.random/1` 开始，逐个写入下表七项。标签各占一个字节。文本以 u32 小端字节数开头，随后是原 UTF-8，不做规范化。固定开销 53 字节。元组字节总长超过 int 上限报 TooLarge，缺少必填文本报 Identity。

| 标签 | 值 | 编码 |
|---|---|---|
| 01 | Root.Value | u64 小端 |
| 02 | Purpose | u8，Input 1、Schedule 2、Mutation 3、BenchInput 4、BenchOrder 5 |
| 03 | Project | 非空文本 |
| 04 | Name | 稳定名，非空文本 |
| 05 | Row | 文本，未命名用空串 |
| 06 | Generator | 生成版本，非空文本 |
| 07 | Sample | 从 0 起的逻辑编号，u64 小端 |

Derive 为元组缓冲和摘要分配存储，对原始元组做一次 SHA-256。平台失败保留 Digest(fs.FsError)。摘要以 64 个小写十六进制字符记录。原始摘要前八字节小端读作 State，接着八字节小端取低 63 位作 Sequence。每次 Open 都重新初始化，不读父流。重放保留完整 Identity、实际输入和版本，快照与缩减版本单列。工作者、PID、完成次序和源码摘要不参与派生。

## 开发验证

仓库根、PowerShell 7、Windows x64。令 `$kit` 指向已交接的同代 native.exe 与 toolchain 所在目录。开发版工具分开存放时用 `-Toolchain` 明确指定已交接的工具链目录。下列第一条仅运行独立判据。第二条使用内嵌标准库，串行编译并核对 fast-build、speed、size，禁缓存和追踪 GC。两者都不回写向量。

```powershell
pwsh -NoProfile -File tools/v08/random/reference.ps1
pwsh -NoProfile -File tools/v08/random/verify.ps1 -Kit $kit
```

[独立模型](../../../tools/v08/random/reference.ps1)用 BigInteger、BinaryWriter 和 SHA-256 复算原始字及身份，穷举 256 个值与 256 个跨度。256 映射 10 桶应各有 25 个，拒绝 6 个。直接取余使前六桶各多一个。种子 42 的十次抽样漏掉 0、1、2、8、9。实际客户端以位集合检查这组 X01 反例。真实编译器的排序和查找性质另由 PV 验证。

[原生核对脚本](../../../tools/v08/random/verify.ps1)对照每次启动的完整输出字节和退出码，分别运行单例、正序、逆序和两组作业。每次写入独立的 `target/v08/R/<模式>/<运行号>`，保留主记录、命令、原始输入、首次差异与二进制。双作业验证拆分及顺序独立性，实际并发时序另由 TR 核验。`-SourceProbe` 仅用于缺少新 binary 模块的过渡编译器，临时改成项目导入，并移除平台种子入口。此模式不覆盖 [FromSystem](system.lite) 和正式嵌入。

显式加 `-Experiment` 运行 [X09](experimental.lite)。仅在无具名行的实验样本里用 Row 区分字段。非负权重总和限正 int，抽到总和边界以上的字也计入消耗。检查点记录身份和已抽原始字数，恢复最多重放 4096 字，超过配额拒绝。恢复时间随字数线性增加，未开放原始状态构造，也不支持跨版本恢复。

[系统种子故障探针](seed.c)只在测试翻译单元替换平台读取，验证全零、全一、拒绝访问、无回退及失败时输出槽未被写入。在 x64 MSVC 开发环境从仓库根运行。

```powershell
$dir = (New-Item -ItemType Directory -Path ("target/v08/R/bridge/" + [guid]::NewGuid().ToString('N'))).FullName
cl.exe /nologo /std:c11 /utf-8 /O2 /MT /W4 /WX tests/v08/random/seed.c "/Fo:$dir/seed.obj" "/Fe:$dir/seed.exe"
if ($LASTEXITCODE) { throw "seed probe build" }
& "$dir/seed.exe"
if ($LASTEXITCODE) { throw "seed probe run" }
```
