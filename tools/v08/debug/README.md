# M7 Windows x64 原生复核

这是 A58/A59 的外部验证工具。使用本机 Python 3.11 以上和仓库里的历史二进制判据。所有样例由指定代的 `install/lite.exe` 构建。工具只读取已交接的阶段目录，另在 `target/v08/NB/debug/<运行号>` 写副本、临时锁、原始输出与报告。

## 输入

`--inputs` 指向独立核准的原始语料根。保留以下相对位置与原始字节。

- `tests/v06/debug/{main,left,right}.lite` 提供多文件调用、Unicode 和故障位置。入口副本使用历史判据的中文文件名。
- `examples/batch.lite` 与 `examples/cycle.lite` 分别验证普通资源与追踪式 GC。
- `tests/v08/debug/msvc.json` 固定本机 MSVC 14.52.37025 x64 链接器和配套文件摘要。系统库与 LLVM、运行库由阶段记录和独立的子代锁核对。

读取清单可用 `python -I -B tools/v08/debug/verify.py --inventory --inputs .`。批准前审查逐项摘要。当前预演输入的汇总 SHA256 为 `8c0144434fbbb949f69f74134d71fcda7a14fd9b29333bb5519423160799fa2f`。正式运行时由 G 传入已核准的摘要，避免从待验目录自动取得授权。

## 重放

从仓库根启动。阶段目录须保留原构建位置、`record.json`、`child.lock`、`install` 以及各项原始产物。正式调用示例中的变量分别来自 G 核准的两个阶段目录、两份记录 SHA256、同一输入清单 SHA256、语料根和独立核准的语料汇总 SHA256。

```powershell
python -I -B tools/v08/debug/verify.py `
  --c2 $C2 --c2-sha256 $C2RecordHash --c3 $C3 --c3-sha256 $C3RecordHash `
  --source-sha256 $SourceHash --inputs $Inputs --inputs-sha256 $InputsHash
```

仅复验指定的 sdk02 C2 预演时使用下列命令。此模式拒绝其他记录及 C3 参数。

```powershell
python -I -B tools/v08/debug/verify.py --pilot --c2 target/v08/G/pilot/sdk02/C2 --c2-sha256 714871d6bb75613a8139ced89651e7f3ff784b8973fbf822e2d77d41b51ae80e --source-sha256 4cff58c690c2190e1c1f06a997c3c8128ce8b9fbf2fb476d3aa1c950565e9f82 --inputs . --inputs-sha256 8c0144434fbbb949f69f74134d71fcda7a14fd9b29333bb5519423160799fa2f
```

## 读报告

- 返回 0 时核对 `report.json` 的 `passed` 与 `pilot`。失败返回非零，保留 `first-difference.json`、已执行的命令、预期退出和原始双流。保留整目录，另开新运行号重试。
- 每代核对阶段产物的原始摘要、COFF 代码、map 入口、映像基址与 PE 地址。对照代码只跳过由 COFF 重定位表指明的链接器写入位置。字节复现比较始终使用原件。
- 指定 LLD 和 MSVC，分别核对 dev、release/speed、release/size 的实际命令、普通运行库与探针、GC、禁止 GC 的失败、带行号与无符号构建。MSVC 使用驱动已有的隔离副本机制。验证原件与依赖摘要、实际命令的隔离路径和回收结果。
- PDB 独立核对 GUID、age、机器类型、原始源码校验和、C13 行表、入口地址和优化内联记录。记录原始 map、PDB 首差。带行号 EXE 的变化只允许位于时间戳与 RSDS GUID 字段。其余稳定产物须字节一致。
- 本工具不代替自举链审计、归档检查、完整历史兼容集、交互调试器或性能评估。
