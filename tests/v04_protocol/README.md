# 名称事件 v1 对照

从仓库根目录运行。两份可执行文件要来自同一版标准库。完整检查使用真实的自举工程，分别选中三个入口，再运行一次全部目标。

```powershell
python -I tests/v04_protocol/test_conformance.py
python -I tools/resolver_conformance.py --reference target/debug/resolver-reference.exe --resolver selfhost/.lite/resolver/resolver.exe --project selfhost/lite.toml --out target/names.json
python -I tools/resolver_conformance.py --replay target/names.json
```

- [手工语料](cases.py) 中的 `exact` 给出完整事件，`required` 和 `forbidden` 固定局部事实。未指定的字段仍参与两端逐项比较。损坏语法的恢复动作和关联位置也在比较范围内。
- [独立校验](protocol.py) 按[事件约定](../../docs/design/v0.4.0/events.md)核对字段类型、原始位置、声明指向、文件归属、排序和汇总。自举工程还检查导入可达性及跨模块调用。检查范围止于名称阶段。
- [驱动](../../tools/resolver_conformance.py) 将程序分别复制到临时目录，清空子进程搜索路径。每端运行两次，第二次倒序创建文件，从含中文和空格的副本外调用。同一端两次的事件输出须逐字节一致。不同端按解码后的字段比较，保留数组顺序。

## 复现差异

在完整命令末尾追加 `--case file-alias` 可只跑一个用例。可以多次指定 `--case`。报告中的 `selected` 记录筛选，`complete` 表示选中的用例全部运行结束，放行需同时满足未筛选、运行完整和 `ok=true`。

失败先看 `cases[].failures`。两端或手工期望的事件不同时，`first_difference` 给出从零开始的事件下标、字段路径和两条原记录。`cases[].files`、`standard_library` 及运行记录的 `stdout`、`stderr` 用 SHA-256 索引报告里的 `zlib_base64`。先按 Base64 解码，再用 zlib 解压，即可得到原始字节。超时或超过输出上限时只保留已捕获的前缀，整轮判失败。

`--replay` 读取报告中的输入、期望和输出，用当前校验代码重新判定，不启动可执行文件。验证编译器修复时需重新跑对照命令。报告含源码全文，分享前请检查内容。
