# 通过 C 接口调用 C++ 静态库和 DLL

**Windows x64，v0.6.0@5593cf4 的外部实验。** 只在临时目录改写生成的 LLVM 文本副本，再由外部命令重新验证、生成目标文件并链接。未改编译器、运行库、正式包或自举源码。v0.6.0 没有用户可写的通用 FFI。本实验用于评估[原生互操作设计](../design/v0.7.0/ffi.md)。

## 结论和边界

两套编译入口各自产生一份程序目标文件。每份复用同一个程序对象，分别链接同一 C++ 实现的静态库和 DLL 导入库。每个组合只替换一个 C 适配对象，比较按完整字节长度传参和遇到零字节就截断两种实现。两套原样程序各运行 8 次，四个组合各有两种适配、每种运行 8 次，合计 80 次。另运行两个 C 布局与资源探针。

| 标准输入原始字节 | 原样程序 | 完整长度 | 截断版 | 退出码 |
| --- | --- | --- | --- | --- |
| 空 | 空 | 0 | 0 | 0 |
| `41 42 43` | ABC | 3 | 3 | 0 |
| `00` | 原字节 | 1 | 0 | 0 |
| `41 00 E4 B8 AD` | 原字节 | 5 | 1 | 0 |
| `F0 9F 99 82` | 原字节 | 4 | 4 | 0 |
| `21`，创建前抛出 | ! | 无输出 | 无输出 | 原样为 0，两种适配均为 71 |
| `23`，读取时抛出 | # | 无输出 | 无输出 | 原样为 0，两种适配均为 72 |
| `FF`，非法 UTF-8 | 无输出 | 无输出 | 无输出 | 92，未进入适配层 |

表中长度为十进制文本，无换行。每个组合有两个输出不同，合计 8 对。全部配对的退出码和诊断流分别相同。C 适配层记录是否获得句柄、返回状态和存活计数。71 未获句柄，72 已获得且经同一库释放。所有实际进入桥的调用都以 `live=0` 结束。这个计数只观察样例对象，不能证明任意库无泄漏。

| 入口 | 静态版 exe | 动态版 exe | 动态版另需 DLL | 动态版两文件合计 |
| --- | ---: | ---: | ---: | ---: |
| lite.exe | 171520 | 157696 | 117248 | 274944 |
| native.exe | 172544 | 158720 | 117248 | 275968 |

单位为字节。导入表显示仅动态版引用 `trial_d.dll` 及四个预期符号。动态版不需要随程序部署导入库。统计未包括系统库、映射文件、调试信息和其他程序可能共享的文件。此样例用 `/MT`，DLL 也携带自己的 CRT 代码。不能用它预言其他库的体积或性能。

两个独立 C 探针都输出 `8 4 8 4 1 2`，依次为指针、long、size_t、int32_t、_Bool 和 wchar_t 的字节数。另以编译期断言确认 LiteString 数据偏移及 LiteIoError 大小均为 16。探针覆盖空指针配非零长度被拒、空指针配零长度可用、读取失败不写输出槽、成功与失败均归还句柄。没有跨线程、用户级导出、原生回调、运行时卸载、追踪堆或其他平台验证。

## 输入与复现

开发包摘要为 `f0fc2e008a704a830c91d7ff44cb5e1b344743d8218255e95b2f6fb86a33287c`，MSVC 14.52.37025，Windows SDK 10.0.26100.0。使用随包的 opt、llc、lld-link、lite_rt.lib 和 [lite.h](../../runtime/lite.h)，两份头文件内容相同。输入文件 UTF-8、LF。所有测试代码只供隔离实验使用。示例以当前 IO 错误槽传递测试状态，以便用原版语言观察结果。实际库应定义自己的错误类型。

`main.lite`

```lite
import std.io;

int Write(string text) {
    return match (io.Write(text)) {
        Ok => 0,
        Err(error) => match (error) {
            io.OutputError.Stdout(code) => code,
            io.OutputError.Stderr(_) => 91
        }
    };
}

int Main() {
    return match (io.ReadStdinUtf8()) {
        Ok(text) => Write(text),
        Err(_) => 92
    };
}
```

`trial.h`

```c
#include <stddef.h>
#include <stdint.h>
#ifdef __cplusplus
# define FOREIGN extern "C"
# define SAFE_EXIT noexcept
#else
# define FOREIGN extern
# define SAFE_EXIT
#endif
#if defined(TRIAL_EXPORT)
# define API FOREIGN __declspec(dllexport)
#elif defined(TRIAL_IMPORT)
# define API FOREIGN __declspec(dllimport)
#else
# define API FOREIGN
#endif
typedef struct Trial Trial;
API int32_t trial_open(const uint8_t *p, size_t n, Trial **out) SAFE_EXIT;
API int32_t trial_read(const Trial *h, int32_t *out) SAFE_EXIT;
API void trial_close(Trial *h) SAFE_EXIT;
API int32_t trial_live(void) SAFE_EXIT;
```

`trial.cpp`

```cpp
#include "trial.h"
struct Trial { int32_t count; bool fault; };
static int32_t live = 0; // Single-threaded test process.
API int32_t trial_open(const uint8_t *p, size_t n, Trial **out) noexcept {
    if (!out) return 70;
    *out = nullptr;
    if ((!p && n) || n > INT32_MAX) return 70;
    try {
        if (n && p[0]=='!') throw 1;
        *out = new Trial{static_cast<int32_t>(n), n != 0 && p[0]=='#'};
        ++live;
        return 0;
    } catch (...) { return 71; }
}
API int32_t trial_read(const Trial *h, int32_t *out) noexcept {
    if (!h || !out) return 70;
    try {
        if (h->fault) throw 2;
        *out=h->count;
        return 0;
    } catch (...) { return 72; }
}
API void trial_close(Trial *h) noexcept {
    if (h) { delete h; --live; }
}
API int32_t trial_live(void) noexcept { return live; }
```

`bridge.c`

```c
#include "lite.h"
#include "trial.h"
#include <stdio.h>
_Static_assert(sizeof(size_t)==8 && sizeof(long)==4 && sizeof(void*)==8, "win64");
_Static_assert(offsetof(LiteString,data)==16 && sizeof(LiteIoError)==16, "layout");
int32_t bridge_write(LiteIoError *error, LiteString *const *text) {
    const LiteString *s=*text;
    Trial *h=NULL;
    int32_t n=-1;
    int32_t status=trial_open(s->data, (size_t)s->len, &h);
    int acquired=status==0;
    if (acquired) {
        status=trial_read(h,&n);
        trial_close(h);
    }
    int32_t active=trial_live();
    fprintf(stderr, "open=%d status=%d live=%d\n", acquired, (int)status, (int)active);
    if (active!=0 || (!acquired && h!=NULL)) status=93;
    if (status!=0) {
        *error=(LiteIoError){0,0,status,0};
        return 0;
    }
    LiteString *result=lite_int(n);
    int32_t ok=lite_io_write(error,&result);
    lite_release(result);
    return ok;
}
```

`truncated.c` 从 `bridge.c` 派生，只把调用 `trial_open` 的一行替换成以下三行。始终在原缓冲区内读取，不依赖越界访问。库收到的是合法但错误的长度。

```c
    size_t used=0;
    while (used < s->len && s->data[used] != 0) ++used;
    int32_t status=trial_open(s->data, used, &h);
```

`probe.c`

```c
#include "trial.h"
#include <stdio.h>
#include <limits.h>
int main(void) {
    Trial *h=NULL;
    int32_t out=-1;
    if (trial_open(NULL,1,&h)!=70 || h) return 1;
    if (trial_open(NULL,0,&h) || !h || trial_live()!=1) return 2;
    if (trial_read(h,&out) || out!=0) return 3;
    trial_close(h);
    if (trial_live()!=0) return 4;
    if (trial_open((const uint8_t*)"#",1,&h) || !h) return 5;
    out=456;
    int32_t code=trial_read(h,&out);
    trial_close(h);
    if (code!=72 || out!=456 || trial_live()!=0) return 6;
    printf("%zu %zu %zu %zu %zu %zu\n",sizeof(void *),sizeof(long),sizeof(size_t),sizeof(int32_t),sizeof(_Bool),sizeof(wchar_t));
    return 0;
}
```

## 构建步骤

以下是实测命令的参数记录。工具名简写，实际使用指定版本的完整路径。`{ROOT}` 表示解压目录。在单独的试验目录中准备源码和头文件，设置对应 x64 的 INCLUDE、LIB，LITE_TOOLCHAIN 指向随包 toolchain。原样可执行文件取每次 JSON 的 output，使用重定向的二进制标准流。先构建两种库、两个探针与两种桥。

```text
cl.exe /nologo /WX /EHsc /O2 /MT /std:c++17 /c trial.cpp /Fotrial_s.obj
lib.exe /nologo trial_s.obj /out:trial_s.lib
cl.exe /nologo /WX /EHsc /O2 /MT /std:c++17 /LD /DTRIAL_EXPORT trial.cpp /Fotrial_d.obj /link /OUT:trial_d.dll /IMPLIB:trial_d.lib
cl.exe /nologo /WX /O2 /MT /std:c11 /c bridge.c /Fobridge_s.obj
cl.exe /nologo /WX /O2 /MT /std:c11 /c bridge.c /DTRIAL_IMPORT /Fobridge_d.obj
dumpbin.exe /nologo /exports trial_d.dll
cl.exe /nologo /WX /O2 /MT /std:c11 probe.c /Feprobe_s.exe trial_s.lib
probe_s.exe
cl.exe /nologo /WX /O2 /MT /std:c11 probe.c /Feprobe_d.exe /DTRIAL_IMPORT trial_d.lib
probe_d.exe
cl.exe /nologo /WX /O2 /MT /std:c11 /c truncated.c /Fotruncated_s.obj
cl.exe /nologo /WX /O2 /MT /std:c11 /c truncated.c /DTRIAL_IMPORT /Fotruncated_d.obj
```

两端分别构建原样程序。

```text
lite.exe build main.lite --no-gc --profile dev --debug none --linker lld --no-cache --reproducible --json --json-version 2
native.exe build main.lite --no-gc --profile dev --debug none --linker lld --no-cache --reproducible --json --json-version 2
```

每份 JSON 的 artifacts.ir 中只有一处声明 `declare i32 @lite_io_write(ptr, ptr)` 和一处调用。在临时副本将两处 `@lite_io_write(` 改为 `@bridge_write(`，保留原 ABI。两份副本分别命名为 lite.ll 和 native.ll。验证和生成对象后，静态版链接 `trial_s.lib`，动态版链接 `trial_d.lib` 并装载同目录的 `trial_d.dll`。以下是 native 入口记录，种子入口把文件名前缀 native 换为 lite。

```text
opt.exe -S -passes=verify,verify native.ll -o native_v.ll
llc.exe -filetype=obj -mtriple=x86_64-pc-windows-msvc -mcpu=x86-64 -O=0 native_v.ll -o native.obj
lld-link.exe /NOLOGO /WX /MACHINE:X64 /SUBSYSTEM:CONSOLE /STACK:67108864 /INCREMENTAL:NO /OPT:REF /OPT:ICF /OUT:native_s.exe /Brepro native.obj bridge_s.obj trial_s.lib {ROOT}\toolchain\lib\lite_rt.lib libcmt.lib kernel32.lib
dumpbin.exe /nologo /imports native_s.exe
lld-link.exe /NOLOGO /WX /MACHINE:X64 /SUBSYSTEM:CONSOLE /STACK:67108864 /INCREMENTAL:NO /OPT:REF /OPT:ICF /OUT:native_bad_s.exe /Brepro native.obj truncated_s.obj trial_s.lib {ROOT}\toolchain\lib\lite_rt.lib libcmt.lib kernel32.lib
dumpbin.exe /nologo /imports native_bad_s.exe
lld-link.exe /NOLOGO /WX /MACHINE:X64 /SUBSYSTEM:CONSOLE /STACK:67108864 /INCREMENTAL:NO /OPT:REF /OPT:ICF /OUT:native_d.exe /Brepro native.obj bridge_d.obj trial_d.lib {ROOT}\toolchain\lib\lite_rt.lib libcmt.lib kernel32.lib
dumpbin.exe /nologo /imports native_d.exe
lld-link.exe /NOLOGO /WX /MACHINE:X64 /SUBSYSTEM:CONSOLE /STACK:67108864 /INCREMENTAL:NO /OPT:REF /OPT:ICF /OUT:native_bad_d.exe /Brepro native.obj truncated_d.obj trial_d.lib {ROOT}\toolchain\lib\lite_rt.lib libcmt.lib kernel32.lib
dumpbin.exe /nologo /imports native_bad_d.exe
```

实际程序只借用输入至调用结束。测试库以 `new` 创建独占对象，以 `delete` 在本库回收。适配层额外创建和释放一个用于输出长度的 LiteLang 字符串。`--no-gc` 约束原始 LiteLang 构建，不能认证手工链接的外部对象不分配。LLVM 校验通过、符号可链接、句柄计数归零，仍不足以排除本次截断错误。

本地 `dist/planning/v0.7.0/ffi-paired.json` 保存配对实验的源码、参数、输入输出及摘要。另两份初探记录分别单独构建，统计只采用上述联合实验。正式包未修改。

[内部 ABI](../design/v0.6.0/abi.md) · [原生互操作](../design/v0.7.0/ffi.md) · [文档索引](../README.md)
