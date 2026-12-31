# 宽整数与常量的独立验证

从仓库根用 PowerShell 7 运行。传入由正式 v0.7.0 父代编译器构建的同一份候选源码对应的工具。每次运行使用新的输出目录。平台工具按 [M1 交接](../../../docs/design/v0.8.0/integration.md)准备。

```powershell
$kit = 'C:\kits\candidate'
$out = 'target/v08/N/verify/' + [guid]::NewGuid().ToString('N')
./tools/v08/numbers/verify.ps1 -Checker "$kit/checker.exe" -SyntaxBin $kit -Native "$kit/native.exe" -Toolchain "$kit/toolchain" -Experimental -Out $out
```

- 只传 `-Checker` 和 `-Out` 即可检查 [源码和拒绝语料](../../../tests/v08/numbers/)。每份输入核对明细与 `--count-only`。TSV 的反引号界定手写的诊断范围，按 UTF-8 字节计。环路必须能从两处声明互相定位，跨模块访问私有常量要关联定义位置。
- `-SyntaxBin` 使用独立 lexer 和 parser 检查 [identity.lite](../../../tests/v08/numbers/identity.lite) 的数字原文、范围、角括号和移位。尖括号在词法层保持单独符号，表达式层才组合相邻的同向符号。旧下标开头的 `^` 保留从尾部定位的含义。
- `-Native` 在独立目录按 dev/fast-build、release/speed、release/size 逐个构建，单任务、无缓存、无 GC。每份正例检查退出 0 且双流为空。用 [PCG32 向量](../../../tests/v08/numbers/pcg.lite)核对状态初始化、六个基础字和时间换算。归档包括参数、原始结果及第一处失败。动态陷阱、MIR 和平台调用约定另由 NB 对照。
- `-Experimental` 单列 X07。检查 [未开放的拼写](../../../tests/v08/numbers/x07.tsv)，并用[整数模型](../../../tests/v08/numbers/x07/precision.lite)核对 16 位边界、二进制有效位、舍入到偶数及超出 u64 的结果。此模型只检验转换边界，未实现浮点类型、浮点打印回读、统计、分位数或 ABI。

## 约定与示例

无后缀默认 int。整数的别名在类型池内归一，`Identity<i32>(42i32)` 和 `Identity<int>(42)` 只生成一个实例。按优先级从低到高，比较之上依次是 `|`、`^`、`&`、移位、加减、乘除余、一元运算。位操作保留宽度，`1u8 << 7` 得 128u8，`1u8 << 8` 越界，`1u8 << 1u8` 的移位量不是 int。普通 byte 算术继续提升到 int。无符号取负拒绝。

模块和局部常量需显式类型。检查器用同一快照内的声明编号记值，向后端提供规范十进制整数、0/1、字符码点、字符串或枚举分支名。常量使用点无运行期初始化调用。计算使用 16 个 256 进制槽容纳完整乘积，临时列表和十进制字符串由编译器持有。实现的开发预算为同时求值 64 层、单个初始式 4096 个常量表达式节点、受限字符串 65536 字节。短路跳过求值，仍检查另一侧的类型和表达式资格。普通 `let` 不能授权 `const` 初始化。
