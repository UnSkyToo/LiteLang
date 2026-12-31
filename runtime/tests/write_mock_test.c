/* Inject one failure at a time. Use real files, locks, handles and CNG. */
#include "../write.h"

#include <assert.h>
#include <bcrypt.h>
#include <stdio.h>
#include <string.h>

enum { NORMAL, SHORT_WRITE, NO_PROGRESS, PARTIAL, FLUSH_ERROR, CLOSE_ERROR,
       CLEANUP_ERROR, NAME_ERROR, READ_ERROR, READ_CLOSE, SHORT_READ, COLLISION, RANDOM_ERROR };
static int injection, calls;
static HANDLE watched;
static int random_calls;

static NTSTATUS random_bytes(BCRYPT_ALG_HANDLE alg, PUCHAR bytes, ULONG n, ULONG flags) {
    if (injection == RANDOM_ERROR) return (NTSTATUS)0xc0000001;
    if (injection == COLLISION) {
        memset(bytes, random_calls++, n);
        return 0;
    }
    return BCryptGenRandom(alg, bytes, n, flags);
}

static BOOL write_chunk(HANDLE h, const void *data, DWORD size, DWORD *done) {
    assert(size);
    ++calls;
    watched = h;
    if (injection == NO_PROGRESS) {
        *done = 0;
        return TRUE;
    }
    if (injection == PARTIAL && calls == 2) {
        SetLastError(ERROR_DISK_FULL);
        return FALSE;
    }
    if (injection == SHORT_WRITE || injection == PARTIAL) size = 1;
    return WriteFile(h, data, size, done, NULL);
}

static BOOL read_chunk(HANDLE h, void *data, DWORD size, DWORD *done) {
    ++calls;
    watched = h;
    if (injection == READ_ERROR && calls == 2) {
        SetLastError(ERROR_READ_FAULT);
        return FALSE;
    }
    if (injection == SHORT_READ || injection == READ_ERROR) size = 1;
    return ReadFile(h, data, size, done, NULL);
}

static BOOL close_handle(HANDLE h) {
    BOOL ok = CloseHandle(h);
    if (h == watched && (injection == CLOSE_ERROR || injection == READ_CLOSE)) {
        watched = NULL;
        SetLastError(ERROR_INVALID_HANDLE);
        return FALSE;
    }
    return ok;
}

static BOOL flush(HANDLE h) {
    if (injection != FLUSH_ERROR) return FlushFileBuffers(h);
    SetLastError(ERROR_WRITE_FAULT);
    return FALSE;
}

static DWORD final_name(HANDLE h, wchar_t *out, DWORD n, DWORD flags) {
    if (injection != NAME_ERROR || h != watched) return GetFinalPathNameByHandleW(h, out, n, flags);
    SetLastError(ERROR_NOT_READY);
    return 0;
}

static BOOL disposition(HANDLE h, FILE_INFO_BY_HANDLE_CLASS cls, void *info, DWORD size) {
    BOOL ok = SetFileInformationByHandle(h, cls, info, size);
    if (injection == CLEANUP_ERROR && h == watched) {
        SetLastError(ERROR_ACCESS_DENIED);
        return FALSE;
    }
    return ok;
}

#define WriteFile(h, p, n, c, o) write_chunk(h, p, n, c)
#define BCryptGenRandom(a, b, n, f) random_bytes(a, b, n, f)
#define ReadFile(h, p, n, c, o) read_chunk(h, p, n, c)
#define CloseHandle(h) close_handle(h)
#define FlushFileBuffers(h) flush(h)
#define GetFinalPathNameByHandleW(h, p, n, f) final_name(h, p, n, f)
#define SetFileInformationByHandle(h, c, p, n) disposition(h, c, p, n)
#include "../fs.c"
#include "../write.c"

static void expect_content(LitePath file, const char *expected) {
    injection = NORMAL;
    LiteFsError error;
    LiteString *s;
    int32_t limit = 32;
    assert(lite_fs_read_utf8(&s, &error, &file, &limit));
    assert(s->len == strlen(expected) && !memcmp(s->data, expected, s->len));
    lite_release(s);
}

static void exercise(LitePath file, int fault, int stage, int code, int state, const char *expected) {
    LiteResource writer;
    LiteWriteError error = {-1};
    int32_t replace = WRITE_REPLACE;
    LiteListView input = {"new", 3};
    assert(lite_fs_begin_write(&writer, &error, &file, &replace) && error.tag == -1);
    injection = fault;
    calls = 0;
    int ok = lite_fs_write_bytes(&error, &writer, &input);
    if (stage == WRITE_DATA) {
        assert(!ok && error.stage == stage && error.code == code);
        int attempts = calls;
        assert(!lite_fs_write_bytes(&error, &writer, &input) && attempts == calls);
    } else {
        assert(ok);
    }
    if (fault == CLEANUP_ERROR) ok = lite_fs_abort(&error, &writer);
    else ok = lite_fs_commit(&error, &writer);
    assert(!ok && !writer.handle && error.tag == 0);
    assert(error.stage == stage && error.code == code && error.state == state);
    lite_fs_drop_writer(&writer);
    expect_content(file, expected);
}

static void collision(LitePath file) {
    LitePath parent = {lite_platform_string(L".")};
    LiteString *prefix = lite_platform_string(L"dir-");
    LiteWriteError error;
    LiteResource slot = {0};
    int32_t create = WRITE_NEW;
    injection = RANDOM_ERROR;
    assert(!lite_fs_create_temp_dir_in(&slot, &error, &parent, &prefix) && !slot.handle);
    assert(error.stage == WRITE_RANDOM && error.code != 0);
    assert(!lite_fs_begin_write(&slot, &error, &file, &create) && !slot.handle);
    assert(error.stage == WRITE_RANDOM && error.code != 0);
    injection = COLLISION;
    const wchar_t *dir = L"dir-00000000000000000000000000000000";
    assert(CreateDirectoryW(dir, NULL));
    assert(lite_fs_create_temp_dir_in(&slot, &error, &parent, &prefix) && random_calls == 2);
    assert(lite_fs_close_temp_dir(&error, &slot));
    assert(RemoveDirectoryW(dir));
    const wchar_t *staging = L".lite-00000000000000000000000000000000";
    HANDLE other = CreateFileW(staging, GENERIC_WRITE, 0, NULL, CREATE_NEW, 0, NULL);
    assert(other != INVALID_HANDLE_VALUE && CloseHandle(other));
    random_calls = 0;
    assert(lite_fs_begin_write(&slot, &error, &file, &create) && random_calls == 2);
    assert(lite_fs_abort(&error, &slot));
    assert(DeleteFileW(staging));
    lite_release(parent.text);
    lite_release(prefix);
    injection = NORMAL;
}

static void reports(LitePath file) {
    LiteResource writer;
    LiteWriteError error;
    LiteFinish finish;
    LiteProgress step;
    int32_t replace = WRITE_REPLACE;
    char data[] = "AB";
    LiteListView view = {data, 2};
    assert(lite_fs_begin_write(&writer, &error, &file, &replace));
    injection = SHORT_WRITE;
    lite_fs_write(&step, &writer, &view);
    assert(step.written == 1 && !step.code);
    lite_fs_write(&step, &writer, &(LiteListView){data + 1, 1});
    assert(step.written == 1 && !step.code);
    assert(lite_fs_flush(&error, &writer));
    expect_content(file, "old");
    memcpy(data, "CD", 2);
    assert(lite_fs_write_bytes(&error, &writer, &view));
    injection = CLOSE_ERROR;
    lite_fs_commit_report(&finish, &writer);
    assert(finish.state == WRITE_PUBLISHED && !finish.code && !finish.stage);
    assert(finish.cleanup_code == ERROR_INVALID_HANDLE && !writer.handle);
    expect_content(file, "ABCD");

    assert(lite_fs_begin_write(&writer, &error, &file, &replace));
    calls = 0;
    injection = PARTIAL;
    lite_fs_write(&step, &writer, &view);
    assert(step.written == 1 && !step.code);
    lite_fs_write(&step, &writer, &(LiteListView){data + 1, 1});
    assert(!step.written && step.code == ERROR_DISK_FULL);
    injection = CLEANUP_ERROR;
    lite_fs_commit_report(&finish, &writer);
    assert(!finish.state && finish.stage == WRITE_DATA && finish.code == ERROR_DISK_FULL);
    assert(finish.cleanup_code == ERROR_ACCESS_DENIED && !writer.handle);
    expect_content(file, "ABCD");

    assert(lite_fs_begin_write(&writer, &error, &file, &replace));
    injection = FLUSH_ERROR;
    assert(!lite_fs_flush(&error, &writer) && error.stage == WRITE_FLUSH);
    injection = NORMAL;
    lite_fs_commit_report(&finish, &writer);
    assert(!finish.state && finish.stage == WRITE_FLUSH && finish.code && !finish.cleanup_code);
    expect_content(file, "ABCD");

    LiteResource reader;
    LiteFsError read_error;
    LiteStreamError stream_error;
    LiteChunk chunk = {0};
    int32_t limit = 0;
    assert(lite_fs_open_reader(&reader, &read_error, &file));
    assert(!lite_fs_read_chunk(&chunk, &stream_error, &reader, &limit));
    assert(!chunk.bytes && stream_error.tag == STREAM_INVALID_LIMIT);
    limit = INT32_MAX;
    calls = 0;
    injection = READ_ERROR;
    assert(lite_fs_read_chunk(&chunk, &stream_error, &reader, &limit));
    assert(!chunk.eof && lite_list_count(chunk.bytes) == 1);
    LiteList *saved = chunk.bytes;
    assert(!lite_fs_read_chunk(&chunk, &stream_error, &reader, &limit));
    assert(stream_error.tag == STREAM_SYSTEM && stream_error.code == ERROR_READ_FAULT);
    assert(chunk.bytes == saved);
    injection = NORMAL;
    assert(lite_fs_read_chunk(&chunk, &stream_error, &reader, &limit));
    LiteListView a, b;
    lite_list_view(&a, saved);
    lite_list_view(&b, chunk.bytes);
    assert(a.count == 1 && !memcmp(a.data, "A", 1) && b.count == 3 && !memcmp(b.data, "BCD", 3));
    lite_list_release(saved);
    lite_list_release(chunk.bytes);
    assert(lite_fs_read_chunk(&chunk, &stream_error, &reader, &limit) && chunk.eof);
    assert(!lite_list_count(chunk.bytes));
    lite_list_release(chunk.bytes);
    injection = READ_CLOSE;
    assert(!lite_fs_close_reader(&read_error, &reader) && !reader.handle);
    lite_fs_drop_reader(&reader);
    injection = NORMAL;

    assert(lite_fs_begin_write(&writer, &error, &file, &replace));
    lite_fs_abort_report(&finish, &writer);
    assert(!finish.state && !finish.code && !finish.cleanup_code);
    expect_content(file, "ABCD");
}

int main(void) {
    LitePath file = {lite_platform_string(L"manifest")};
    collision(file);
    LiteResource writer;
    LiteWriteError error = {-1};
    int32_t create = WRITE_NEW;
    assert(lite_fs_begin_write(&writer, &error, &file, &create));
    injection = SHORT_WRITE;
    assert(lite_fs_write_bytes(&error, &writer, &(LiteListView){"old", 3}) && calls == 3);
    assert(lite_fs_commit(&error, &writer) && error.tag == -1);
    expect_content(file, "old");
    exercise(file, NO_PROGRESS, WRITE_DATA, ERROR_WRITE_FAULT, 0, "old");
    exercise(file, PARTIAL, WRITE_DATA, ERROR_DISK_FULL, 0, "old");
    exercise(file, FLUSH_ERROR, WRITE_FLUSH, ERROR_WRITE_FAULT, 0, "old");
    exercise(file, CLEANUP_ERROR, WRITE_CLEANUP, ERROR_ACCESS_DENIED, 0, "old");
    reports(file);
    exercise(file, CLOSE_ERROR, WRITE_CLOSE, ERROR_INVALID_HANDLE, 1, "new");
    assert(DeleteFileW(L"manifest"));
    exercise(file, NAME_ERROR, WRITE_PUBLISH, ERROR_NOT_READY, 2, "new");

    LiteList *out = NULL;
    LiteFsError read_error = {-1};
    int32_t limit = 2;
    calls = 0;
    injection = SHORT_READ;
    assert(lite_fs_read_prefix(&out, &read_error, &file, &limit) && calls == 2);
    assert(read_error.tag == -1 && lite_list_count(out) == 2);
    lite_list_release(out);
    out = NULL;
    injection = READ_ERROR;
    calls = 0;
    assert(!lite_fs_read_prefix(&out, &read_error, &file, &limit) && !out && calls == 2);
    assert(read_error.tag == FS_SYSTEM && read_error.value == ERROR_READ_FAULT);
    injection = READ_CLOSE;
    assert(!lite_fs_read_prefix(&out, &read_error, &file, &limit) && !out);
    assert(read_error.tag == FS_SYSTEM && read_error.value == ERROR_INVALID_HANDLE);
    LiteString *hash = NULL;
    assert(!lite_fs_file_digest(&hash, &read_error, &file) && !hash);
    assert(read_error.tag == FS_SYSTEM && read_error.value == ERROR_INVALID_HANDLE);
    assert(DeleteFileW(L"manifest"));
    lite_release(file.text);
    puts("short zero partial flush cleanup close published uncertain prefix read digest");
#ifdef LITE_TEST
    lite_report();
#endif
    return 0;
}
