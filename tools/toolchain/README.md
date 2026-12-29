# Windows x64 工具链准备与核验

在源码根目录用 PowerShell 7 运行。开发包使用者直接使用包内 `toolchain/`，另备 x64 MSVC 链接环境、CRT 静态库和 Windows SDK。默认使用 MSVC，LLD 对照仍需要 CRT 与 SDK。只有准备预编译库时需要 C 编译器。

```powershell
.\tools\setup-llvm.ps1
.\tools\setup-runtime.ps1
```

- [LLVM 准备脚本](../setup-llvm.ps1)取 [LLVM 20.1.8 官方发行版](https://github.com/llvm/llvm-project/releases/tag/llvmorg-20.1.8) 中的 `clang+llvm-20.1.8-x86_64-pc-windows-msvc.tar.xz`，939,541,912 字节。使用 Windows 自带的 curl 和支持 xz 的 tar，按固定 SHA-256 先验归档、再验各文件。只在准备工作区时下载，缓存为 `target/v06/llvm/llvm.tar.xz`。用 `-Offline -Archive <路径>` 指定已有归档。损坏的输入会失败。只需复核已安装工具时用 `-Offline`，无可用缓存且缺工具时也会失败。
- [运行库准备脚本](../setup-runtime.ps1)使用 x64 MSVC 开发环境，未加载时通过 vswhere 查找。工具必须支持 `/experimental:deterministic`、`/pathmap` 和归档 `/Brepro`。每个 `runtime/*.c` 独立编译，两次都用 `/MT`，探针增加 `/DLITE_TEST`。源码、头文件变化后重新运行，再复核并更新项目工具链锁。不要在打包期间更新工具链。
- 两个脚本默认写入 `target/toolchain`，也可指定相同的 `-Destination`。开发包将该目录放在编译器旁。不要包含下载缓存、测试工具、种子副本或编译中间文件。旧版 Python LLVM 目录不参与这两步。

## 交付内容

| 位置 | 用途 |
| --- | --- |
| `bin/opt.exe`、`bin/llc.exe`、`bin/lld-link.exe` | 前后验证及模块流水线、AMD64 COFF、独立链接对照 |
| `bin/llvm.txt` | 固定版本、三元组、布局、归档来源、导入 DLL 名、工具和声明摘要 |
| `lib/lite_rt.lib`、`lib/lite_gc.lib` | 基础库和可选追踪库。无 GC 构建只向链接器提供前者 |
| `lib/lite_rt_test.lib`、`lib/lite_gc_test.lib` | 仅探针使用，同一种构建不混用两套库 |
| `lib/runtime.txt` | ABI、SDK 和 MSVC、编译参数、输入及对象摘要、库成员和库摘要 |
| `licenses/` | [LLVM](licenses/LLVM.txt)、[LLD](licenses/LLD.txt) 及[第三方声明](licenses/THIRD-PARTY.txt)。随工具一起分发 |

上游来源见 [LLVM 许可](https://github.com/llvm/llvm-project/blob/llvmorg-20.1.8/llvm/LICENSE.TXT)、[LLD 许可](https://github.com/llvm/llvm-project/blob/llvmorg-20.1.8/lld/LICENSE.TXT)、[Windows 构建配方](https://github.com/llvm/llvm-project/blob/llvmorg-20.1.8/llvm/utils/release/build_llvm_release.bat)和 [libxml2 2.9.12 许可](https://github.com/GNOME/libxml2/blob/v2.9.12/Copyright)。第三方声明按上游源码路径列出，文本采用 UTF-8 和 LF。更新版本时一起复核构建选项、附加版权声明和实际依赖。

## 复核工具与运行库

将 v0.5.0 Windows x64 开发包解压到 `target/v06/seed` 或用 `-Seed` 指向已有解压目录。用 [run.ps1](../../tests/toolchain06/run.ps1) 执行独立工具验证。

```powershell
.\tests\toolchain06\run.ps1 -RebuildRuntime
```

历史种子在独立目录准备真实 lexer 和 cycle 模块，显式指定官方 llc。验证链只取对应 IR，重新执行 opt、llc、链接和程序。行号夹具给旧 IR 的 `Main` 与 `RunLexer()` 调用补入 CodeView 元数据。用工作区专用的 `llvm-pdbutil.exe` 和 `llvm-symbolizer.exe` 核对 PDB 标识、行表与地址。另查实际导入、链接库和 GC 探针，注入损坏 IR、错误三元组、错误对象架构及缺库。加 `-RebuildRuntime` 还会在两个新目录独立重编并核对对象与归档摘要。

每次写入 `target/v06/llvm/check-<唯一标识>`，查看 `summary.json`、`commands.jsonl`、分步原始双流与 `.map`。完整的 LiteLang 发射器、驱动、发布失败保护和隔离重建须按版本验收清单另验。
