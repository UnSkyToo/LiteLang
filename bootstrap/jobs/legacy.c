/* v0.6 has no rename-existing primitive. Retire an obsolete compatibility
 * sidecar under its publisher's lock. The current directory is the already
 * selected .lite/<target>. Pin the exact regular file, never replace a
 * destination, never follow a final link, and retain its old contents. */
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stddef.h>
#include <stdlib.h>
#include <wchar.h>

static int allowed(const wchar_t *name) {
    return !wcscmp(name, L"core.obj") || !wcscmp(name, L"io.obj") ||
           !wcscmp(name, L"list.obj") || !wcscmp(name, L"table.obj") ||
           !wcscmp(name, L"fs.obj") || !wcscmp(name, L"args.obj") ||
           !wcscmp(name, L"gc.obj") || !wcscmp(name, L"program.ll") ||
           !wcscmp(name, L"program.obj") || !wcscmp(name, L"program.map") ||
           !wcscmp(name, L"instances.json");
}

static int matches(HANDLE file, const wchar_t *token) {
    FILE_ID_INFO id;
    if (wcslen(token) != 2 * sizeof(id) ||
        !GetFileInformationByHandleEx(file, FileIdInfo, &id, sizeof(id))) return 0;
    const unsigned char *bytes = (const unsigned char *)&id;
    const wchar_t digits[] = L"0123456789abcdef";
    for (size_t i = 0; i < sizeof(id); ++i)
        if (token[2*i] != digits[bytes[i] >> 4] || token[2*i+1] != digits[bytes[i] & 15]) return 0;
    return 1;
}

/* A just-unmapped MSVC image may still be pending deletion when the
 * runtime closes the last child. The old ABI consumes the temp handle.
 * Reopen only the original directory, hold its identity throughout, and
 * retry only the kernel's empty-directory operation. Never enumerate or
 * delete children here, including any files that arrived after cleanup. */
static int finish_link_dir(const wchar_t *name, const wchar_t *token) {
    if (wcslen(name) != 37 || wcsncmp(name, L"msvc-", 5) ||
        wcsspn(name + 5, L"0123456789abcdef") != 32) return 2;
    HANDLE dir = CreateFileW(name, DELETE | FILE_READ_ATTRIBUTES, 0, NULL, OPEN_EXISTING,
                             FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT, NULL);
    if (dir == INVALID_HANDLE_VALUE) return 2;
    BY_HANDLE_FILE_INFORMATION info;
    int result = 2;
    if (GetFileInformationByHandle(dir, &info) &&
        (info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) &&
        !(info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) && matches(dir, token)) {
        FILE_DISPOSITION_INFO empty = { TRUE };
        for (DWORD delay = 4;; delay *= 2) {
            if (SetFileInformationByHandle(dir, FileDispositionInfo, &empty, sizeof(empty))) {
                result = 0;
                break;
            }
            if (GetLastError() != ERROR_DIR_NOT_EMPTY || delay > 256) break;
            Sleep(delay);
        }
    }
    return CloseHandle(dir) ? result : 2;
}

static int retire(HANDLE file, const wchar_t *name, const wchar_t *token) {
    BY_HANDLE_FILE_INFORMATION info;
    if (!GetFileInformationByHandle(file, &info) || info.nNumberOfLinks != 1 ||
        (info.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)) ||
        !matches(file, token)) return 2;

    DWORD cap = GetFinalPathNameByHandleW(file, NULL, 0, FILE_NAME_NORMALIZED);
    if (!cap || cap > 32700) return 2;
    DWORD size = (DWORD)(sizeof(FILE_RENAME_INFO) + (cap + 64) * sizeof(wchar_t));
    FILE_RENAME_INFO *dest = calloc(1, size);
    if (!dest) return 2;
    DWORD n = GetFinalPathNameByHandleW(file, dest->FileName, cap, FILE_NAME_NORMALIZED);
    int result = 2;
    if (n && n < cap) {
        const wchar_t *leaf = wcsrchr(dest->FileName, L'\\');
        if (leaf && !wcscmp(leaf + 1, name) &&
            swprintf_s(dest->FileName + n, 64, L".%.48ls.previous", token) > 0) {
            dest->FileNameLength = (DWORD)(wcslen(dest->FileName) * sizeof(wchar_t));
            if (SetFileInformationByHandle(file, FileRenameInfo, dest, size)) result = 0;
        }
    }
    free(dest);
    return result;
}

int wmain(int argc, wchar_t **argv) {
    if (argc == 4 && !wcscmp(argv[1], L"--finish-msvc")) return finish_link_dir(argv[2], argv[3]);
    if (argc != 3 || !allowed(argv[1]) || wcslen(argv[2]) != 2 * sizeof(FILE_ID_INFO)) return 2;
    HANDLE file = CreateFileW(argv[1], DELETE | FILE_READ_ATTRIBUTES, 0, NULL, OPEN_EXISTING,
                              FILE_FLAG_OPEN_REPARSE_POINT, NULL);
    if (file == INVALID_HANDLE_VALUE) return 2;
    int result = retire(file, argv[1], argv[2]);
    CloseHandle(file);
    return result;
}
