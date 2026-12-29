# A13 双端诊断对照

每份源码独立作为 `main.lite` 读入。原例使用 UTF-8、LF 和末尾换行。手写的 `expected.json` 固定原始字节半开区间，表达式各行依次给出起点、终点、状态和候选类型。即使类型可知，标成 `error` 或 `blocked` 的操作也不能产生可用的值。

| 输入 | v0.5.0 差异 | 本版判断及理由 |
| --- | --- | --- |
| copy | Rust 在 [146,147) 报 E0203，缺少 Lite 端的 [79,80) | 关联绑定声明，供调用者判断能否交出所有权。预览不插入复制或移交 |
| moved、boundary | Lite 把 [171,178)、[390,397) 整段成员标为错误。Rust 指向接收者 | E0205 的原因是根绑定失效。接收者为 error，成员值为 blocked，Count 的声明和 int 类型仍可知。两例分别关联 [154,155)、[334,335) 的移交 |
| nested | Rust 的 E0501 和依赖路径指向 [123,168)，Lite 指向 [135,150) | 先计算实参。首个叶子分配是证据，外层构造仅作关联。conditional 再覆盖三层构造和可能不走的分支。禁止 GC 仍须拒绝，表达式自身类型有效 |
| yield | Lite 在 [34,73) 报 E0704，未关联块。Rust 指向 [72,73) | 未供值路径在右花括号结束。关联结果块，阻断初始化，保留已供值分支。不推断默认值 |

在仓库根目录运行。先用同一份源码构建两个自举目标和两个 Rust 程序，验证工具需要 rustc 编译原生工具调用探针。

```powershell
cargo test --locked --test diagnostics06 --bin checker-reference
python -I tools/v06_diagnostics.py --lite target/release/lite.exe --reference target/release/checker-reference.exe --checker selfhost/.lite/checker/checker.exe --native selfhost/.lite/native/native.exe
```

脚本还检查改名、中文、补充字符、CRLF、括号与嵌套。它分别比对两个检查器的完整类型事件 v1 和汇总，再检查默认 v1、显式 v2、修复上下文、陈旧引用、修复预览和构建拒绝。不给 `--native` 时只做检查器和种子侧复核。完整 A13 需要提供该参数。

每次调用在 `target/v06/diagnostics` 的新目录中保存输入、期望、程序摘要、命令、退出码、原始流与差异。探针替代显式选择的 opt、llc 和两种链接器，任何启动都会留下记录。测试只判定这些入口和请求目录中的产物，不代替隔离自举的系统进程跟踪。
