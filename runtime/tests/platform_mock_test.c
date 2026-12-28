/* Exercise real buffers and ownership with deterministic Win32 failures. */
#include "../platform.h"

#include <assert.h>
#include <string.h>

enum { SHORT_READ, READ_FAULT, EARLY_EOF, EXTRA_BYTE, CLOSE_FAULT, ID_FAULT,
       ENUM_FAULT, NAME_FAULT, FIND_CLOSE_FAULT, CWD_FAULT, CWD_INVALID };
static int mode, calls, opened;
static HANDLE token;

static HANDLE open_handle(void) {
    assert(!opened);
    opened = 1;
    calls = 0;
    return &token;
}

static BOOL close_handle(HANDLE h) {
    assert(h == &token && opened);
    opened = 0;
    SetLastError(ERROR_INVALID_HANDLE);
    return mode != CLOSE_FAULT && mode != FIND_CLOSE_FAULT;
}

static BOOL file_size(HANDLE h, LARGE_INTEGER *size) {
    assert(h == &token && opened);
    size->QuadPart = 3;
    return TRUE;
}

static BOOL read_chunk(HANDLE h, unsigned char *data, DWORD request, DWORD *count) {
    assert(h == &token && opened && request);
    ++calls;
    if (mode == READ_FAULT && calls == 2) {
        SetLastError(ERROR_READ_FAULT);
        return FALSE;
    }
    *count = (mode == EARLY_EOF && calls == 2) || (mode != EXTRA_BYTE && calls > 3) ? 0 : 1;
    if (*count) data[0] = mode == READ_FAULT ? 0xff : 'a';
    return TRUE;
}

static BOOL file_id(HANDLE h) {
    assert(h == &token && opened && mode == ID_FAULT);
    SetLastError(ERROR_ACCESS_DENIED);
    return FALSE;
}

static HANDLE first(WIN32_FIND_DATAW *data) {
    data->dwFileAttributes = FILE_ATTRIBUTE_NORMAL;
    data->cFileName[0] = 'x';
    data->cFileName[1] = 0;
    return open_handle();
}

static BOOL next(HANDLE h, WIN32_FIND_DATAW *data) {
    assert(h == &token && opened);
    if (mode == NAME_FAULT) {
        data->cFileName[0] = 0xd800;
        return TRUE;
    }
    SetLastError(mode == ENUM_FAULT ? ERROR_READ_FAULT : ERROR_NO_MORE_FILES);
    return FALSE;
}

static DWORD cwd(DWORD capacity, wchar_t *buffer) {
    if (mode == CWD_FAULT) {
        SetLastError(ERROR_ACCESS_DENIED);
        return 0;
    }
    if (capacity < 300) return 300;
    buffer[0] = 0xd800;
    buffer[1] = 0;
    return 1;
}

#define GetFileAttributesW(p) (mode >= ENUM_FAULT ? FILE_ATTRIBUTE_DIRECTORY : FILE_ATTRIBUTE_NORMAL)
#define CreateFileW(...) open_handle()
#define GetFileInformationByHandleEx(h, ...) file_id(h)
#define CloseHandle(h) close_handle(h)
#define GetFileSizeEx(h, p) file_size(h, p)
#define ReadFile(h, p, n, c, o) read_chunk(h, p, n, c)
#define FindFirstFileW(p, d) first(d)
#define FindNextFileW(h, d) next(h, d)
#define FindClose(h) close_handle(h)
#define GetCurrentDirectoryW(n, p) cwd(n, p)
#include "../fs.c"

int main(void) {
    LitePath file = {lite_int(1)};
    LiteFsError error;
    LiteString *s = NULL;
    LiteList *list = NULL;
    int32_t limit = 3;
    mode = SHORT_READ;
    assert(lite_fs_read_utf8(&s, &error, &file, &limit) && calls == 4 && !opened);
    assert(s->len == 3 && !memcmp(s->data, "aaa", 3));
    lite_release(s);
    s = NULL;
    mode = READ_FAULT;
    assert(!lite_fs_read_utf8(&s, &error, &file, &limit) && !s && !opened);
    assert(error.tag == FS_SYSTEM && error.value == ERROR_READ_FAULT && calls == 2);
    mode = EARLY_EOF;
    assert(!lite_fs_read_bytes(&list, &error, &file, &limit) && !list && !opened);
    assert(error.tag == FS_SYSTEM && error.value == ERROR_HANDLE_EOF);
    mode = EXTRA_BYTE;
    assert(!lite_fs_read_utf8(&s, &error, &file, &limit) && !s && !opened);
    assert(error.tag == FS_TOO_LARGE && error.value == limit);
    mode = CLOSE_FAULT;
    assert(!lite_fs_read_utf8(&s, &error, &file, &limit) && !s && !opened);
    assert(error.tag == FS_SYSTEM && error.value == ERROR_INVALID_HANDLE);
    mode = ID_FAULT;
    assert(!lite_fs_file_identity(&s, &error, &file) && !s && !opened);
    assert(error.tag == FS_DENIED && error.value == ERROR_ACCESS_DENIED);
    mode = ENUM_FAULT;
    assert(!lite_fs_read_dir(&list, &error, &file) && !list && !opened);
    assert(error.tag == FS_SYSTEM && error.value == ERROR_READ_FAULT);
    mode = NAME_FAULT;
    assert(!lite_fs_read_dir(&list, &error, &file) && !list && !opened);
    assert(error.tag == FS_INVALID_NAME);
    mode = FIND_CLOSE_FAULT;
    assert(!lite_fs_read_dir(&list, &error, &file) && !list && !opened);
    assert(error.tag == FS_SYSTEM && error.value == ERROR_INVALID_HANDLE);
    LiteEnvError env;
    LitePath dir = {NULL};
    mode = CWD_FAULT;
    assert(!lite_fs_cwd(&dir, &env) && !dir.text);
    assert(env.tag == ENV_SYSTEM && env.code == ERROR_ACCESS_DENIED);
    mode = CWD_INVALID;
    assert(!lite_fs_cwd(&dir, &env) && !dir.text && env.tag == ENV_INVALID_NAME);
    lite_release(file.text);
#ifdef LITE_TEST
    lite_report();
#endif
    return 0;
}
