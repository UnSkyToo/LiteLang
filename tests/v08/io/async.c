// Independent two-way rendezvous: neither worker can pass if Start serializes.
#include "../../../runtime/process.h"
#include "../../../runtime/write.h"
#include <assert.h>
#include <stdio.h>
#include <string.h>

static int rendezvous(int id) {
    HANDLE mine = CreateFileW(id ? L"one" : L"zero", GENERIC_WRITE, FILE_SHARE_READ,
                              NULL, CREATE_NEW, 0, NULL);
    if (mine == INVALID_HANDLE_VALUE || !CloseHandle(mine)) return 77;
    for (int n = 0; n < 500; ++n) {
        if (GetFileAttributesW(id ? L"zero" : L"one") != INVALID_FILE_ATTRIBUTES)
            return 41 + id;
        Sleep(5);
    }
    return 78;
}

static LiteResource start(const wchar_t *exe, const wchar_t *dir, const wchar_t *mode, int ms) {
    LiteList *empty = lite_list_new(1, 1, NULL, NULL);
    LiteString *argument = lite_platform_string(mode);
    LiteRunSpec spec = {{lite_platform_string(exe)}, lite_list_new(8, 8, NULL, NULL),
                        {lite_platform_string(dir)}, LITE_ENV_EXPLICIT, empty, empty, 16, 16, ms};
    lite_list_add(spec.args, &argument);
    if (!wcscmp(mode, L"duplex")) {
        spec.input = lite_list_new(1, 1, NULL, NULL);
        for (int i = 0; i < 1048576; ++i) {
            unsigned char value = (unsigned char)(255 - (i & 255));
            lite_list_add(spec.input, &value);
        }
    }
    LiteResource slot = {0};
    LiteProcessError error = {-1};
    if (ms <= 0) {
        assert(!lite_process_start(&slot, &error, &spec));
        assert(!slot.handle && error.stage == LITE_PROCESS_INVALID);
    } else {
        assert(lite_process_start(&slot, &error, &spec) && slot.handle && error.tag == -1);
    }
    // Invalidate every caller-side value immediately, including stdin.
    if (spec.input != empty) lite_list_release(spec.input);
    lite_list_release(empty);
    lite_list_release(spec.args);
    lite_release(spec.executable.text);
    lite_release(spec.working_directory.text);
    lite_release(argument);
    return slot;
}

static LiteChildResult join(LiteResource *slot, int cancel) {
    LiteChildResult out;
    LiteProcessError error = {-1};
    int ok = cancel ? lite_process_cancel(&out, &error, slot) : lite_process_wait(&out, &error, slot);
    assert(ok && error.tag == -1 && !slot->handle);
    lite_process_drop_child(slot);
    return out;
}

static void release(LiteChildResult out) {
    lite_list_release(out.result.output.bytes);
    lite_list_release(out.result.diagnostics.bytes);
}

static void test_pair(const wchar_t *exe, const wchar_t *dir) {
    LiteResource a = start(exe, dir, L"zero", 5000);
    LiteResource b = start(exe, dir, L"one", 5000);
    LiteProcessError error;
    int32_t limit = 5000;
    uint8_t ready;
    assert(lite_process_poll(&ready, &error, &a, &limit) && ready);
    LiteChildResult first = join(&a, 1);
    LiteChildResult second = join(&b, 0);
    assert(!first.cancelled && !second.cancelled);
    assert(first.result.termination.tag == LITE_EXITED && first.result.termination.code == 41);
    assert(second.result.termination.tag == LITE_EXITED && second.result.termination.code == 42);
    release(first);
    release(second);
}

static void test_tree(const wchar_t *worker, const wchar_t *dir) {
    LiteResource tree = start(worker, dir, L"tree", 800);
    LiteResource copy = start(worker, dir, L"duplex", 5000);
    LiteChildResult duplex = join(&copy, 0);
    assert(!duplex.cancelled && duplex.result.termination.tag == LITE_EXITED);
    assert(!duplex.result.termination.code && duplex.result.output.total == 1310720);
    assert(duplex.result.diagnostics.total == 262144 && duplex.result.output.truncated);
    release(duplex);
    Sleep(900); // The first deadline is enforced independently of Wait.
    LiteProcessError error;
    uint8_t done;
    int32_t ms = 0;
    assert(lite_process_poll(&done, &error, &tree, &ms) && done);
    LiteChildResult result = join(&tree, 1);
    assert(!result.cancelled && result.result.termination.tag == LITE_TIMED_OUT);
    LiteListView bytes;
    lite_list_view(&bytes, result.result.output.bytes);
    assert(bytes.count == sizeof(DWORD));
    DWORD pid;
    memcpy(&pid, bytes.data, sizeof(pid));
    HANDLE descendant = OpenProcess(SYNCHRONIZE, FALSE, pid);
    if (descendant) {
        assert(WaitForSingleObject(descendant, 0) == WAIT_OBJECT_0);
        assert(CloseHandle(descendant));
    } else assert(GetLastError() == ERROR_INVALID_PARAMETER);
    release(result);
}

int wmain(int argc, wchar_t **argv) {
    if (argc == 2) return rendezvous(!wcscmp(argv[1], L"one"));
    assert(argc == 3);
    wchar_t exe[32768];
    assert(GetModuleFileNameW(NULL, exe, 32768));
    test_pair(exe, argv[2]);
    // A freshly linked worker can initialize the Windows loader's cached
    // Session Manager registry key. Exercise that exact path once before
    // checking that a second tree and duplex run leave no extra handles.
    test_tree(argv[1], argv[2]);
    DWORD before, after, invalid, tree, cancel;
    assert(GetProcessHandleCount(GetCurrentProcess(), &before));
    start(argv[1], argv[2], L"hold", 0);
    assert(GetProcessHandleCount(GetCurrentProcess(), &invalid));
    test_tree(argv[1], argv[2]);
    assert(GetProcessHandleCount(GetCurrentProcess(), &tree));
    LiteResource hold = start(argv[1], argv[2], L"hold", 10000);
    LiteProcessError error;
    int32_t ms = -1;
    uint8_t ready = 99;
    assert(!lite_process_poll(&ready, &error, &hold, &ms) && ready == 99);
    assert(error.stage == LITE_PROCESS_INVALID);
    ms = 0;
    assert(lite_process_poll(&ready, &error, &hold, &ms) && !ready);
    LiteChildResult killed = join(&hold, 1);
    assert(killed.cancelled && killed.result.termination.code == ERROR_CANCELLED);
    release(killed);
    assert(GetProcessHandleCount(GetCurrentProcess(), &cancel));
    LiteResource dropped = start(argv[1], argv[2], L"hold", 10000);
    lite_process_drop_child(&dropped);
    assert(!dropped.handle);
    assert(GetProcessHandleCount(GetCurrentProcess(), &after));
    fprintf(stdout, "counts start=%lu invalid=%lu tree=%lu cancel=%lu drop=%lu\n",
            before, invalid, tree, cancel, after);
    fflush(stdout);
    assert(before == invalid && before == tree && before == cancel && before == after);
    printf("parallel=41,42 preserved_failure duplex timeout reaped cancel drop handles=%lu/%lu\n", before, after);
#ifdef LITE_TEST
    lite_report();
#endif
    return 0;
}
