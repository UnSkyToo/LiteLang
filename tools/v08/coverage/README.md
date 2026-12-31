# A30 覆盖与 X04 影子选测

开发验证入口，验收边界见[测试规则](../../../docs/design/v0.8.0/testing.md)和[清单](../../../docs/design/v0.8.0/acceptance.md)。从仓库根在已准备 Windows x64 链接环境的 PowerShell 7.4+ 中执行，$lite 指向本轮完整编译器。每次验证独占一个新的 target/v08/COV 子目录。脚本打印目录，保留构建回执、映射、预期、实际输出和失败现场。

~~~powershell
./tools/v08/coverage/verify.ps1 -Lite $lite -Profile dev
./tools/v08/coverage/verify.ps1 -Lite $lite -Profile release
./tools/v08/coverage/shadow.ps1 -Lite $lite
./tools/v08/coverage/shadow.ps1 -Lite $lite -Instrument
~~~

日常入口为 `lite test --coverage`。测试计划生成器向完整驱动传 `build --coverage --mir-opt off --no-cache`，每例单独启动程序，首个实参为用例 ID，工作目录必须是新目录。单目标插桩构建拒绝混用运行库统计、计划、其他发射模式与 MIR 折叠。程序退出时只发布一次，不能覆盖已有文件。普通程序没有探针数组或覆盖写入入口。插桩程序每个点静态占一字节，重复命中保持 1。清理、标准流和 GC 关闭完成后另写报告，失败不修改原退出码。

## 核对一个用例

1. 关联同一次尝试保存的测试状态、目标、构建记录和程序旁的 `instances.json`。测试运行器在回收工作目录前调用 `coverage.Collect`，归档原始 `lite.coverage` 和 `lite.coverage/1` 摘要。摘要中的文件名表示采集时的逻辑名称，归档按尝试编号区分。
2. 原始文件为 UTF-8、LF 结尾，依次为 `LLCOV1`、映射整文件的 SHA-256、长度等于 `coverage.count` 的 0/1 串、用例 ID 和 `END`。仅对状态为 passed 或 failed、身份匹配、完整且入口命中的报告解释 0 为未命中。崩溃、取消和缺报告为 uncollected，错版、错例或损坏为 blocked。两种缺口都不返回命中数和未命中数。读取上限为报告 16 MiB、映射 128 MiB。
3. 第三行第 i 个字符对应 `coverage.points[i]`，从 0 开始。file 索引指向 `coverage.files` 的路径和编译输入摘要，start、end 是原始 UTF-8 半开区间，line 从 1 开始。instance 关联本次映射中的具体实例、所属类型和方法实参。line 行按文件和可执行起始行合并，用 instance=-1 和行首空区间表示。多行函数内部空白不会因函数入口执行而自动命中。
4. kind 区分 function、region、line、branch、short_circuit、match、propagate 和 cleanup。skip 与 rhs 分别表示跳过与开始执行右侧。cleanup 记录执行到清理指令，条件释放仍可能无需释放资源。静态可证明没有对应执行边的决定列入 `coverage.unreachable`。摘要 hits、misses 是探针个数，各种语义单位分别按 kind 读取。不同映射的局部编号不能合并。

[边用例](../../../tests/v08/coverage/edges.lite)比较真实输出、退出码、陷阱与临时目录回收。独立[读取器](../../../tests/v08/coverage/reader.lite)验证错例、截断、错映射、损坏位及崩溃等反例。开发期可通过 `-Reader` 单独传已由当代工具编译的读取器，完整复验时省略该选项以重新编译。GC 对照使用 [cycle.lite](../../../examples/cycle.lite)。定向脚本不代替完整 runner 或自举验收。

## X04 的范围

影子实验从 [ReportLess 源码](../../../selfhost/src/semantics/check/report_order.lite)提取真实比较函数，给变体改名并将末项比较从小于改成小于等于。分别在两份实例图反向遍历到[六个用例](../../../tests/v08/coverage/order.lite)，按名称取预测并集后仍执行全部用例。插桩轮还核对实际函数命中。相同键与只改 Row 的两个方向应检错。文件缺失后出现、等长等时的内容变化单独验证候选失效。该实验不向测试运行器提供跳测或复用能力，仅对这组输入给出结论。
