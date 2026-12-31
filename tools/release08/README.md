# v0.8.0 本地成对压缩包复核

此入口在外部审计环境使用，既不执行压缩包里的文件，也不写入安装目录。取得独立核准的 S、V 和打包回执摘要后，在仓库根运行以下命令。需要保留同一轮的 `result.json` 及 `C2/`、`C3/` 中的开发和样例 ZIP。

~~~powershell
python -I -B tools/check_delivery.py --packages $directory --receipt $approvedReport --source $S --verdict $V --require-current
~~~

检查包括两代逐字节比较、逐成员校验、文档相对链接、运行库和生成表、样例包内的编译器与开发包的配对、压缩包内源码与本轮 S 的对应关系。省略 `--require-current` 时，仍按核准的原始 S 验包，另列当前源码的变化。源码快照的边界以 `bootstrap/source.json` 为准。

[主工作区检查](../check_delivery.py)仍使用 `python -I tools/check_delivery.py`。不带目录的历史 `--packages` 分支保留 v0.7.0 完整现场的条件。上面的 v0.8.0 目录复核不会接受上一版的打包回执。只复核两套 ZIP 和已登记源码而不执行 Git 工作区检查时，可用 `tools/release08/review.py` 替换脚本名，其余参数相同。

本地成对包复核只核实档案身份。工具固定返回 `release_authorized=false`。新会话、连续重建、原生对照、故障、性能和回退的判定见[整版验收](../../docs/design/v0.8.0/acceptance.md)和[交接步骤](../v08/boot/README.md)。
