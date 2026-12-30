# 整数边界、旧种子解析 64 位数值与宿主对照

**Windows x64，v0.6.0@5593cf4 实测。** 正式开发包 SHA-256 为 `f0fc2e008a704a830c91d7ff44cb5e1b344743d8218255e95b2f6fb86a33287c`。使用临时副本、随包 LLVM 与 LLD 以及本机的 MSVC 14.52.37025 和 Windows SDK 10.0.26100.0 链接库。未修改编译器、正式包或自举源码。本文对照[数值类型设计](../design/v0.7.0/numerics.md)。新类型和操作符尚未实现。

## 1. 两个编译入口、两种构建配置

以下各源文件在单独目录中保存为 `main.lite`，使用 UTF-8 无 BOM 和 LF。命令中的程序名代表解压包内的显式路径。仅执行 JSON 的本次 output，标准输入按给定原始字节提供，不附加换行。

```powershell
lite.exe build main.lite --no-gc --profile dev --debug none --linker lld --no-cache --reproducible --json --json-version 2
lite.exe build main.lite --no-gc --profile release --debug none --linker lld --no-cache --reproducible --json --json-version 2
native.exe build main.lite --no-gc --profile dev --debug none --linker lld --no-cache --reproducible --json --json-version 2
native.exe build main.lite --no-gc --profile release --debug none --linker lld --no-cache --reproducible --json --json-version 2
```

```lite
import std.io;
import std.binary;

int Read32(List<byte> bytes) {
    return match (binary.ReadI32LE(bytes[..], 0)) {
        Ok(value) => value,
        Err(_) => 99
    };
}

int Narrow(int value) {
    return match (byte.FromInt(value)) {
        Ok(b) => b.ToInt(),
        Err(_) => -1
    };
}

int Run(string mode) {
    let n = mode.ByteLength;
    if (mode == "a") { return 2147483647 + n; }
    if (mode == "s") { return -2147483648 - n; }
    if (mode == "m") { return 1073741824 * (n + 1); }
    if (mode == "d") { return -2147483648 / -n; }
    if (mode == "r") { return -2147483648 % -n; }
    if (mode == "z") { return 1 / (n - 1); }
    if (mode == "p") { return 1 % (n - 1); }
    let high = b'\xFF';
    let low = b'\x00';
    let quotient = -7 / (n + 3);
    let remainder = -7 % (n + 3);
    print($"{high + b'\x01'} {low - high} {quotient} {remainder}");
    print($"{Narrow(-1)} {Narrow(255)} {Narrow(256)}");
    let word = Read32([low, low, low, b'\x80']);
    let ones = Read32([high, high, high, high]);
    print($"{word} {ones}");
    var i = 0;
    var dll = 0;
    var both = 0;
    while (i < 65536) {
        let lo = i % 256;
        let hi = i / 256;
        let isDll = hi / 32 % 2 == 1;
        let executable = lo / 2 % 2 == 1;
        if (isDll) { dll += 1; }
        if (isDll && executable) { both += 1; }
        if (isDll != (i % 16384 >= 8192)) { return 97; }
        if (executable != (i % 4 >= 2)) { return 98; }
        i += 1;
    }
    print($"{dll} {both}");
    return 0;
}

int Main() {
    return match (io.ReadStdinUtf8()) {
        Ok(mode) => Run(mode),
        Err(_) => 99
    };
}
```

空输入时四个程序均退出 0，标准错误为空。标准输出为以下四行。

```text
256 -255 -2 -1
-1 255 -1
-2147483648 -1
32768 16384
```

首行复核字节先无符号提升、整数除法向零截断、余数取被除数符号。第二行的 -1 由实验函数 Narrow 映射，原始转换是可失败调用。第三行从小端字节读取带符号 32 位数值，相同位型的无符号解释分别是 2147483648、4294967295。

最后一行是 [CheckImage](../../selfhost/src/driver/formats.lite) 的两项标志判定在全部 65536 种输入上运行的结果。程序将按字节除余的写法和按区间判断的写法逐一比较。另用 Python 对每个值独立核验以下两个等式，四种真假组合各 16384 次。这只说明两个布尔条件等价，没有验证完整 PE 文件或新语法。

```python
for i in range(65536):
    assert (i % 256 // 2 % 2 == 1) == ((i & 0x0002) != 0)
    assert (i // 256 // 32 % 2 == 1) == ((i & 0x2000) != 0)
```

其他七项各传入一个 ASCII 字节。四个程序均退出 1，stdout 为空，stderr 含文件、行列、错误原因，末尾为 CRLF。共 32 次执行。

| 输入 | 运算 | 位置 | 报告 |
| --- | --- | --- | --- |
| `a` | `2147483647 + n` | `20:31` | `integer overflow` |
| `s` | `-2147483648 - n` | `21:31` | `integer overflow` |
| `m` | `1073741824 * (n + 1)` | `22:31` | `integer overflow` |
| `d` | `-2147483648 / -n` | `23:31` | `integer overflow` |
| `r` | `-2147483648 % -n` | `24:31` | `integer overflow` |
| `z` | `1 / (n - 1)` | `25:31` | `division by zero` |
| `p` | `1 % (n - 1)` | `26:31` | `division by zero` |

## 2. 常量和新写法的拒绝位置

逐项将下表片段放入 `int Main() { 片段 }`，末尾加 LF。用两端 dev 命令分别构建，每个用例都是独立源码。24 次全部退出 1。位置是完整文件中的 UTF-8 字节半开区间，按每端实际诊断顺序列出。

| 片段 | lite.exe | native.exe |
| --- | --- | --- |
| `return 2147483648;` | `E0301 [20,30)` | `E0007 [20,30)` |
| `return 2147483647 + 1;` | `E0301 [20,34)` | `E0007 [20,34)` |
| `return -2147483648 / -1;` | `E0301 [20,36)` | `E0007 [20,36)` |
| `return -2147483648 % -1;` | `E0301 [20,36)` | `E0007 [20,36)` |
| `return 42 / 0;` | `E0302 [25,26)` | `E0007 [20,26)` |
| `let b: byte = 1; return 0;` | `E0104 [27,28)` | `E0104 [27,28)` |
| `return '1' - 1;` | `E0104 [20,23)` | `E0104 [20,27)` |
| `let v: u32 = 1; return 0;` | `E0103 [20,23)`、`E0104 [26,27)` | `E0103 [20,23)` |
| `return 1 << 3;` | `E0005 [23,24)` | `E0005 [23,24)` |
| `let x = 0.1; return 0;` | `E0005 [23,24)` | `E0005 [23,24)` |
| `return 0x20;` | `E0107 [4,8)`、`E0005 [21,24)` | `E0005 [21,24)`、`E0107 [4,8)` |
| `return 3 & 1;` | `E0001 [22,23)` | `E0001 [22,23)` |

两端拒绝同一个表达式不保证错误分类和主位置相同。`42 / 0` 在种子端标除数，在原生端标整个表达式。前四项在原生端分别给出 integer_range 或 integer_overflow。更改规则前保留原始事实和独立预期，统一面向工具的原因、算式、操作数位置与修复权限。`byte` 的标注没有让现有的普通整数字面量隐式缩窄。

## 3. 用旧版语言解析 u64 的十进制范围

为考查自举依赖，用以下独立程序替换 main.lite，复用上面的四条命令。输入只接受 ASCII 十进制数字。用八个 0 到 255 的 int 槽按小端顺序表示非负整数。每次运算的上界为 `255 × 10 + 9 = 2559`。第八槽还有进位则报告首个越界数字的零基字节位置。该原型会分配一个 ListBuilder，不能推导出生产实现的分配或性能。

```lite
import std.io;

int Decode(string text) {
    if (text.ByteLength == 0) { return 2; }
    var parts = ListBuilder<int>();
    var i = 0;
    while (i < 8) {
        parts.Add(0);
        i += 1;
    }
    i = 0;
    while (i < text.ByteLength) {
        var carry = text.ByteAt(i) - b'0';
        if (carry < 0 || carry > 9) { return 2; }
        var j = 0;
        while (j < 8) {
            let v = parts[j] * 10 + carry;
            parts.Set(j, v % 256);
            carry = v / 256;
            j += 1;
        }
        if (carry != 0) {
            print($"{i}");
            return 3;
        }
        i += 1;
    }
    i = 0;
    while (i < 8) {
        print($"{parts[i]}");
        i += 1;
    }
    return 0;
}

int Main() {
    return match (io.ReadStdinUtf8()) {
        Ok(text) => Decode(text),
        Err(_) => 4
    };
}
```

输入集由两部分组成。

- 固定十项为空、`0`、`001`、`-1`、`1x`、`0x10`、`1_000`、`+2`、60 个前导零接 `18446744073709551615`、连续 128 个 9。
- 对 k 取 7、8、15、16、24、31、32、48、53、63、64，分别输入 2 的 k 次方减一、本身和加一的十进制文本。

每个程序 43 项，其中 34 项成功、6 项无效格式退出 2、3 项超出范围退出 3。合计 172 次执行，全部与独立的 Python 整数和 `to_bytes(8, "little")` 对照一致。成功输出八个十进制字节，每行一个。最大值 `18446744073709551615` 得到八个 255，加一在位置 19 被拒。无效格式不输出，超限只输出首个越界位置。所有 stderr 为空。

这只验证旧语言能表达字面量范围检查。原型不解析负号、分隔符、前缀或后缀，也没有实现完整常量折叠、u64 运算、类型系统和代码生成。

## 4. C# 与 Rust 的独立对照

在本机单独运行 C# 和 Rust，输入参数均为 `2147483647 32 16777217 255`。使用 .NET SDK 11.0.101 的 csc（5.12.0-1.26569.104）、net11.0 参考程序集和 .NET 11.0.1。优化开启，分别加 `-checked-` 和 `-checked+`。Rust 使用 rustc 1.100.1 (20ddd0171 2026-11-25)，`--edition=2024 -C opt-level=2`，分别加 `-C overflow-checks=no` 与 `-C overflow-checks=yes`。仅对比明确选择的配置。本机未找到 Go 命令，Go 结论依据[语言规范](https://go.dev/ref/spec)。

```csharp
using System;
using System.Globalization;
class Trial {
    static void Main(string[] args) {
        CultureInfo.CurrentCulture = CultureInfo.InvariantCulture;
        int max = int.Parse(args[0]);
        int shift = int.Parse(args[1]);
        int source = int.Parse(args[2]);
        byte b = byte.Parse(args[3]);
        Console.WriteLine(b + b);
        try { Console.WriteLine(max + 1); }
        catch (OverflowException) { Console.WriteLine("overflow"); }
        Console.WriteLine(1 << shift);
        Console.WriteLine(-2 >> 1);
        Console.WriteLine(-2 >>> 1);
        float f = source;
        Console.WriteLine((int)f);
        Console.WriteLine((0.1d + 0.2d).ToString("R"));
        Console.WriteLine(0.1m + 0.2m);
    }
}
```

```rust
fn main() {
    let args: Vec<String> = std::env::args().collect();
    let max: i32 = args[1].parse().unwrap();
    let shift: u32 = args[2].parse().unwrap();
    let source: i32 = args[3].parse().unwrap();
    let b: u8 = args[4].parse().unwrap();
    std::panic::set_hook(Box::new(|_| {}));
    println!("{:?} {} {}", b.checked_add(b), b.wrapping_add(b), b.saturating_add(b));
    println!("{:?}", std::panic::catch_unwind(|| max + 1).ok());
    println!("{:?} {}", 1u32.checked_shl(shift), 1u32.wrapping_shl(shift));
    println!("{} {}", -2i32 >> 1, (-2i32 as u32) >> 1);
    println!("{}", source as f32 as i32);
    println!("{}", 0.1f64 + 0.2f64);
}
```

| 输入与操作 | C# | Rust |
| --- | --- | --- |
| 两个 255 字节相加 | int 值 510 | u8 受检、回绕、饱和分别为 None、254、255 |
| int 最大值加一，检查关闭 | -2147483648 | Some(-2147483648) |
| 同上，检查开启 | 捕获 OverflowException | 捕获 panic，ok() 返回 None |
| 32 位的 1 左移 32 | 结果 1 | checked_shl 返回 None，wrapping_shl 返回 1 |
| -2 算术右移及零填充右移 1 | -1 与 2147483647 | -1 与 2147483647 |
| 16777217 经单精度再转回 | 16777216，第一步可隐式发生 | 16777216，使用显式 as |
| 双精度 0.1 加 0.2 | 0.30000000000000004 | 0.30000000000000004 |
| 十进制 0.1 加 0.2 | 0.3 | 未测 |

本地原始记录在 `dist/planning/v0.7.0/` 的 `numeric-boundaries.json`、`numeric-u64-decimal.json` 和 `numeric-hosts.json`，不进入正式包。

[字节提升](../decisions/0011-byte-promotion.md) · [数值类型](../design/v0.7.0/numerics.md) · [文档索引](../README.md)
