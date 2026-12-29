#include "../process.h"

#include <assert.h>
#include <stdio.h>
#include <string.h>

static LiteString *text(const char *s) {
    return lite_owned(&(LiteView){(const unsigned char *)s, strlen(s)});
}

static void release_arg(void *slot) { lite_release(*(LiteString **)slot); }
static void release_variable(void *slot) {
    LiteVariable *v = slot;
    lite_release(v->name);
    lite_release(v->value);
}

static void arg(LiteRunSpec *spec, const char *value) {
    LiteString *s = text(value);
    lite_list_add(spec->args, &s);
}

static void variable(LiteRunSpec *spec, const char *name, const char *value) {
    LiteVariable v = {text(name), text(value)};
    lite_list_add(spec->variables, &v);
}

static void mode(LiteRunSpec *spec, const char *name) {
    lite_list_clear(spec->args);
    arg(spec, name);
}

static LiteListView bytes(LiteList *list) {
    LiteListView v;
    lite_list_view(&v, list);
    return v;
}

static void release_result(LiteRunResult result) {
    lite_list_release(result.output.bytes);
    lite_list_release(result.diagnostics.bytes);
}

static LiteRunResult execute(LiteRunSpec *spec, int tag, DWORD code) {
    LiteRunResult result;
    LiteProcessError error = {-1, 0, 0, 0};
    if (!lite_process_run(&result, &error, spec)) {
        fprintf(stderr, "unexpected stage=%d code=%d\n", error.stage, error.code);
        assert(0);
    }
    assert(error.tag == -1 && result.termination.tag == tag);
    if (tag == LITE_EXITED && (DWORD)result.termination.code != code) {
        LiteString *name = *(LiteString *const *)bytes(spec->args).data;
        fprintf(stderr, "%.*s exit=%u expected=%lu\n", (int)name->len, name->data,
                (unsigned)result.termination.code, code);
        assert(0);
    }
    assert(result.output.bytes && result.diagnostics.bytes);
    return result;
}

static void reject(LiteRunSpec *spec, int stage) {
    LiteRunResult result = {0};
    result.termination.tag = -1;
    LiteProcessError error;
    assert(!lite_process_run(&result, &error, spec));
    assert(result.termination.tag == -1 && !result.output.bytes && !result.diagnostics.bytes);
    assert(!error.tag && error.stage == stage && error.code);
}

static void env_value(const char *name, const wchar_t *expected) {
    LiteString *key = text(name);
    LiteEnvValue out;
    LiteEnvError error = {-1, 0, 0, 0};
    assert(lite_env_get(&out, &error, &key));
    assert(error.tag == -1 && out.present == (expected != NULL));
    LiteString *value = lite_platform_string(expected ? expected : L"");
    assert(out.value && lite_equal(value, out.value));
    lite_release(key);
    lite_release(value);
    lite_release(out.value);
}

static void check_env(const wchar_t *path) {
    assert(SetEnvironmentVariableW(L"A21_PARENT", L"private-a21-marker"));
    assert(SetEnvironmentVariableW(L"A21_VAR", L""));
    env_value("a21_VAR", L"");
    assert(SetEnvironmentVariableW(L"A21_VAR", L"工具 A😀"));
    env_value("A21_VAR", L"工具 A😀");
    wchar_t long_value[4097];
    wmemset(long_value, L'x', 4096);
    long_value[4096] = 0;
    assert(SetEnvironmentVariableW(L"A21_VAR", long_value));
    env_value("A21_VAR", long_value);
    assert(SetEnvironmentVariableW(L"A21_VAR", NULL));
    env_value("A21_VAR", NULL);

    LiteEnvValue out = {0};
    LiteEnvError error;
    LiteString *names[] = {text(""), text("bad=name"), text("bad_name"), text("A21_VAR")};
    names[2]->data[3] = 0;
    wchar_t invalid[] = {0xd800, 0};
    assert(SetEnvironmentVariableW(L"A21_VAR", invalid));
    for (int i = 0; i < 4; ++i) {
        assert(!lite_env_get(&out, &error, &names[i]) && !out.value);
        if (i == 3) assert(error.tag == ENV_SYSTEM && error.code == ERROR_NO_UNICODE_TRANSLATION);
        else assert(error.tag == ENV_INVALID_NAME);
        lite_release(names[i]);
    }
    assert(SetEnvironmentVariableW(L"A21_VAR", NULL));
    LitePath actual;
    assert(lite_env_executable_path(&actual, &error));
    LiteString *expected = lite_platform_string(path);
    assert(lite_equal(actual.text, expected));
    lite_release(actual.text);
    lite_release(expected);
    puts("env missing empty Unicode long invalid executable OK");
}

/* Once the child has started, drop the parent's copy of a deliberately
 * inheritable named event. It must cease to exist while the child is alive. */
static DWORD WINAPI close_sentinel(void *data) {
    HANDLE *events = data;
    assert(WaitForSingleObject(events[0], 10000) == WAIT_OBJECT_0);
    assert(CloseHandle(events[2]));
    assert(SetEvent(events[1]));
    return 0;
}

static void check_context(LiteRunSpec *spec) {
    mode(spec, "inherit");
    release_result(execute(spec, LITE_EXITED, 0));
    spec->environment = LITE_ENV_EXPLICIT;
    mode(spec, "empty");
    release_result(execute(spec, LITE_EXITED, 0));
    SECURITY_ATTRIBUTES sa = {sizeof(sa), NULL, TRUE};
    variable(spec, "a21_中", "=😀 工具");
    variable(spec, "A21_EMPTY", "");
    mode(spec, "context");
    LiteString *cwd = spec->working_directory.text;
    lite_retain(cwd);
    lite_list_add(spec->args, &cwd);
    HANDLE events[3];
    for (int i = 0; i < 3; ++i) {
        char name[64];
        sprintf_s(name, sizeof(name), "A21-%lu-%d", GetCurrentProcessId(), i);
        events[i] = CreateEventA(i == 2 ? &sa : NULL, TRUE, FALSE, name);
        assert(events[i] && GetLastError() != ERROR_ALREADY_EXISTS);
        arg(spec, name);
    }
    HANDLE thread = CreateThread(NULL, 0, close_sentinel, events, 0, NULL);
    assert(thread);
    release_result(execute(spec, LITE_EXITED, 0));
    assert(WaitForSingleObject(thread, 10000) == WAIT_OBJECT_0);
    assert(CloseHandle(thread) && CloseHandle(events[0]) && CloseHandle(events[1]));
    env_value("A21_PARENT", L"private-a21-marker");
    spec->environment = LITE_ENV_INHERIT;
    reject(spec, LITE_PROCESS_INVALID);
    spec->environment = LITE_ENV_EXPLICIT;
    variable(spec, "A21_中", "duplicate");
    reject(spec, LITE_PROCESS_INVALID);
    lite_list_clear(spec->variables);
    variable(spec, "bad=name", "x");
    reject(spec, LITE_PROCESS_INVALID);
    lite_list_clear(spec->variables);
    variable(spec, "", "");
    reject(spec, LITE_PROCESS_INVALID);
    lite_list_clear(spec->variables);
    for (int i = 0; i < 2; ++i) {
        LiteVariable v = {text("var"), text("val")};
        (i ? v.name : v.value)->data[1] = 0;
        lite_list_add(spec->variables, &v);
        reject(spec, LITE_PROCESS_INVALID);
        lite_list_clear(spec->variables);
    }
    spec->environment = LITE_ENV_INHERIT;
    puts("cwd explicit inherit empty duplicate NUL handle-list OK");
}

static void pattern(LiteOutput output, const char *prefix, const char *line, int32_t limit) {
    LiteListView v = bytes(output.bytes);
    size_t offset = strlen(prefix);
    assert(output.total == (int32_t)offset + 69632);
    assert(output.truncated == (limit < output.total));
    assert(v.count == (size_t)(limit < output.total ? limit : output.total));
    const unsigned char *p = v.data;
    for (size_t i = 0; i < v.count; ++i)
        assert(p[i] == (unsigned char)(i < offset ? prefix[i] : line[(i-offset) % 17]));
}

static void check_echo(LiteRunSpec *spec) {
    mode(spec, "echo");
    const char *args[] = {"", "A B", "x\"y", "C:\\A B\\", "Q&R", "%TEMP%", "中😀", "--flag"};
    for (int i = 0; i < 8; ++i) arg(spec, args[i]);
    const char *prefix = "0 \n3 A B\n3 x\"y\n7 C:\\A B\\\n3 Q&R\n6 %TEMP%\n7 中😀\n6 --flag\n";
    const int limits[][2] = {{69691, 69632}, {4096, 4096}, {0, 69633}, {47, 0}};
    assert(strlen(prefix) == 59);
    for (int i = 0; i < 4; ++i) {
        spec->stdout_limit = limits[i][0];
        spec->stderr_limit = limits[i][1];
        LiteRunResult result = execute(spec, LITE_EXITED, 7);
        pattern(result.output, prefix, "0123456789abcdef\n", spec->stdout_limit);
        pattern(result.diagnostics, "", "fedcba9876543210\n", spec->stderr_limit);
        release_result(result);
    }
    mode(spec, "echo");
    arg(spec, "\\\\\"");
    arg(spec, "\t\\");
    arg(spec, "a\\\\");
    spec->stdout_limit = 69650;
    LiteRunResult result = execute(spec, LITE_EXITED, 7);
    pattern(result.output, "3 \\\\\"\n2 \t\\\n3 a\\\\\n", "0123456789abcdef\n", spec->stdout_limit);
    release_result(result);
    puts("argv=8 exit=7 stdout=69691 stderr=69632 independent limits and escaping OK");
}

static void check_duplex(LiteRunSpec *spec) {
    mode(spec, "eof");
    release_result(execute(spec, LITE_EXITED, 0));
    lite_list_reserve(spec->input, 1048576, NULL);
    for (int i = 0; i < 1048576; ++i) {
        unsigned char value = (unsigned char)(255 - (i & 255));
        lite_list_add(spec->input, &value);
    }
    spec->stdout_limit = spec->stderr_limit = INT32_MAX;
    mode(spec, "duplex");
    LiteRunResult result = execute(spec, LITE_EXITED, 0);
    LiteListView out = bytes(result.output.bytes), err = bytes(result.diagnostics.bytes);
    assert(!result.output.truncated && out.count == 1310720 && result.output.total == 1310720);
    assert(!result.diagnostics.truncated && err.count == 262144 && result.diagnostics.total == 262144);
    for (int i = 0; i < 262144; ++i) {
        assert(((const unsigned char *)out.data)[i] == (unsigned char)i);
        assert(((const unsigned char *)err.data)[i] == (unsigned char)i);
    }
    assert(!memcmp((const unsigned char *)out.data + 262144, bytes(spec->input).data, 1048576));
    release_result(result);
    mode(spec, "wide");
    reject(spec, LITE_PROCESS_PIPE);
    mode(spec, "hold");
    spec->timeout_ms = 300;
    release_result(execute(spec, LITE_TIMED_OUT, 0));
    lite_list_clear(spec->input);
    puts("stdin=1048576 stdout=1310720 stderr=262144 binary EOF broken-pipe blocked-write OK");
}

static void check_tree(LiteRunSpec *spec) {
    spec->stdout_limit = spec->stderr_limit = 16;
    const char *names[] = {"late", "tree", "detached", "flood"};
    for (int i = 0; i < 4; ++i) {
        spec->timeout_ms = i == 0 ? 10000 : 750;
        mode(spec, names[i]);
        ULONGLONG start = GetTickCount64();
        LiteRunResult r = execute(spec, i == 0 ? LITE_EXITED : LITE_TIMED_OUT, 13);
        ULONGLONG duration = GetTickCount64() - start;
        LiteListView out = bytes(r.output.bytes);
        if (i == 3) {
            assert(out.count == 16 && r.output.truncated && r.output.total > 16);
        } else {
            DWORD pid;
            assert(out.count == sizeof(pid));
            memcpy(&pid, out.data, sizeof(pid));
            HANDLE child = OpenProcess(SYNCHRONIZE, FALSE, pid);
            if (child) {
                assert(WaitForSingleObject(child, 0) == WAIT_OBJECT_0);
                assert(CloseHandle(child));
            } else assert(GetLastError() == ERROR_INVALID_PARAMETER);
            if (!i) {
                assert(r.diagnostics.total == 4);
                assert(!memcmp(bytes(r.diagnostics.bytes).data, "late", 4));
            }
        }
        if (i) assert(duration >= 700 && duration < 7000);
        printf("%s %llu ms retained=%llu total=%d OK\n", names[i], duration, out.count, r.output.total);
        release_result(r);
    }
    spec->timeout_ms = 10000;
}

static void check_errors(LiteRunSpec *spec) {
    mode(spec, "wide");
    LiteRunResult r = execute(spec, LITE_EXITED, 0xf1234567u);
    assert(!r.output.total && !r.diagnostics.total && !r.output.truncated && !r.diagnostics.truncated);
    release_result(r);
    LiteRunSpec bad = *spec;
    bad.timeout_ms = 0;
    reject(&bad, LITE_PROCESS_INVALID);
    bad = *spec;
    bad.stderr_limit = -1;
    reject(&bad, LITE_PROCESS_INVALID);
    bad = *spec;
    bad.environment = 7;
    reject(&bad, LITE_PROCESS_INVALID);
    bad = *spec;
    bad.working_directory.text = text(".");
    reject(&bad, LITE_PROCESS_INVALID);
    lite_release(bad.working_directory.text);
    bad = *spec;
    const char *invalid[] = {"worker.exe", "C:\\test.Bat", "C:\\test.CMD", "C:\\foo.exe"};
    for (int i = 0; i < 4; ++i) {
        bad.executable.text = text(invalid[i]);
        if (i == 3) bad.executable.text->data[4] = 0;
        reject(&bad, LITE_PROCESS_INVALID);
        lite_release(bad.executable.text);
    }
    LiteString *suffix = text(".missing.exe");
    bad.executable.text = lite_concat(spec->executable.text, suffix);
    lite_release(suffix);
    for (int i = 0; i < 3; ++i) reject(&bad, LITE_PROCESS_START);
    lite_release(bad.executable.text);
    LiteString *nul = text("a b");
    nul->data[1] = 0;
    lite_list_add(spec->args, &nul);
    reject(spec, LITE_PROCESS_INVALID);
    mode(spec, "wide");
    for (int i = 0; i < 1024; ++i) arg(spec, "0123456789abcdef0123456789abcdef");
    reject(spec, LITE_PROCESS_INVALID);
    puts("exit=0xf1234567 invalid launch failure command length OK");
}

int wmain(int argc, wchar_t **argv) {
    assert(argc == 4);
    setvbuf(stdout, NULL, _IONBF, 0);
    check_env(argv[1]);
    LiteRunSpec spec = {
        {lite_platform_string(argv[2])}, lite_list_new(8, 8, NULL, release_arg),
        {lite_platform_string(argv[3])}, LITE_ENV_INHERIT,
        lite_list_new(16, 8, NULL, release_variable), lite_list_new(1, 1, NULL, NULL),
        0, 0, 10000
    };
    mode(&spec, "wide");
    release_result(execute(&spec, LITE_EXITED, 0xf1234567u));
    /* Warm up the OS's missing-program path independently of the runtime. */
    STARTUPINFOW si = {0};
    PROCESS_INFORMATION pi;
    si.cb = sizeof(si);
    wchar_t missing[32768];
    swprintf_s(missing, 32768, L"%ls.missing.exe", argv[2]);
    assert(!CreateProcessW(missing, NULL, NULL, NULL, FALSE, CREATE_NO_WINDOW,
                           NULL, NULL, &si, &pi));
    assert(GetLastError() == ERROR_FILE_NOT_FOUND);
    wchar_t cwd[32768], current[32768];
    assert(GetCurrentDirectoryW(32768, cwd));
    DWORD before, after;
    assert(GetProcessHandleCount(GetCurrentProcess(), &before));
    check_context(&spec);
    check_echo(&spec);
    check_duplex(&spec);
    check_tree(&spec);
    check_errors(&spec);
    assert(GetCurrentDirectoryW(32768, current) && !wcscmp(cwd, current));
    assert(GetProcessHandleCount(GetCurrentProcess(), &after));
    printf("handles before=%lu after=%lu\n", before, after);
    assert(before == after);
    lite_release(spec.executable.text);
    lite_release(spec.working_directory.text);
    lite_list_release(spec.args);
    lite_list_release(spec.input);
    lite_list_release(spec.variables);
#ifdef LITE_TEST
    lite_report();
#endif
    return 0;
}
