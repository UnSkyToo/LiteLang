# LiteLang 0.4.0 for Windows x64

解压整个目录后，在 PowerShell 中运行下面的命令。

```powershell
.\lite.exe --version
.\lite.exe check --project selfhost/lite.toml --all-targets --no-gc --json
.\lite.exe api --project selfhost/lite.toml --target parser --json
.\lite.exe context --project selfhost/lite.toml --all-targets --symbol syntax.scanner.Next --intent change-signature --json
.\lite.exe rename --project selfhost/lite.toml --all-targets --symbol syntax.scanner.Next --to Advance --json

foreach ($name in "lexer","parser","resolver") {
    .\lite.exe build --project selfhost/lite.toml --target $name --no-gc
    if ($LASTEXITCODE) { throw "build failed" }
}
.\selfhost\.lite\resolver\resolver.exe --project selfhost/lite.toml --all-targets --count-only
cmd.exe /d /c "selfhost\.lite\parser\parser.exe < selfhost\src\cmd\parser\main.lite > parser.jsonl"
Get-Content parser.jsonl -Tail 1
cmd.exe /d /c "selfhost\.lite\lexer\lexer.exe < selfhost\src\cmd\lexer\main.lite > lexer.jsonl"
$LASTEXITCODE
Get-Content lexer.jsonl -Tail 1
```

`parser` 和 `lexer` 从管道或重定向文件读取最多 64 MiB 的原始 UTF-8 字节。成功返回 0，源码错误返回 1，读写、刷新或容量故障返回 2。解析器以 v2 `Summary` 结束。词法器成功时以 `Eof` 结束，源码错误时以 `Error` 结束。避免用会改动换行或字符编码的文本管道测试。

`resolver` 从参数取得源码文件或项目清单，按文件读取，包含损坏字节的源码不提供绑定。删除 `--count-only` 可查看[名称事件](../docs/design/v0.4.0/events.md)。以上查询和改名预览无需安装构建工具。预览应覆盖 3 个目标、1 处声明和 3 处调用。若只选择 lexer，仅能看到 1 个调用点。写入保护和外部调用者风险见[变更流程](../docs/design/v0.4.0/context.md)。

## 键与静态接口

以下两个程序分别验证有序字典的重复键处理，以及同一借用泛型函数对独占构建器和计数器的写入。两者都静默返回 42。

```powershell
foreach ($name in "lookup","report") {
    .\lite.exe build examples/$name.lite --no-gc
    if ($LASTEXITCODE) { throw "build failed" }
    & ".\examples\$name.exe"
    $LASTEXITCODE
}
```

用 `.\lite.exe fix main.lite --json` 预览可证明的修改。只有显式加上 `--apply` 才写入用户源码。先阅读[迁移规则](../docs/design/v0.3.0/migration.md)，确认传播、访问权限和业务行为。

包内 `std/` 提供匹配此编译器的标准库源码，修改副本不会替换内嵌实现。`selfhost/` 中的自举模块可直接修改和重建。更多协议细节见[事件定义](../docs/design/v0.2.0/lexer.md)。

## 泛型与集合示例

```powershell
.\lite.exe build examples\tree\main.lite --no-gc
.\examples\tree\main.exe
.\lite.exe build examples\tree\sum.lite --no-gc
.\examples\tree\sum.exe
```

第一个程序打印 `42`。将 `ids[1..]` 改成 `ids[2..]` 后，空视图触发显式回退，输出变为 `40`。第二个程序打印 `42 4`。独占构建器完成移交后，原绑定不可再使用。切片是借用，长期保存需显式复制。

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

语言规则见[接口与键](../docs/design/v0.4.0/language.md)、[集合](../docs/design/v0.4.0/collections.md)、[模块](../docs/design/v0.4.0/modules.md)和[迁移清单](../docs/design/v0.4.0/migration.md)。跨函数返回视图或传递共享句柄、其他平台与完整编译器自举仍在本版范围之外。
