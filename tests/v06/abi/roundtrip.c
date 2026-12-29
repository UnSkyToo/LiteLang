#include "process.h"
#include "write.h"
#include <stdio.h>
#include <stddef.h>

typedef struct { uint8_t code; int32_t count; _Bool valid; } Loose;
typedef struct { int32_t count; uint8_t code; _Bool valid; } Tight;
typedef struct { int32_t tag; int32_t payload; } Value;
typedef struct { int32_t tag; Value payload; } Nested;
typedef struct { int32_t tag; union { void *text; Loose data; } payload; } Mix;
typedef struct { int32_t number; void *next; } Node;
typedef struct { int32_t start, end; } Span;
typedef struct { Value kind; Span location; } Token;
typedef struct { int32_t tag; Token token; } LexStep;
typedef struct { LiteString *code; Span location; LiteString *message; } Diagnostic;

#define S(name,T,...) do { \
    const size_t cells[] = {sizeof(T), _Alignof(T), __VA_ARGS__}; \
    printf("C|%s", name); \
    for (size_t i = 0; i < sizeof(cells)/sizeof(cells[0]); ++i) printf("|%zu", cells[i]); \
    puts(""); \
} while (0)
#define O(T,f) offsetof(T, f)

static void layouts(void) {
    S("Loose", Loose, O(Loose, code), O(Loose, count), O(Loose, valid));
    S("Tight", Tight, O(Tight, count), O(Tight, code), O(Tight, valid));
    S("Value", Value, O(Value, payload));
    S("Mix", Mix, O(Mix, payload));
    S("Option<int>", Value, O(Value, payload));
    S("Option<Option<int>>", Nested, O(Nested, payload));
    S("Node", Node, O(Node, number), O(Node, next));
    S("syntax.scanner.Token", Token, O(Token, kind), O(Token, location));
    S("syntax.scanner.LexStep", LexStep, O(LexStep, token));
    S("syntax.scanner.Diagnostic", Diagnostic, O(Diagnostic, code), O(Diagnostic, location), O(Diagnostic, message));
    S("StringView", LiteView, O(LiteView, data), O(LiteView, len));
    S("ListView<byte>", LiteListView, O(LiteListView, data), O(LiteListView, count));
    S("io.InputError", LiteInputError, O(LiteInputError, base) + O(LiteIoError, value));
    S("io.OutputError", LiteIoError, O(LiteIoError, value));
    S("path.Path", LitePath, O(LitePath, text));
    S("fs.DirEntry", LiteDirEntry, O(LiteDirEntry, name), O(LiteDirEntry, kind));
    S("fs.FsError", LiteFsError, O(LiteFsError, value));
    S("fs.WriteError", LiteWriteError, O(LiteWriteError, stage));
    S("fs.TempError", LiteWriteError, O(LiteWriteError, stage));
    S("fs.FileLock", LiteResource, O(LiteResource, handle));
    S("fs.FileWriter", LiteResource, O(LiteResource, handle));
    S("fs.TempDir", LiteResource, O(LiteResource, handle));
    S("env.EnvValue", LiteEnvValue, O(LiteEnvValue, value), O(LiteEnvValue, present));
    S("env.EnvError", LiteEnvError, O(LiteEnvError, code));
    S("process.Variable", LiteVariable, O(LiteVariable, name), O(LiteVariable, value));
    S("process.Termination", LiteTermination, O(LiteTermination, code));
    S("process.Output", LiteOutput, O(LiteOutput, bytes), O(LiteOutput, total), O(LiteOutput, truncated));
    S("process.RunSpec", LiteRunSpec, O(LiteRunSpec, executable), O(LiteRunSpec, args),
      O(LiteRunSpec, working_directory), O(LiteRunSpec, environment), O(LiteRunSpec, variables),
      O(LiteRunSpec, input), O(LiteRunSpec, stdout_limit), O(LiteRunSpec, stderr_limit), O(LiteRunSpec, timeout_ms));
    S("process.RunResult", LiteRunResult, O(LiteRunResult, termination),
      O(LiteRunResult, output), O(LiteRunResult, diagnostics));
    S("process.ProcessError", LiteProcessError, O(LiteProcessError, stage));
}

extern const uint64_t measures[], measure_count;
extern int32_t roundtrip(Loose *, LiteInputError *, LiteString **);
typedef int32_t (*Step)(int32_t *, int32_t *, int32_t *, int32_t);
extern int32_t relay(Step, int32_t *, int32_t *, int32_t *, int32_t);

static int32_t step(int32_t *out, int32_t *err, int32_t *env, int32_t n) {
    *env += 1;
    if (n < 0) { *err = 71; return 0; }
    *out = *env + n;
    return 1;
}

int main(void) {
    layouts();
    printf("LLVM");
    for (uint64_t i = 0; i < measure_count; ++i) printf("|%llu", (unsigned long long)measures[i]);
    puts("");
    int32_t out = -11, err = -12, env = 20;
    if (relay(step, &out, &err, &env, 21) != 1 || out != 42 || err != -12 || env != 21) return 11;
    out = -13;
    if (relay(step, &out, &err, &env, -1) != 0 || err != 71 || out != -13 || env != 22) return 12;
    Loose a[2] = {{1, 17, 0}, {2, 41, 1}};
    LiteInputError e = {0};
    LiteString *s = (LiteString *)&e;
    int status = roundtrip(a, &e, &s);
    if (status != 0) return status;
    if (s != (LiteString *)&e || e.base.tag || e.base.value != 9 || e.base.end != 11 ||
        e.input_length != 17 || e.padding || e.base.padding) return 21;
    if (a[0].count != 17 || a[1].count != 42 || a[1].valid || a[1].code != 2) return 22;
    puts("roundtrip|ok");
    return 0;
}
