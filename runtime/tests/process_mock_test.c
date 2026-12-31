/* Fault injection preserves real processes, pipes, cancellation and closes.
 * A false return after termination/close exercises uncertain cleanup without
 * leaving a real running process or deliberately leaking a kernel handle. */
#include "../process.h"

#include <assert.h>
#include <stdio.h>
#include <string.h>

enum { NORMAL, ATTRIBUTE, READ, WAIT, QUERY, EXIT_CODE, KILL, REAP, CLOSE, ENV, MODULE, UNC };
static int mode, injected;

static int fault(int point) {
    if (mode != point || injected) return 0;
    injected = 1;
    SetLastError(ERROR_GEN_FAILURE);
    return 1;
}

static BOOL close_checked(HANDLE h) {
    BOOL success = CloseHandle(h);
    assert(success);
    return !fault(CLOSE);
}

static BOOL terminate_checked(HANDLE job, DWORD code) {
    assert(TerminateJobObject(job, code));
    return !fault(KILL);
}

static DWORD module_path(HMODULE module, wchar_t *buffer, DWORD size) {
    if (fault(MODULE)) return 0;
    if (mode == UNC) {
        if (size < 512) return size;
        wcscpy_s(buffer, size, L"\\\\?\\UNC\\server\\share\\中.exe");
        return (DWORD)wcslen(buffer);
    }
    return GetModuleFileNameW(module, buffer, size);
}

#define UpdateProcThreadAttribute(...) (!fault(ATTRIBUTE) && UpdateProcThreadAttribute(__VA_ARGS__))
#define ReadFile(...) (!fault(READ) && ReadFile(__VA_ARGS__))
#define WaitForMultipleObjects(...) (fault(WAIT) ? WAIT_FAILED : WaitForMultipleObjects(__VA_ARGS__))
#define QueryInformationJobObject(...) (!fault(QUERY) && QueryInformationJobObject(__VA_ARGS__))
#define GetExitCodeProcess(...) (!fault(EXIT_CODE) && GetExitCodeProcess(__VA_ARGS__))
#define TerminateJobObject terminate_checked
#define WaitForSingleObject(...) (fault(REAP) ? WAIT_FAILED : WaitForSingleObject(__VA_ARGS__))
#define CloseHandle close_checked
#define GetEnvironmentVariableW(...) (fault(ENV) ? 0 : GetEnvironmentVariableW(__VA_ARGS__))
#define GetModuleFileNameW module_path
#include "../process.c"

static void check_failure(LiteRunSpec *spec, int point, int stage) {
    mode = point;
    injected = 0;
    LiteProcessError error;
    LiteRunResult result;
    memset(&result, 0xa5, sizeof(result));
    unsigned char saved[sizeof(result)];
    memcpy(saved, &result, sizeof(result));
    assert(!lite_process_run(&result, &error, spec));
    assert(!memcmp(saved, &result, sizeof(result)));
    assert(injected && !error.tag && error.stage == stage && error.code == ERROR_GEN_FAILURE);
    printf("fault=%d stage=%d code=%d OK\n", point, stage, error.code);
}

int wmain(int argc, wchar_t **argv) {
    assert(argc == 3);
    LiteEnvError error;
    LiteEnvValue value = {0};
    LitePath path = {0};
    LiteString *name = lite_int(1);
    mode = ENV;
    assert(!lite_env_get(&value, &error, &name) && !value.value);
    assert(error.tag == ENV_SYSTEM && error.code == ERROR_GEN_FAILURE);
    lite_release(name);
    mode = MODULE;
    injected = 0;
    assert(!lite_env_executable_path(&path, &error) && !path.text);
    assert(error.tag == ENV_SYSTEM && error.code == ERROR_GEN_FAILURE);
    mode = UNC;
    assert(lite_env_executable_path(&path, &error));
    LiteString *expected = lite_platform_string(L"\\\\server\\share\\中.exe");
    assert(lite_equal(expected, path.text));
    lite_release(expected);
    lite_release(path.text);

    Channel channel = {0};
    channel.total = INT32_MAX - 1;
    capture(&channel, 1);
    assert(channel.total == INT32_MAX);
    capture(&channel, 1);
    capture(&channel, 10);
    LiteOutput output = finish_output(&channel);
    assert(output.total == -1 && output.truncated && lite_list_count(output.bytes) == 0);
    lite_list_release(output.bytes);

    LiteList *empty = lite_list_new(1, 1, NULL, NULL);
    LiteRunSpec spec = {
        {lite_platform_string(argv[1])}, lite_list_new(8, 8, NULL, NULL),
        {lite_platform_string(argv[2])}, LITE_ENV_INHERIT, empty, empty, 16, 16, 5000
    };
    LiteString *wide = lite_platform_string(L"wide");
    lite_list_add(spec.args, &wide);
    mode = NORMAL;
    LiteRunResult result;
    LiteProcessError process_error;
    assert(lite_process_run(&result, &process_error, &spec));
    lite_list_release(result.output.bytes);
    lite_list_release(result.diagnostics.bytes);
    DWORD before, after;
    assert(GetProcessHandleCount(GetCurrentProcess(), &before));
    check_failure(&spec, ATTRIBUTE, LITE_PROCESS_START);
    check_failure(&spec, QUERY, LITE_PROCESS_WAIT);
    check_failure(&spec, EXIT_CODE, LITE_PROCESS_WAIT);
    check_failure(&spec, CLOSE, LITE_PROCESS_CLEANUP);
    lite_list_clear(spec.args);
    lite_release(wide);
    LiteString *hold = lite_platform_string(L"hold");
    lite_list_add(spec.args, &hold);
    check_failure(&spec, READ, LITE_PROCESS_PIPE);
    check_failure(&spec, WAIT, LITE_PROCESS_WAIT);
    spec.timeout_ms = 100;
    check_failure(&spec, KILL, LITE_PROCESS_CLEANUP);
    check_failure(&spec, REAP, LITE_PROCESS_CLEANUP);
    // TerminateJobObject really executes. Simulate losing the confirmation
    // and verify that neither timeout nor Cancel can report success.
    for (int cancel = 0; cancel <= 1; ++cancel) {
        mode = KILL;
        injected = 0;
        spec.timeout_ms = cancel ? 5000 : 100;
        LiteResource slot = {0};
        LiteChildResult out;
        memset(&out, 0xa5, sizeof(out));
        unsigned char saved[sizeof(out)];
        memcpy(saved, &out, sizeof(saved));
        assert(lite_process_start(&slot, &process_error, &spec));
        int success = cancel ? lite_process_cancel(&out, &process_error, &slot)
                             : lite_process_wait(&out, &process_error, &slot);
        assert(!success && !slot.handle && injected && !memcmp(saved, &out, sizeof(out)));
        assert(process_error.stage == LITE_PROCESS_CLEANUP && process_error.code == ERROR_GEN_FAILURE);
    }
    assert(GetProcessHandleCount(GetCurrentProcess(), &after));
    printf("handles before=%lu after=%lu\n", before, after);
    assert(before == after);
    lite_release(hold);
    lite_list_release(empty);
    lite_list_release(spec.args);
    lite_release(spec.executable.text);
    lite_release(spec.working_directory.text);
#ifdef LITE_TEST
    lite_report();
#endif
    return 0;
}
