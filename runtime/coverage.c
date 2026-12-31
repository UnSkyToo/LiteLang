// This object is pulled from the archive only by instrumented executables.
// No startup hooks or per-hit calls. Publish once, after cleanup and io_end.
// A failed write leaves no complete report and must not change the test exit.
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stdint.h>
#include <stdlib.h>

static int write_all(HANDLE out, const void *bytes, DWORD size) {
    const unsigned char *p = bytes;
    while (size) {
        DWORD written = 0;
        if (!WriteFile(out, p, size, &written, NULL) || !written) return 0;
        p += written;
        size -= written;
    }
    return 1;
}

void lite_coverage_finish(const unsigned char *bits, int32_t count, const char *digest) {
    if (count < 1) return;
    HANDLE out = CreateFileW(L"lite.coverage.part", GENERIC_WRITE, 0, NULL,
                             CREATE_NEW, FILE_ATTRIBUTE_NORMAL, NULL);
    if (out == INVALID_HANDLE_VALUE) return;
    int ok = write_all(out, "LLCOV1\n", 7) && write_all(out, digest, 64) && write_all(out, "\n", 1);
    char chunk[4096];
    while (ok && count > 0) {
        DWORD n = (DWORD)count;
        if (n > sizeof chunk) n = (DWORD)sizeof chunk;
        for (DWORD i = 0; i < n; i++) chunk[i] = (char)('0' + bits[i]);
        ok = write_all(out, chunk, n);
        bits += n;
        count -= (int32_t)n;
    }
    // The runner always puts the stable case ID in argv[1]. A report
    // accidentally copied from a sibling case must not count as evidence.
    ok = ok && write_all(out, "\n", 1);
    if (ok && __argc > 1 && __wargv) {
        const wchar_t *id = __wargv[1];
        int size = WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, id, -1, NULL, 0, NULL, NULL);
        char *utf8 = size > 0 ? HeapAlloc(GetProcessHeap(), 0, (SIZE_T)size) : NULL;
        ok = utf8 && WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, id, -1,
                                         utf8, size, NULL, NULL) == size &&
             write_all(out, utf8, (DWORD)(size - 1));
        if (utf8) HeapFree(GetProcessHeap(), 0, utf8);
    }
    ok = ok && write_all(out, "\nEND\n", 5) && FlushFileBuffers(out);
    if (CloseHandle(out) && ok) {
        MoveFileExW(L"lite.coverage.part", L"lite.coverage", MOVEFILE_WRITE_THROUGH);
    }
}
