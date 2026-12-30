# 从接口查询到可执行示例的重放实验

**Windows x64，v0.6.0@5593cf4 实测。** 开发包 SHA-256 为 `f0fc2e008a704a830c91d7ff44cb5e1b344743d8218255e95b2f6fb86a33287c`。在独立临时目录用随包工具、LLD、MSVC 14.52.37025 和 Windows SDK 10.0.26100.0 的链接库测试。没有修改发行包、标准库和编译器。[语言文档与 AI 学习接口](../design/v0.7.0/documentation.md)已选定方向。以下 JSON 是手工整理的实验样例，重放由外部测试程序完成，尚无正式学习协议或通用文档运行器。

## 1. 从实际声明取得签名

```powershell
lite.exe api std.binary --json --json-version 2
```

一次响应 2358 字节，覆盖完整且未分页截断。[ReadU16LE](../../std/binary.lite) 名称位于 std.binary 原文 [46,55)。读取参数和结果如下。

| 项目 | 当前证据 |
| --- | --- |
| data | 只读 ListView<byte> |
| offset | 只读 int |
| 返回 | int |
| 失败类型 | binary.BinaryError |
| 该模块的 BinaryError | 唯一分支 OutOfBounds |
| requires_gc | false |

签名来自工具。相对视图的零基字节偏移、读两个字节的小端顺序、可表示范围和具体越界条件由源码与样例佐证。`-1` 是下面示例选择的返回约定，库本身通过 throws 报错。

## 2. 可运行的最小案例

`main.lite`，UTF-8、无 BOM、LF 结尾，共 440 字节。字节半开区间 [82,112) 对应 `binary.ReadU16LE(data, offset)`。

```lite
import std.binary;

int Read(ListView<byte> data, int offset) {
    return match (binary.ReadU16LE(data, offset)) {
        Ok(value) => value,
        Err(error) => match (error) {
            binary.BinaryError.OutOfBounds => -1
        }
    };
}

int Main() {
    let bytes = [b'\x34', b'\x12', b'\xFF'];
    print($"{Read(bytes[..], 0)} {Read(bytes[..], 1)}");
    print($"{Read(bytes[..], 2)} {Read(bytes[..], -1)}");
    return 0;
}
```

命令用程序名简写。另将两个 build 命令的 dev 分别替换为 release。只执行成功构建返回的本次 JSON output。

```powershell
lite.exe check main.lite --json --json-version 2
lite.exe type main.lite --span 82..112 --why --max-bytes 4096 --json
lite.exe build main.lite --no-gc --profile dev --debug none --linker lld --no-cache --reproducible --json --json-version 2
native.exe build main.lite --no-gc --profile dev --debug none --linker lld --no-cache --reproducible --json --json-version 2
```

类型查询响应 2183 字节，未截断，定位到与 api 一致的声明，调用有效，错误处理方式为 match。独立期望按 `0x12 × 256 + 0x34` 和 `0xFF × 256 + 0x12` 计算。第三个偏移处仅余一个字节，第四个偏移为负。四次运行退出 0，stderr 为空，stdout 共两行，末尾 LF。

```text
4660 65298
-1 -1
```

仅把 `=> -1` 的结果改为带前导空格的 ` 0`，保持文件长度和调用坐标不变。检查通过，类型查询仍指向同一声明，四次运行退出 0，但第二行全部变为 `0 0`。只执行编译或只比较退出码都会放过这处改动。

### 注释单独变化

在原始 Read 前放入 `/// Reads two bytes. Returns -1 on a short view.` 并将 Read 声明为 pub，随后仅把注释里的 `-1` 改成 ` 0`。两次 `lite.exe api main.lite --json --json-version 2` 的 snapshot 不同，result 相同，没有输出这条文档说明。当前接口能提取签名，并不会验证这句自然语言。未来文档、索引、语义结果和运行证据需要分别判断是否过期。

## 3. 反例必须因预期原因失败

```lite
import std.binary;
int Main() {
    let bytes = [b'A', b'B'];
    return binary.ReadU16LE(bytes[..], 0);
}
```

v2 check 给出 E0801，原因 unhandled_error，阶段 type。两端 dev 构建都拒绝这段代码，主位置均为 [73,103)，关联 std.binary 的 [46,55)。native 入口的诊断字段少于 lite check，重放只对它实际提供的证据作断言。修复建议为 requires_context，应用需要决定就地处理、向外传播还是映射业务错误。

用当前 check 返回的 diagnostic_ref 调用 `lite.exe explain main.lite --diagnostic <ref> --json`，得到错误调用和声明信息。解释请求退出 1，`behavior_verified` 为 false。将文件换为第 2 节的正常源码后再用旧引用，退出 2 且原因为 stale_reference。离线样例不能携带可长期使用的修改授权。

另一个反例把第 2 节的整个 Err 分支改成 `Err(binary.BinaryError.OutOfBounds) => -1`。当前语法不能在这里直接嵌套该模式，两端都包含 E0005，均未证明遗漏错误处理的规则。不能用这段程序替代 E0801 案例。保留语法、类型与行为三层结果。

## 4. 从真实手册取出代码并改坏

开发包中[原生手册](../design/v0.6.0/README.md)与工作区该文件字节一致。直接取第一个 csharp 围栏的内容，区间 [4449,5040)，共 591 字节，与仓库 `tests/v06/diff/boundary.lite` 相同。这是历史标记的 LiteLang 代码。新运行器不能因此把所有 csharp 围栏自动当成 LiteLang 程序。

沿用第 2 节 dev 构建。正常与改错版均通过检查，各由两个入口生成程序。表格记录每种配置的 stdout，实际每行都以 LF 结尾，stderr 为空。两端观察一致。

| 程序参数 | 原样 | 仅将 `n > 0` 改为 `n >= 0` |
| --- | --- | --- |
| 无 | `ok 0`，退出 0 | `visit 0`、`ok 42`，退出 42 |
| x | `visit 1`、`bad`，退出 13 | 相同 |
| x y | `visit 2`、`ok 42`，退出 42 | 相同 |

另把 `return values[0];` 换成 `return b.Count;`，两端都在示例的 [390,391) 报 E0205，关联移交点 [334,335)。主位置位于替换后的片段内，映射到文档时应使用该变体自己的编辑记录。原有[使用与移交示例](../design/v0.6.0/README.md)保留原样。不能把有意义的非零退出一律视为测试失败。

## 5. 离线 JSON 样例与验证边界

[ReadU16LE 学习样例](learning-readu16le-v0.6.0.json)共 3139 字节，包含末尾 LF。它是针对一个接口的局部记录。已独立从 JSON 重新取出完整源码，核对发行包、声明、参数、结果、错误类型和 GC 需求，分别执行两次 `check --no-gc`、四次正例构建运行和两次反例构建。所有逐项期望通过。诊断中的阶段与原因由种子 check 核验，两个构建入口均检查错误码和主区间。重放使用测试程序固定的命令、工具路径和临时目录，不从文档或 JSON 读取任意 shell 命令来执行。

本次测试只覆盖上述接口、样例、目标和原生配置。没有用新模型做盲测，也没有证明 4096 字节适用于所有任务。已有的[八组 AI 维护实操](v0.6.0-ai.md)记录了限定条件下的表现，不能用来推算本次提案的学习效果。

## 6. 宿主语言对照

C# 使用 .NET SDK 11.0.101，Roslyn 5.12.0-1.26569.104，目标为 net11.0 的库。用 `-doc:trial.xml` 形式输出 XML 文档。

```csharp
/// <summary>Integer helpers.</summary>
public static class Sample {
    /// <summary>Return one more than <paramref name="value"/>.</summary>
    /// <param name="value">Input.</param>
    /// <returns>The next integer.</returns>
    /// <example><code>int n = Sample.Missing(41);</code></example>
    public static int Next(int value) => checked(value + 1);
}
```

不存在的方法出现在 example/code 文本里时编译成功，该行进入 XML。把 param 的 name 改为 other，编译器报告 CS1572 与 CS1573 警告。将同一个错误调用写进真正的方法体，编译失败并报告 CS0117。本例只测试 C# 编译器的 XML 输出，未运行额外的 DocFX 或测试插件。

Rust 使用 rustdoc 1.100.1 (20ddd0171 2026-11-25)，edition 2021。编译 sample 库后，给 `rustdoc --test` 传入同一 rlib。初始示例如下。

```rust
/// Add one to a small integer.
///
/// ```
/// assert_eq!(sample::next(41), 42);
/// ```
pub fn next(n: u8) -> u8 { n + 1 }
```

| 独立修改 | 实测 |
| --- | --- |
| 原版运行 | 通过 |
| 仅将期望 42 改为 43 | 运行断言失败 |
| 同样的错误断言标为 no_run | 编译通过，未执行 |
| compile_fail 中使用 `sample::next("41");` | 测试通过，程序不能编译 |
| compile_fail 中使用 `sample::missing(41);` | 测试同样通过，失败原因不同 |

这里测试普通 compile_fail，没有要求特定错误码。本机未找到 Go 命令，Go 示例规则依据[官方文档](https://go.dev/blog/examples)。本地原始记录位于 `dist/planning/v0.7.0/` 的 `documentation-binary.json`、`documentation-boundary.json`、`documentation-replay.json` 与 `documentation-hosts.json`，未改动正式包。

[文档与学习接口](../design/v0.7.0/documentation.md) · [文档索引](../README.md)
