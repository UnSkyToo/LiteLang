# LiteLang 0.2.0 for Windows x64

解压整个目录后，在 PowerShell 中运行下面的命令。

```powershell
.\lite.exe --version
.\lite.exe api std.io --json
.\lite.exe api selfhost\scanner.lite --json
.\lite.exe check selfhost\lexer.lite --json --no-gc
.\lite.exe build selfhost\lexer.lite --no-gc
cmd.exe /d /c "selfhost\lexer.exe < selfhost\lexer.lite > lexer.jsonl"
$LASTEXITCODE
Get-Content lexer.jsonl -Tail 1
```

词法器从管道或重定向文件读取最多 64 MiB 的原始 UTF-8 字节。成功返回 0，最后一条事件为 `Eof`。源码错误返回 1，最后一条为 `Error` 并给出原始字节区间。读写、刷新或容量故障返回 2。避免用会自动改动换行或字符编码的文本管道测试。

包内 `std/` 提供匹配此编译器的标准库源码，修改副本不会替换内嵌实现。`selfhost/` 中的两个模块可直接修改和重建。更多协议细节见[事件定义](../docs/design/v0.2.0/lexer.md)。

## 首版兼容示例

```powershell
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

语言规则见 [language.md](../docs/design/v0.2.0/language.md)。本版支持同目录模块和内嵌标准库。用户泛型、跨函数返回视图或传递共享句柄、其他平台与完整编译器自举尚未实现。
