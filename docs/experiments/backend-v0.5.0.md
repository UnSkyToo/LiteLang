# 后端前置实验 · 原生 LLVM 适配、静态运行库与两种链接器

**Windows x64，v0.5.0@2bbf492，已实测。** [v0.6.0 后端](../design/v0.6.0/backend.md)方向已选定。以下实验保留了由 Rust 编写的已编译种子。原生适配器只验证不用 Python 解释器也能走通目标文件生成。静态库重链接和 LLD 对照另做，未变更默认工具链。

## 1. 保持 IR 不变，替换调用 LLVM 的入口

本机在 PATH 和已安装的 MSVC 工具中没有找到独立 `llc.exe`。沿用项目的 llvmlite 0.46.0 所带 LLVM 20.1.8。在临时目录以 MSVC 编译一次性 C 探针，按该版本 [llvmlite 的封装](https://github.com/numba/llvmlite/tree/v0.46.0/ffi)调用本地 `llvmlite.dll`。该探针与 DLL 强绑定，只接受当前种子使用的固定选项。没有测试发行版 `llc`，探针也不是完整的 `llc` 实现。

步骤如下。

1. 校验目标版本，初始化本机目标与汇编打印器，创建独立上下文。解析输入文本，拒绝与 `x86_64-pc-windows-msvc` 不一致的目标。
2. 选用与 `tools/llvm.py` 相同的目标机器设置，优化等级 2、默认代码与重定位模型，不额外运行 O2 模块流水线。设置目标数据布局，验证模块并输出内存对象。检查 AMD64 COFF 机器字段并新建输出文件。
3. MSVC 开发环境就绪后，在该次构建进程内只保留 MSVC 工具和 Windows 系统目录的 PATH。确认按名找不到 `python.exe`、`rustc.exe` 和 `cargo.exe`。`LITE_LLC` 指定上述探针，`LITE_PYTHON` 指向不存在的文件。
4. 将预编译的 `lite.exe`、自举清单和源码复制到实验目录。源码副本起初没有 `.lite`。在含中文和空格的路径下，对四项目标分别执行 `lite build --project selfhost/lite.toml --target <目标> --no-gc --json`。另测 `examples` 中的 add、builder、player、batch 和 cycle，只有 cycle 允许 GC。
5. 对每个自举目标分别比较新旧 `program.ll` 和 `program.obj` 的 SHA-256。另将原版 IR 直接交给探针，所得对象也与原版相同。用重建的独立检查器检查四项目标，73 个文件，零错误、零受阻、未截断。

| 自举目标 | IR 字节 | COFF 字节 | 新旧 IR / COFF |
| --- | ---: | ---: | --- |
| lexer | 173,941 | 31,414 | 一致 / 一致 |
| parser | 783,172 | 177,784 | 一致 / 一致 |
| resolver | 1,465,917 | 334,753 | 一致 / 一致 |
| checker | 5,202,893 | 1,208,574 | 一致 / 一致 |

故障对照使用声明返回 i32 却执行 `ret void` 的输入。探针在解析时退出 2，未留下目标文件。没有把这个解析错误计为 LLVM 验证器对所有错误的覆盖。

**边界。** 这里没有卸载机器上的编译器或解释器。只隔离了构建工具查找环境。仍需要 Rust 编写的种子二进制、临时原生适配器、LLVM 动态库及其依赖、MSVC 和 Windows SDK。没有重新实现语义分析、IR 生成或完整发布流程。正式版建议使用 LLVM 公开接口或官方工具，不发布此私有接口探针。

## 2. 一次构建运行库，分别链接九个程序

把 `runtime` 中的七个 C 模块各编译一次，使用 `/std:c11 /utf-8 /W4 /O2 /Gy /MT`，不开测试探针。用 `lib.exe` 分成两个归档。

- `lite_rt.lib` 包含 core、io、list、table、fs、args 六个独立对象，123,092 字节。
- `lite_gc.lib` 只含 gc，6,808 字节。只向 cycle 的链接命令传入这份库。

同一组程序对象分别用 MSVC `link.exe` 和本机 Rust 工具链随附的 `rust-lld.exe -flavor link` 链接。后者报告 LLD 23.1.5。沿用 x64 控制台、`/STACK:67108864 /INCREMENTAL:NO /OPT:REF /OPT:ICF` 和相同的 CRT、Windows SDK 库环境。单列 LLD 测试，它使用了 Rust 工具链附带的文件，不能据此宣称无 Rust 重建。

| 程序 | MSVC 字节 | LLD 字节 | MSVC 链接映射中的 LiteLang 模块 |
| --- | ---: | ---: | --- |
| add | 140,800 | 150,528 | core |
| player | 148,480 | 157,696 | core、io |
| builder | 144,384 | 153,600 | core、io |
| batch | 142,848 | 152,576 | core、list |
| cycle | 143,872 | 153,088 | core、gc |
| lexer | 172,544 | 182,272 | core、io |
| parser | 276,992 | 286,208 | core、io、list |
| resolver | 394,752 | 403,968 | core、io、list、table、fs、args |
| checker | 1,052,160 | 1,060,864 | core、io、list、table、fs、args |

MSVC 静态归档方案的九个文件与原来直接传入运行库对象时大小相同，未要求 exe 字节相同。两种链接器各九个成品经 `dumpbin /DEPENDENTS` 检查均只列出 KERNEL32.dll。没有将其解读为不依赖操作系统。两套程序中仅 cycle 的链接映射出现 `lite_gc_` 符号。

两套 add、batch 均返回 42，player 输出 `阿青 100 -> 90`，builder 输出 `LiteLang`，后两者与 cycle 均返回 0。两个 checker 的合并自检结果一致。种子对 `cycle.lite --no-gc` 报 E0501。另故意只用基础库重链接已生成的 cycle 对象，MSVC 报 LNK2019，缺失 `lite_gc_alloc`，链接退出 1120，未生成 exe。

### 独立行为对照

两套重链接的工具分别运行同一组 v0.5.0 验收输入。以下验证仍使用 Python 测试脚本和 Rust 参考程序。词法与 I/O 套件还会用种子构建探针。测试工具依赖与用户生成程序的依赖分别统计。

| 语料 | MSVC | LLD |
| --- | ---: | ---: |
| `tools/conformance.py --stress` | 959 / 959 | 959 / 959 |
| `tools/parser_conformance.py --protocol 3` | 300 / 300 | 300 / 300 |
| `tools/resolver_conformance.py` | 73 / 73 | 73 / 73 |
| `tools/checker_conformance.py` | 197 / 197 | 197 / 197 |

## 3. 预编译节省了哪一段时间

固定程序的 `program.obj`，只比较“用 cl 编译所需 C 源码后用 link 链接”和“用 link 链接预编译基础库”。计入进程启动和映射文件写入。每组先预热一次，再交替先后顺序各测 7 次。下列样本按升序排列，单位毫秒。

| 目标和方式 | 中位数 | 7 次样本 |
| --- | ---: | --- |
| lexer，现场编译 | 281.065 | 269.084、277.458、280.735、281.065、282.422、299.301、307.709 |
| lexer，基础库 | 58.674 | 52.892、53.627、56.470、58.674、61.065、62.005、70.182 |
| checker，现场编译 | 621.458 | 601.737、614.740、618.624、621.458、655.421、687.753、807.503 |
| checker，基础库 | 61.406 | 59.727、61.073、61.273、61.406、71.521、183.594、183.674 |

该区间不含读入源码、前端检查、LLVM 生成、一次性建库或应用运行时间。单机小样本只支持优先验证预编译库。两个版本的 LLD 和 MSVC 配置也不代表所有链接器版本的大小或速度。

[后端设计](../design/v0.6.0/backend.md) · [上版验收](v0.5.0-windows-x64.md) · [文档索引](../README.md)
