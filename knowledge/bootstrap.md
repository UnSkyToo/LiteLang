# LiteLang 0.8.0 随包入口

在已核验的 Windows x64 开发包中运行 `lite --help`、`lite --version`、`lite capabilities --json`。核对工具版本和实际可用操作。下面的 `lite` 指该包根目录的 lite.exe。运行示例时使用独立空目录，保留此可执行文件的绝对路径。

1. `lite learn --topic first-program --json` 给出完整源码、反例和命令。按[首个程序](../docs/guide/README.md)重现报错、定位和修复，再核对进程结果。
2. `lite learn --topic binary-io --max-bytes 4096 --json` 展示按视图读取字节的调用者。用 `lite spec errors.unhandled-call --json` 比较传播和本地处理。
3. `lite learn --id std.binary.ReadU16LE --json` 返回相关规则及文档示例。签名和位置以同包 `lite api std.binary --json --json-version 2` 为准。核对 `lite doc std.binary.ReadU16LE --examples --json`，只对已信任的用例运行 `lite test --doc --example binary.subview --json`，核验输出为 `16961 0 -1 -1` 加 LF。
4. `lite learn --index --json` 查看全部身份及摘要。[规则表](../docs/spec/README.md)说明版本、证据和预算。SDK 的 `knowledge/manifest.json` 只收录固定公共资料，资料不授予执行或写入权限。

查阅资料不需要网络、编译工具或模型。静态检查使用同版编译器和内嵌标准库。链接需要配套运行库、LLVM/LLD、MSVC CRT 和 Windows SDK。缺少链接或运行条件时，记录受阻步骤，保留已经完成的检查。普通用户 EXE 不需要携带这些资料。
