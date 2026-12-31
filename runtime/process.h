#ifndef LITE_PROCESS_H
#define LITE_PROCESS_H

#include "platform.h"

/* Windows x64 std.env and std.process private ABI. Even an absent variable
 * owns an empty string. Only std.env maps this record to string?. */
typedef struct {
    LiteString *value;
    int32_t present;
} LiteEnvValue;

typedef struct { LiteString *name, *value; } LiteVariable;
enum { LITE_ENV_INHERIT, LITE_ENV_EXPLICIT };

typedef struct {
    LitePath executable;
    LiteList *args;
    LitePath working_directory;
    int32_t environment;
    LiteList *variables;
    LiteList *input;
    int32_t stdout_limit, stderr_limit, timeout_ms;
} LiteRunSpec;

enum { LITE_EXITED, LITE_TIMED_OUT };
typedef struct { int32_t tag, pad, code, tail; } LiteTermination;
typedef struct {
    LiteList *bytes;       /* owned prefix [0, Count) */
    int32_t total;         /* -1 if too large for int */
    uint8_t truncated;
} LiteOutput;
typedef struct {
    LiteTermination termination;
    LiteOutput output, diagnostics;
} LiteRunResult;
typedef struct { LiteRunResult result; uint8_t cancelled; } LiteChildResult;
_Static_assert(sizeof(LiteChildResult) == 56 && offsetof(LiteChildResult, cancelled) == 48,
               "std.process.ChildResult layout");

enum {
    LITE_PROCESS_INVALID = 1, LITE_PROCESS_START, LITE_PROCESS_PIPE,
    LITE_PROCESS_WAIT, LITE_PROCESS_CLEANUP
};
typedef struct { int32_t tag, pad, stage, code; } LiteProcessError;

_Static_assert(sizeof(LiteEnvValue) == 16 && offsetof(LiteEnvValue, present) == 8 &&
               sizeof(LiteVariable) == 16 && offsetof(LiteVariable, value) == 8 &&
               sizeof(LiteRunSpec) == 64 && offsetof(LiteRunSpec, args) == 8 &&
               offsetof(LiteRunSpec, working_directory) == 16 &&
               offsetof(LiteRunSpec, environment) == 24 && offsetof(LiteRunSpec, variables) == 32 &&
               offsetof(LiteRunSpec, input) == 40 && offsetof(LiteRunSpec, stdout_limit) == 48 &&
               offsetof(LiteRunSpec, stderr_limit) == 52 && offsetof(LiteRunSpec, timeout_ms) == 56,
               "std.process inputs must match the LLVM layout");
_Static_assert(sizeof(LiteProcessError) == 16 && offsetof(LiteProcessError, stage) == 8 &&
               offsetof(LiteProcessError, code) == 12 &&
               sizeof(LiteTermination) == 16 && offsetof(LiteTermination, code) == 8 &&
               sizeof(LiteOutput) == 16 && offsetof(LiteOutput, total) == 8 &&
               offsetof(LiteOutput, truncated) == 12 && sizeof(LiteRunResult) == 48 &&
               offsetof(LiteRunResult, output) == 16 && offsetof(LiteRunResult, diagnostics) == 32,
               "std.process results must match the LLVM layout");

int32_t lite_env_get(LiteEnvValue *out, LiteEnvError *error, LiteString *const *name);
int32_t lite_env_executable_path(LitePath *out, LiteEnvError *error);
int32_t lite_process_run(LiteRunResult *out, LiteProcessError *error, const LiteRunSpec *spec);
int32_t lite_process_start(LiteResource *out, LiteProcessError *error, const LiteRunSpec *spec);
int32_t lite_process_poll(uint8_t *out, LiteProcessError *error, LiteResource *child, const int32_t *wait_ms);
int32_t lite_process_wait(LiteChildResult *out, LiteProcessError *error, LiteResource *child);
int32_t lite_process_cancel(LiteChildResult *out, LiteProcessError *error, LiteResource *child);
void lite_process_drop_child(LiteResource *child);

#endif
