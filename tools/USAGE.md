# LiteLang 0.1.0 for Windows x64

解压整个目录后，在 PowerShell 中运行下面的命令。

```powershell
.\lite.exe --version
.\lite.exe check examples\player.lite --json
.\lite.exe api examples\player.lite --json
.\lite.exe build examples\player.lite --no-gc
.\examples\player.exe
.\lite.exe build examples\cycle.lite
.\examples\cycle.exe
```

`check` 和 `api` 只需要 `lite.exe`。构建还需要 x64 CPython 3.11、MSVC x64 Build Tools 和 Windows SDK。包内 `llvm/` 是供编译器使用的 llvmlite 0.46.0 和 LLVM 20.1.8。可通过 `$env:LITE_PYTHON` 指定 Python 可执行文件。C 运行库源码已嵌入编译器。

成功时编译器返回 0，源码错误返回 1，工具链或调用错误返回 2。构建成功后在源文件旁生成同名 exe，程序可单独复制运行。`.lite/<源文件名>/` 保存 LLVM IR、对象和链接映射。失败时不要运行此前留下的旧产物。

玩家示例输出 `阿青 100 -> 90`。环示例静默退出。给环示例加上 `--no-gc` 应得到 E0501，它指出从入口到共享分配的路径。`--test-runtime` 仅供测试，强制回收并在标准错误输出存活数和分配次数。

语言规则见 [language.md](../docs/design/v0.1.0/language.md)。这是单文件、单线程的首版，尚不支持模块、用户泛型或跨函数传递共享句柄。
