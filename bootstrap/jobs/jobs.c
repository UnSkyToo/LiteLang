/* Bounded process fan-out for the synchronous v0.6 process ABI. The caller
 * owns the enclosing kill-on-close job and timeout. Workers inherit that
 * job. No shell, path search, manifest access or publication in this helper.
 * argv: workers count absolute-exe generation [shared build arguments...] */
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <wchar.h>

typedef struct {
    int index;
    DWORD pid, code;
    LONGLONG start, end;
    HANDLE receipt;
    char hash[67];
} Task;

static LONGLONG frequency, origin;

static LONGLONG now(void) {
    LARGE_INTEGER counter;
    QueryPerformanceCounter(&counter);
    return (counter.QuadPart - origin) * 1000000 / frequency;
}

static int append(wchar_t **out, const wchar_t *arg, wchar_t *end) {
    wchar_t *p = *out;
    if (2 * wcslen(arg) + 4 > (size_t)(end - p)) return 0;
    if (p != end - 32768) *p++ = L' ';
    *p++ = L'"';
    for (;;) {
        size_t n = 0;
        while (*arg == L'\\') { ++arg; ++n; }
        if (!*arg || *arg == L'"') n *= 2;
        while (n--) *p++ = L'\\';
        if (!*arg) break;
        if (*arg == L'"') *p++ = L'\\';
        *p++ = *arg++;
    }
    *p++ = L'"';
    *p = 0;
    *out = p;
    return 1;
}

static HANDLE start(Task *task, int argc, wchar_t **argv) {
    wchar_t index[16], line[32768], *p = line, *end = line + 32768;
    swprintf_s(index, 16, L"%d", task->index);
    if (!append(&p, argv[3], end) || !append(&p, L"build", end) ||
        !append(&p, L"--internal-stage", end) || !append(&p, index, end)) return NULL;
    for (int i = 4; i < argc; ++i)
        if (!append(&p, argv[i], end)) return NULL;

    /* The worker returns one SHA-256 line. Long diagnostics and artifacts
     * go to its private directory. Only this pipe writer is inheritable. */
    STARTUPINFOEXW extended = {0};
    STARTUPINFOW *si = &extended.StartupInfo;
    PROCESS_INFORMATION pi = {0};
    si->cb = sizeof(extended);
    si->dwFlags = STARTF_USESTDHANDLES;
    if (!CreatePipe(&task->receipt, &si->hStdOutput, NULL, 4096)) return NULL;
    SIZE_T size = 0;
    InitializeProcThreadAttributeList(NULL, 1, 0, &size);
    extended.lpAttributeList = malloc(size);
    if (!extended.lpAttributeList ||
        !InitializeProcThreadAttributeList(extended.lpAttributeList, 1, 0, &size)) {
        free(extended.lpAttributeList);
        CloseHandle(si->hStdOutput);
        return NULL;
    }
    task->start = now();
    BOOL ok = SetHandleInformation(si->hStdOutput, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) &&
        UpdateProcThreadAttribute(extended.lpAttributeList, 0, PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
                                  &si->hStdOutput, sizeof(HANDLE), NULL, NULL) &&
        CreateProcessW(argv[3], line, NULL, NULL, TRUE, CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT,
                       NULL, NULL, si, &pi);
    DeleteProcThreadAttributeList(extended.lpAttributeList);
    free(extended.lpAttributeList);
    CloseHandle(si->hStdOutput);
    if (!ok) return NULL;
    task->pid = pi.dwProcessId;
    CloseHandle(pi.hThread);
    return pi.hProcess;
}

static int finish(Task *t, HANDLE process) {
    DWORD n = 0;
    t->end = now();
    if (!GetExitCodeProcess(process, &t->code) ||
        !ReadFile(t->receipt, t->hash, 66, &n, NULL) || n < 65 ||
        strspn(t->hash, "0123456789abcdef") != 64 || t->hash[n-1] != '\n') return 0;
    t->hash[64] = 0;
    return 1;
}

int wmain(int argc, wchar_t **argv) {
    BOOL nested = FALSE;
    if (argc < 6 || !IsProcessInJob(GetCurrentProcess(), NULL, &nested) || !nested) return 2;
    long workers = wcstol(argv[1], NULL, 10), count = wcstol(argv[2], NULL, 10);
    if (workers < 1 || workers > 2 || count < workers || count > 65536 ||
        wcslen(argv[3]) < 3 || argv[3][1] != L':' || argv[3][2] != L'\\') return 2;
    LARGE_INTEGER f, epoch;
    if (!QueryPerformanceFrequency(&f) || !QueryPerformanceCounter(&epoch)) return 2;
    frequency = f.QuadPart;
    origin = epoch.QuadPart;
    Task *tasks = calloc((size_t)count, sizeof(*tasks));
    if (!tasks) return 2;
    HANDLE active[2];
    int slots[2], next = 0, stop = 0, failed = 0;
    DWORD running = 0;
    while (running || (!stop && next < count)) {
        while (!stop && next < count && running < (DWORD)workers) {
            Task *t = &tasks[next];
            t->index = next;
            HANDLE process = start(t, argc, argv);
            if (!process) { failed = stop = 1; break; }
            active[running] = process;
            slots[running++] = next++;
        }
        if (!running) break;
        DWORD i = WaitForMultipleObjects(running, active, FALSE, INFINITE) - WAIT_OBJECT_0;
        if (i >= running) { failed = 1; break; }
        Task *t = &tasks[slots[i]];
        if (!finish(t, active[i])) failed = 1;
        if (failed || t->code) stop = 1;
        CloseHandle(active[i]);
        --running;
        active[i] = active[running];
        slots[i] = slots[running];
    }
    while (running) {
        HANDLE h = active[--running];
        WaitForSingleObject(h, INFINITE);
        CloseHandle(h);
    }
    int longest = 0;
    for (int i = 1; i < next; ++i)
        if (tasks[i].end > tasks[longest].end) longest = i;
    printf("{\"workers\":%ld,\"workers_us\":%lld,\"critical_path_us\":%lld,"
           "\"critical_index\":%d,\"cancelled\":%ld,\"tasks\":[",
           workers, now(), tasks[longest].end, longest, count - next);
    for (int i = 0; i < next; ++i) {
        Task *t = &tasks[i];
        printf("%s{\"index\":%d,\"pid\":%lu,\"exit\":%lu,\"start_us\":%lld,"
               "\"wait_us\":%lld,\"end_us\":%lld,\"elapsed_us\":%lld,"
               "\"reaped\":true,\"receipt\":\"%.64s\"}",
               i ? "," : "", i, t->pid, t->code, t->start, t->start, t->end,
               t->end - t->start, failed ? "" : t->hash);
    }
    puts("]}");
    for (int i = 0; i < count; ++i)
        if (tasks[i].receipt) CloseHandle(tasks[i].receipt);
    free(tasks);
    return failed || fflush(stdout) ? 2 : 0;
}
