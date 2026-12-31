#include "process.h"

#include <process.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* NUL is data inside a Lite string, but never in a Win32 string argument. */
static wchar_t *wide_string(const LiteString *s) {
    if (s->len > INT32_MAX || memchr(s->data, 0, s->len)) return NULL;
    const char *bytes = (const char *)s->data;
    int n = s->len ? MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, bytes, (int)s->len, NULL, 0) : 0;
    if (s->len && !n) return NULL;
    wchar_t *wide = lite_alloc(((size_t)n + 1) * sizeof(wchar_t));
    if (n && !MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, bytes, (int)s->len, wide, n)) {
        lite_free(wide);
        return NULL;
    }
    wide[n] = 0;
    return wide;
}

static wchar_t *variable_name(const LiteString *name) {
    if (!name->len || memchr(name->data, '=', name->len)) return NULL;
    return wide_string(name);
}

static int32_t env_fail(LiteEnvError *error, int32_t tag, DWORD code) {
    *error = (LiteEnvError){tag, 0, (int32_t)code, 0};
    return 0;
}

int32_t lite_env_get(LiteEnvValue *out, LiteEnvError *error, LiteString *const *name) {
    wchar_t *key = variable_name(*name);
    if (!key) return env_fail(error, ENV_INVALID_NAME, 0);
    DWORD capacity = 256;
    wchar_t *buffer = NULL;
    DWORD code;
    for (;;) {
        buffer = lite_resize(buffer, sizeof(wchar_t) * capacity);
        buffer[0] = 0;
        SetLastError(ERROR_SUCCESS);
        DWORD n = GetEnvironmentVariableW(key, buffer, capacity);
        code = n ? ERROR_SUCCESS : GetLastError();
        if (n < capacity) break;
        capacity = n;
    }
    lite_free(key);
    int present = code != ERROR_ENVVAR_NOT_FOUND;
    if (!present) buffer[0] = 0;
    LiteString *value = (!present || !code) ? lite_platform_string(buffer) : NULL;
    lite_free(buffer);
    if (!value) return env_fail(error, ENV_SYSTEM, code ? code : ERROR_NO_UNICODE_TRANSLATION);
    *out = (LiteEnvValue){value, present};
    return 1;
}

int32_t lite_env_executable_path(LitePath *out, LiteEnvError *error) {
    DWORD capacity = 256;
    wchar_t *buffer = NULL;
    for (;;) {
        buffer = lite_resize(buffer, sizeof(wchar_t) * capacity);
        DWORD n = GetModuleFileNameW(NULL, buffer, capacity);
        if (!n) {
            DWORD code = GetLastError();
            lite_free(buffer);
            return env_fail(error, ENV_SYSTEM, code);
        }
        if (n < capacity) break;
        capacity *= 2;
    }
    /* Strip only the extended DOS/UNC prefix. Apply the same lexical
     * validation as path.Parse before introducing a Path into the program. */
    wchar_t *path = buffer;
    if (!_wcsnicmp(path, L"\\\\?\\UNC\\", 8)) {
        path += 6;
        path[0] = L'\\';
    } else if (!wcsncmp(path, L"\\\\?\\", 4) && path[4] && path[5] == L':') {
        path += 4;
    }
    LiteString *text = lite_platform_string(path);
    lite_free(buffer);
    if (!text) return env_fail(error, ENV_SYSTEM, ERROR_NO_UNICODE_TRANSLATION);
    int32_t ignored;
    int32_t ok = lite_fs_parse(out, &ignored, &text);
    lite_release(text);
    return ok || env_fail(error, ENV_INVALID_NAME, 0);
}

typedef struct { wchar_t *key, *value; } Variable;

static int compare_keys(const void *a, const void *b) {
    const Variable *left = a, *right = b;
    return CompareStringOrdinal(left->key, -1, right->key, -1, TRUE) - CSTR_EQUAL;
}

/* Sort a private copy. Reject case aliases instead of silently choosing one
 * of the values. Even an entirely empty explicit environment has two NULs. */
static wchar_t *environment_block(const LiteList *list) {
    LiteListView view;
    lite_list_view(&view, list);
    const LiteVariable *entries = view.data;
    Variable *vars = lite_alloc(view.count * sizeof(*vars));
    size_t count = 0, length = view.count ? 1 : 2;
    wchar_t *block = NULL;
    for (size_t i = 0; i < view.count; ++i) {
        Variable *item = &vars[count++];
        item->key = variable_name(entries[i].name);
        item->value = wide_string(entries[i].value);
        if (!item->key || !item->value) goto done;
        length += wcslen(item->key) + wcslen(item->value) + 2;
        if (length > INT32_MAX / sizeof(wchar_t)) goto done;
    }
    qsort(vars, count, sizeof(*vars), compare_keys);
    for (size_t i = 1; i < count; ++i)
        if (compare_keys(&vars[i-1], &vars[i]) != -1) goto done;
    block = lite_alloc(length * sizeof(wchar_t));
    wchar_t *next = block;
    if (!count) *next++ = 0;
    for (size_t i = 0; i < count; ++i) {
        size_t key = wcslen(vars[i].key), value = wcslen(vars[i].value);
        wmemcpy(next, vars[i].key, key);
        next += key;
        *next++ = L'=';
        wmemcpy(next, vars[i].value, value + 1);
        next += value + 1;
    }
    *next = 0;
done:
    for (size_t i = 0; i < count; ++i) {
        lite_free(vars[i].key);
        lite_free(vars[i].value);
    }
    lite_free(vars);
    return block;
}

enum { COMMAND_CAPACITY = 32767 };

/* MSVC argv parsing: double a run of backslashes before a literal quote
 * or the closing quote. Quote every argument, including empty strings. */
static int append_argument(wchar_t *line, size_t *used, const wchar_t *arg) {
    if (*used + 3 >= COMMAND_CAPACITY) return 0;
    if (*used) line[(*used)++] = L' ';
    line[(*used)++] = L'"';
    for (;;) {
        size_t slashes = 0;
        while (*arg == L'\\') { ++arg; ++slashes; }
        if (!*arg || *arg == L'"') slashes = 2 * slashes + (*arg == L'"');
        if (*used + slashes + 1 >= COMMAND_CAPACITY) return 0;
        wmemset(line + *used, L'\\', slashes);
        *used += slashes;
        if (!*arg) break;
        line[(*used)++] = *arg++;
    }
    line[(*used)++] = L'"';
    line[*used] = 0;
    return 1;
}

static int command_line(wchar_t *line, const wchar_t *exe, const LiteList *args) {
    size_t used = 0;
    if (!append_argument(line, &used, exe)) return 0;
    LiteListView view;
    lite_list_view(&view, args);
    LiteString *const *values = view.data;
    for (size_t i = 0; i < view.count; ++i) {
        wchar_t *arg = wide_string(values[i]);
        int ok = arg && append_argument(line, &used, arg);
        lite_free(arg);
        if (!ok) return 0;
    }
    return 1;
}

static int absolute(const wchar_t *path) {
    return path && path[0] && !wcschr(path, L'"') &&
           ((path[1] == L':' && path[2] == L'\\') || (path[0] == L'\\' && path[1] == L'\\'));
}

enum { CHUNK = 16384, CLEANUP_MS = 5000 };

typedef struct {
    HANDLE pipe;
    OVERLAPPED op;
    int pending;
    /* Input borrows spec.input, the other channels grow a bounded prefix. */
    LiteListView input;
    unsigned char *prefix;
    size_t used, capacity, limit;
    int32_t total;
    unsigned char buffer[CHUNK];
} Channel;

typedef struct {
    LiteProcessError failure;
    HANDLE job, child[3];
    PROCESS_INFORMATION process;
    Channel streams[3];
    int timed_out, reaped, stopping, cancelled;
    HANDLE cancel;
} Run;

/* An unconfirmed cleanup outranks the original failure. No output slot is
 * touched until the process tree, all I/O and all handles are accounted for. */
static int fail_run(Run *run, int stage, DWORD code) {
    if (!run->failure.stage || (stage == LITE_PROCESS_CLEANUP && run->failure.stage != stage))
        run->failure = (LiteProcessError){0, 0, stage, (int32_t)code};
    return 0;
}

static void close_handle(Run *run, HANDLE *slot) {
    if (*slot && !CloseHandle(*slot)) fail_run(run, LITE_PROCESS_CLEANUP, GetLastError());
    *slot = NULL;
}

/* Only the parent end is overlapped. The child sees ordinary blocking byte
 * pipes. Never attach to a pre-existing server or a foreign client. */
static int make_pipe(Run *run, int i) {
    static LONG sequence;
    Channel *c = &run->streams[i];
    c->op.hEvent = CreateEventW(NULL, TRUE, FALSE, NULL);
    if (!c->op.hEvent) return fail_run(run, LITE_PROCESS_PIPE, GetLastError());
    wchar_t name[96];
    swprintf_s(name, 96, L"\\\\.\\pipe\\lite-%lu-%lu", GetCurrentProcessId(),
               (DWORD)InterlockedIncrement(&sequence));
    DWORD access = i ? PIPE_ACCESS_INBOUND : PIPE_ACCESS_OUTBOUND;
    HANDLE pipe = CreateNamedPipeW(name, access | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                                   PIPE_TYPE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                                   1, CHUNK, CHUNK, 0, NULL);
    if (pipe == INVALID_HANDLE_VALUE) return fail_run(run, LITE_PROCESS_PIPE, GetLastError());
    c->pipe = pipe;
    SECURITY_ATTRIBUTES sa = {sizeof(sa), NULL, TRUE};
    HANDLE client = CreateFileW(name, i ? GENERIC_WRITE : GENERIC_READ, 0, &sa, OPEN_EXISTING,
                                SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION, NULL);
    if (client == INVALID_HANDLE_VALUE) return fail_run(run, LITE_PROCESS_PIPE, GetLastError());
    run->child[i] = client;
    ULONG client_pid;
    if (!GetNamedPipeClientProcessId(pipe, &client_pid))
        return fail_run(run, LITE_PROCESS_PIPE, GetLastError());
    if (client_pid != GetCurrentProcessId()) return fail_run(run, LITE_PROCESS_PIPE, ERROR_ACCESS_DENIED);
    return 1;
}

static int start_process(Run *run, const wchar_t *exe, wchar_t *line, const wchar_t *cwd,
                         wchar_t *environment) {
    run->job = CreateJobObjectW(NULL, NULL);
    if (!run->job) return fail_run(run, LITE_PROCESS_START, GetLastError());
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION limits = {0};
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if (!SetInformationJobObject(run->job, JobObjectExtendedLimitInformation, &limits, sizeof(limits)))
        return fail_run(run, LITE_PROCESS_START, GetLastError());
    for (int i = 0; i < 3; ++i)
        if (!make_pipe(run, i)) return 0;

    /* Atomic assignment prevents a child spawning outside the job between
     * launch and assignment. No fallback to unrestricted inheritance. */
    STARTUPINFOEXW si = {0};
    si.StartupInfo.cb = sizeof(si);
    si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    si.StartupInfo.hStdInput = run->child[0];
    si.StartupInfo.hStdOutput = run->child[1];
    si.StartupInfo.hStdError = run->child[2];
    SIZE_T size = 0;
    InitializeProcThreadAttributeList(NULL, 2, 0, &size);
    if (!size) return fail_run(run, LITE_PROCESS_START, GetLastError());
    si.lpAttributeList = lite_alloc(size);
    BOOL ready = InitializeProcThreadAttributeList(si.lpAttributeList, 2, 0, &size);
    DWORD flags = CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW;
    if (!ready ||
        !UpdateProcThreadAttribute(si.lpAttributeList, 0, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                                   run->child, sizeof(run->child), NULL, NULL) ||
        !UpdateProcThreadAttribute(si.lpAttributeList, 0, PROC_THREAD_ATTRIBUTE_JOB_LIST,
                                   &run->job, sizeof(run->job), NULL, NULL) ||
        !CreateProcessW(exe, line, NULL, NULL, TRUE, flags, environment, cwd,
                        &si.StartupInfo, &run->process))
        fail_run(run, LITE_PROCESS_START, GetLastError());
    if (ready) DeleteProcThreadAttributeList(si.lpAttributeList);
    lite_free(si.lpAttributeList);
    for (int i = 0; i < 3; ++i) close_handle(run, &run->child[i]);
    close_handle(run, &run->process.hThread);
    return !run->failure.stage;
}

static void capture(Channel *c, DWORD n) {
    if (c->total >= 0)
        c->total = n > (DWORD)(INT32_MAX - c->total) ? -1 : c->total + (int32_t)n;
    size_t take = n < c->limit - c->used ? n : c->limit - c->used;
    if (!take) return;
    if (c->used + take > c->capacity) {
        size_t capacity = c->capacity ? 2 * c->capacity : CHUNK;
        c->capacity = capacity < c->limit ? capacity : c->limit;
        c->prefix = lite_resize(c->prefix, c->capacity);
    }
    memcpy(c->prefix + c->used, c->buffer, take);
    c->used += take;
}

static LiteOutput finish_output(const Channel *c) {
    LiteListView view = {c->prefix, c->used};
    LiteList *bytes = lite_list_copy(&view, 1, 1, NULL, NULL);
    return (LiteOutput){bytes, c->total, c->total != (int32_t)c->used};
}

/* Advance at most one chunk per stream each pass. Even a synchronous flood
 * cannot starve the other streams or prevent checking the deadline. */
static void advance(Run *run, int i) {
    Channel *c = &run->streams[i];
    DWORD n = 0;
    BOOL ok;
    if (c->pending) {
        ok = GetOverlappedResult(c->pipe, &c->op, &n, FALSE);
        if (!ok && GetLastError() == ERROR_IO_INCOMPLETE) return;
        c->pending = 0;
    } else if (i) {
        ok = ReadFile(c->pipe, c->buffer, CHUNK, &n, &c->op);
    } else {
        size_t left = c->input.count - c->used;
        if (!left || run->stopping) {
            close_handle(run, &c->pipe);
            return;
        }
        ok = WriteFile(c->pipe, (const unsigned char *)c->input.data + c->used,
                       left < CHUNK ? (DWORD)left : CHUNK, &n, &c->op);
    }
    if (!ok) {
        DWORD code = GetLastError();
        if (code == ERROR_IO_PENDING) c->pending = 1;
        else if ((i || run->stopping) &&
                 (code == ERROR_BROKEN_PIPE || code == ERROR_NO_DATA || code == ERROR_PIPE_NOT_CONNECTED))
            close_handle(run, &c->pipe);
        else fail_run(run, LITE_PROCESS_PIPE, code);
    } else if (i) {
        capture(c, n);
    } else if (n) {
        c->used += n;
    } else {
        fail_run(run, LITE_PROCESS_PIPE, ERROR_WRITE_FAULT);
    }
}

/* A signalled process does not imply EOF or an empty job. Conversely a
 * descendant may close all three handles and still keep working. */
static int job_empty(Run *run, int stage) {
    JOBOBJECT_BASIC_ACCOUNTING_INFORMATION info;
    if (!QueryInformationJobObject(run->job, JobObjectBasicAccountingInformation,
                                   &info, sizeof(info), NULL))
        return fail_run(run, stage, GetLastError());
    return !info.ActiveProcesses;
}

static void wait_for_exit(Run *run, HANDLE process, ULONGLONG deadline) {
    ULONGLONG now = GetTickCount64();
    DWORD status = WaitForSingleObject(process, now < deadline ? (DWORD)(deadline - now) : 0);
    if (status != WAIT_OBJECT_0)
        fail_run(run, LITE_PROCESS_CLEANUP, status == WAIT_FAILED ? GetLastError() : WAIT_TIMEOUT);
}

/* The job's active count can reach zero before a terminated process handle
 * signals. Pin the live descendants during termination and wait for both
 * signals and zero active processes (including any late arrivals). */
static void stop_tree(Run *run, DWORD code, ULONGLONG deadline) {
    JOBOBJECT_BASIC_PROCESS_ID_LIST *ids = NULL;
    DWORD size = 256;
    for (;;) {
        ids = lite_resize(ids, size);
        if (QueryInformationJobObject(run->job, JobObjectBasicProcessIdList, ids, size, NULL)) break;
        DWORD reason = GetLastError();
        if (reason != ERROR_MORE_DATA || size > MAXDWORD / 2 || GetTickCount64() >= deadline) {
            fail_run(run, LITE_PROCESS_CLEANUP, reason);
            ids->NumberOfProcessIdsInList = 0;
            break;
        }
        size *= 2;
    }
    DWORD count = ids->NumberOfProcessIdsInList;
    HANDLE *children = lite_alloc(count * sizeof(HANDLE));
    for (DWORD i = 0; i < count; ++i) {
        DWORD pid = (DWORD)ids->ProcessIdList[i];
        children[i] = NULL;
        if (pid == run->process.dwProcessId) continue;
        children[i] = OpenProcess(SYNCHRONIZE, FALSE, pid);
        if (!children[i] && GetLastError() != ERROR_INVALID_PARAMETER)
            fail_run(run, LITE_PROCESS_CLEANUP, GetLastError());
    }
    lite_free(ids);
    BOOL stopped = TerminateJobObject(run->job, code);
    if (!stopped) fail_run(run, LITE_PROCESS_CLEANUP, GetLastError());
    else wait_for_exit(run, run->process.hProcess, deadline);
    for (DWORD i = 0; i < count; ++i) {
        if (stopped && children[i]) wait_for_exit(run, children[i], deadline);
        close_handle(run, &children[i]);
    }
    lite_free(children);
    while (stopped) {
        if (job_empty(run, LITE_PROCESS_CLEANUP)) {
            run->reaped = 1;
            break;
        }
        if (run->failure.stage == LITE_PROCESS_CLEANUP) break;
        if (GetTickCount64() >= deadline) {
            fail_run(run, LITE_PROCESS_CLEANUP, WAIT_TIMEOUT);
            break;
        }
        Sleep(1);
    }
}

static int pump(Run *run, ULONGLONG deadline) {
    int exited = 0;
    while (!run->failure.stage) {
        ULONGLONG now = GetTickCount64();
        DWORD cancel = WAIT_TIMEOUT;
        if (!run->stopping && run->cancel) {
            cancel = WaitForSingleObject(run->cancel, 0);
            if (cancel == WAIT_FAILED) return fail_run(run, LITE_PROCESS_WAIT, GetLastError());
        }
        if (now >= deadline || cancel == WAIT_OBJECT_0) {
            if (run->stopping) return fail_run(run, LITE_PROCESS_CLEANUP, WAIT_TIMEOUT);
            run->stopping = 1;
            run->timed_out = now >= deadline;
            if (!run->timed_out) {
                DWORD root = WaitForSingleObject(run->process.hProcess, 0);
                if (root == WAIT_FAILED) return fail_run(run, LITE_PROCESS_WAIT, GetLastError());
                run->cancelled = root == WAIT_TIMEOUT;
            }
            deadline = now + CLEANUP_MS;
            if (!run->reaped) stop_tree(run, run->timed_out ? ERROR_TIMEOUT : ERROR_CANCELLED, deadline);
            if (run->failure.stage) return 0;
        }
        HANDLE waits[5];
        DWORD count = 0;
        int progress = 0;
        for (int i = 0; i < 3; ++i) {
            Channel *c = &run->streams[i];
            if (!c->pipe) continue;
            advance(run, i);
            if (run->failure.stage) return 0;
            if (c->pending) waits[count++] = c->op.hEvent;
            else if (c->pipe) progress = 1;
        }
        if (progress) continue;
        DWORD root_index = count;
        if (!exited) waits[count++] = run->process.hProcess;
        else if (!run->reaped) {
            run->reaped = job_empty(run, run->stopping ? LITE_PROCESS_CLEANUP : LITE_PROCESS_WAIT);
            if (run->failure.stage) return 0;
        }
        if (!count && run->reaped) return 1;
        now = GetTickCount64();
        if (now >= deadline) continue;
        DWORD delay = (DWORD)(deadline - now);
        if (run->cancel && !run->stopping) {
            // A job can empty without signalling a pipe or the root again.
            if (!count && delay > 10) delay = 10;
            waits[count++] = run->cancel;
        }
        if (!count) {
            Sleep(delay < 10 ? delay : 10);
            continue;
        }
        DWORD state = WaitForMultipleObjects(count, waits, FALSE, delay);
        if (state == WAIT_FAILED) return fail_run(run, LITE_PROCESS_WAIT, GetLastError());
        if (!exited && state == WAIT_OBJECT_0 + root_index) exited = 1;
    }
    return 0;
}

static void cleanup(Run *run) {
    if (run->process.hProcess && !run->reaped && !run->stopping)
        stop_tree(run, ERROR_PROCESS_ABORTED, GetTickCount64() + CLEANUP_MS);
    close_handle(run, &run->job);
    close_handle(run, &run->process.hProcess);
    for (int i = 0; i < 3; ++i) {
        Channel *c = &run->streams[i];
        close_handle(run, &run->child[i]);
        /* Never release a borrowed input buffer or an OVERLAPPED structure
         * until cancellation or a racing local pipe completion is observed. */
        if (c->pending) {
            DWORD n;
            if (!CancelIoEx(c->pipe, &c->op) && GetLastError() != ERROR_NOT_FOUND)
                fail_run(run, LITE_PROCESS_CLEANUP, GetLastError());
            GetOverlappedResult(c->pipe, &c->op, &n, TRUE);
        }
        close_handle(run, &c->pipe);
        close_handle(run, &c->op.hEvent);
    }
}

static int launch(Run *run, const LiteRunSpec *spec) {
    if (spec->stdout_limit < 0 || spec->stderr_limit < 0 || spec->timeout_ms <= 0 ||
        (spec->environment != LITE_ENV_INHERIT && spec->environment != LITE_ENV_EXPLICIT) ||
        (spec->environment == LITE_ENV_INHERIT && lite_list_count(spec->variables)))
        return fail_run(run, LITE_PROCESS_INVALID, ERROR_INVALID_PARAMETER);

    wchar_t *exe = wide_string(spec->executable.text);
    wchar_t *cwd = wide_string(spec->working_directory.text);
    wchar_t *line = lite_alloc(COMMAND_CAPACITY * sizeof(wchar_t));
    wchar_t *environment = NULL;
    const wchar_t *ext = exe ? wcsrchr(exe, L'.') : NULL;
    if (!absolute(exe) || !absolute(cwd) ||
        (ext && (!_wcsicmp(ext, L".bat") || !_wcsicmp(ext, L".cmd"))) ||
        !command_line(line, exe, spec->args) ||
        (spec->environment == LITE_ENV_EXPLICIT && !(environment = environment_block(spec->variables))))
        fail_run(run, LITE_PROCESS_INVALID, ERROR_INVALID_PARAMETER);
    else if (wcslen(exe) >= MAX_PATH) {
        /* Only lpApplicationName needs the extended DOS/UNC spelling.
         * Preserve argv[0], relative arguments and the requested cwd. */
        LiteFsError error;
        wchar_t *image = lite_fs_native_path(&spec->executable, &error);
        if (!image) fail_run(run, LITE_PROCESS_START, (DWORD)error.value);
        else start_process(run, image, line, cwd, environment);
        lite_free(image);
    } else
        start_process(run, exe, line, cwd, environment);
    lite_free(environment);
    lite_free(line);
    lite_free(cwd);
    lite_free(exe);
    return !run->failure.stage;
}

int32_t lite_process_run(LiteRunResult *out, LiteProcessError *error, const LiteRunSpec *spec) {
    Run run = {0};
    DWORD code = 0;
    if (launch(&run, spec)) {
        lite_list_view(&run.streams[0].input, spec->input);
        run.streams[1].limit = (size_t)spec->stdout_limit;
        run.streams[2].limit = (size_t)spec->stderr_limit;
        if (pump(&run, GetTickCount64() + (DWORD)spec->timeout_ms) && !run.timed_out &&
            !GetExitCodeProcess(run.process.hProcess, &code))
            fail_run(&run, LITE_PROCESS_WAIT, GetLastError());
    }
    cleanup(&run);
    if (run.failure.stage) {
        *error = run.failure;
    } else {
        out->termination = (LiteTermination){run.timed_out ? LITE_TIMED_OUT : LITE_EXITED,
                                             0, (int32_t)code, 0};
        out->output = finish_output(&run.streams[1]);
        out->diagnostics = finish_output(&run.streams[2]);
    }
    lite_free(run.streams[1].prefix);
    lite_free(run.streams[2].prefix);
    return !run.failure.stage;
}

// Start snapshots stdin. Workers own only raw buffers and OS handles,
// never a Lite reference or a borrowed view into the caller's storage.
// A failed join leaves the worker's reference alive until I/O is quiescent.
typedef struct {
    Run run;
    HANDLE thread;
    ULONGLONG deadline;
    DWORD code;
    volatile LONG refs;
} Child;

static void release_child(Child *child) {
    if (InterlockedDecrement(&child->refs)) return;
    Run *run = &child->run;
    if (run->cancel) CloseHandle(run->cancel);
    lite_free((void *)run->streams[0].input.data);
    lite_free(run->streams[1].prefix);
    lite_free(run->streams[2].prefix);
    lite_free(child);
}

static unsigned __stdcall supervise(void *arg) {
    Child *child = arg;
    Run *run = &child->run;
    if (pump(run, child->deadline) && !run->timed_out) {
        if (!GetExitCodeProcess(run->process.hProcess, &child->code))
            fail_run(run, LITE_PROCESS_WAIT, GetLastError());
        // The root can exit independently between the cancellation check
        // and TerminateJobObject. Preserve that observed status.
        if (child->code != ERROR_CANCELLED) run->cancelled = 0;
    }
    cleanup(run);
    release_child(child);
    return 0;
}

int32_t lite_process_start(LiteResource *out, LiteProcessError *error, const LiteRunSpec *spec) {
    Child *child = lite_alloc(sizeof(*child));
    memset(child, 0, sizeof(*child));
    Run *run = &child->run;
    run->cancel = CreateEventW(NULL, TRUE, FALSE, NULL);
    if (!run->cancel) fail_run(run, LITE_PROCESS_START, GetLastError());
    else if (launch(run, spec)) {
        child->deadline = GetTickCount64() + (DWORD)spec->timeout_ms;
        LiteListView input;
        lite_list_view(&input, spec->input);
        if (input.count) {
            void *copy = lite_alloc(input.count);
            memcpy(copy, input.data, input.count);
            run->streams[0].input = (LiteListView){copy, input.count};
        }
        run->streams[1].limit = (size_t)spec->stdout_limit;
        run->streams[2].limit = (size_t)spec->stderr_limit;
        child->refs = 2;
        child->thread = (HANDLE)_beginthreadex(NULL, 0, supervise, child, 0, NULL);
        if (child->thread) {
            out->handle = child;
            return 1;
        }
        fail_run(run, LITE_PROCESS_START, ERROR_NOT_ENOUGH_MEMORY);
    }
    cleanup(run);
    close_handle(run, &run->cancel);
    *error = run->failure;
    child->refs = 1;
    release_child(child);
    return 0;
}

int32_t lite_process_poll(uint8_t *out, LiteProcessError *error, LiteResource *slot, const int32_t *wait_ms) {
    Child *child = slot->handle;
    if (!child || *wait_ms < 0) {
        *error = (LiteProcessError){0, 0, LITE_PROCESS_INVALID, ERROR_INVALID_PARAMETER};
        return 0;
    }
    DWORD status = WaitForSingleObject(child->thread, (DWORD)*wait_ms);
    if (status == WAIT_FAILED) {
        *error = (LiteProcessError){0, 0, LITE_PROCESS_WAIT, (int32_t)GetLastError()};
        return 0;
    }
    *out = status == WAIT_OBJECT_0;
    return 1;
}

static int32_t join_child(LiteChildResult *out, LiteProcessError *error, LiteResource *slot, int cancel) {
    Child *child = slot->handle;
    slot->handle = NULL;
    if (!child) {
        *error = (LiteProcessError){0, 0, LITE_PROCESS_INVALID, ERROR_INVALID_HANDLE};
        return 0;
    }
    Run *run = &child->run;
    DWORD join_error = cancel && !SetEvent(run->cancel) ? GetLastError() : 0;
    ULONGLONG now = GetTickCount64();
    DWORD wait = CLEANUP_MS;
    if (!cancel && now < child->deadline) wait += (DWORD)(child->deadline - now);
    DWORD status = WaitForSingleObject(child->thread, wait);
    if (status != WAIT_OBJECT_0) {
        join_error = status == WAIT_FAILED ? GetLastError() : WAIT_TIMEOUT;
        SetEvent(run->cancel);
    }
    if (!CloseHandle(child->thread)) join_error = GetLastError();
    if (status == WAIT_OBJECT_0) close_handle(run, &run->cancel);
    if (join_error) *error = (LiteProcessError){0, 0, LITE_PROCESS_CLEANUP, (int32_t)join_error};
    else if (run->failure.stage) *error = run->failure;
    else {
        if (out) {
            out->result.termination = (LiteTermination){run->timed_out ? LITE_TIMED_OUT : LITE_EXITED,
                                                       0, (int32_t)child->code, 0};
            out->result.output = finish_output(&run->streams[1]);
            out->result.diagnostics = finish_output(&run->streams[2]);
            out->cancelled = (uint8_t)run->cancelled;
        }
        release_child(child);
        return 1;
    }
    release_child(child);
    return 0;
}

int32_t lite_process_wait(LiteChildResult *out, LiteProcessError *error, LiteResource *slot) {
    return join_child(out, error, slot, 0);
}

int32_t lite_process_cancel(LiteChildResult *out, LiteProcessError *error, LiteResource *slot) {
    return join_child(out, error, slot, 1);
}

void lite_process_drop_child(LiteResource *slot) {
    LiteProcessError ignored;
    if (slot->handle) join_child(NULL, &ignored, slot, 1);
}
