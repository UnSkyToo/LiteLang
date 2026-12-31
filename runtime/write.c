#include "write.h"

#include <bcrypt.h>
#include <limits.h>
#include <string.h>
#include <winternl.h>

#pragma comment(lib, "bcrypt.lib")
#pragma comment(lib, "ntdll.lib")

/* All mutating operations below are relative to live directory handles.
 * Resolve relative Paths once, using std.path's lexical normalization.
 * NtCreateFile can create a directory and obtain its handle atomically. */
static int32_t failed(LiteWriteError *error, int32_t stage, DWORD code) {
    *error = (LiteWriteError){0, 0, stage, (int32_t)code, WRITE_NOT_PUBLISHED, 0};
    return 0;
}

static DWORD close_checked(HANDLE handle, DWORD first) {
    if (handle && !CloseHandle(handle) && !first) return GetLastError();
    return first;
}

static DWORD absolute_path(const LitePath *input, LitePath *out) {
    LiteString *s = input->text;
    if (!s->len || memchr(s->data, 0, s->len)) return ERROR_INVALID_NAME;
    if (s->data[0] == '\\' || (s->len >= 3 && s->data[1] == ':')) {
        lite_retain(s);
        *out = *input;
        return 0;
    }
    LitePath base;
    LiteEnvError error;
    if (!lite_fs_cwd(&base, &error)) return error.code ? (DWORD)error.code : ERROR_INVALID_NAME;
    int32_t ignored;
    int ok = lite_fs_resolve(out, &ignored, &base, input);
    lite_release(base.text);
    return ok ? 0 : ERROR_INVALID_NAME;
}

static DWORD wide_path(const LitePath *input, wchar_t **out) {
    LitePath path;
    DWORD code = absolute_path(input, &path);
    if (code) return code;
    LiteFsError error;
    *out = lite_fs_native_path(&path, &error);
    lite_release(path.text);
    if (!*out) return (DWORD)error.value;
    return 0;
}

static DWORD check_kind(HANDLE h, int directory, int single) {
    BY_HANDLE_FILE_INFORMATION info;
    if (!GetFileInformationByHandle(h, &info)) return GetLastError();
    if (info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) return ERROR_CANT_ACCESS_FILE;
    if (!!(info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY) != directory) return ERROR_DIRECTORY;
    if (single && info.nNumberOfLinks != 1) return ERROR_TOO_MANY_LINKS;
    return 0;
}

static DWORD open_relative(HANDLE parent, const wchar_t *name, size_t n, DWORD access,
                           DWORD share, ULONG disposition, int directory, HANDLE *out) {
    if (n > USHRT_MAX / sizeof(wchar_t)) return ERROR_FILENAME_EXCED_RANGE;
    USHORT len = (USHORT)(n * sizeof(wchar_t));
    UNICODE_STRING segment = {len, len, (PWSTR)name};
    OBJECT_ATTRIBUTES object;
    InitializeObjectAttributes(&object, &segment, OBJ_CASE_INSENSITIVE | OBJ_DONT_REPARSE, parent, NULL);
    IO_STATUS_BLOCK io;
    HANDLE h;
    NTSTATUS status = NtCreateFile(&h, access | FILE_READ_ATTRIBUTES | SYNCHRONIZE, &object,
                                    &io, NULL, FILE_ATTRIBUTE_NORMAL, share, disposition,
                                    FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_REPARSE_POINT |
                                    (directory ? FILE_DIRECTORY_FILE : FILE_NON_DIRECTORY_FILE),
                                    NULL, 0);
    if (status < 0) return RtlNtStatusToDosError(status);
    DWORD code = check_kind(h, directory, !directory);
    if (code) return close_checked(h, code);
    *out = h;
    return 0;
}

static DWORD child(HANDLE parent, const wchar_t *name, DWORD access, DWORD share,
                   ULONG disposition, int directory, HANDLE *out) {
    size_t n = wcslen(name);
    if (!n || n > 255 || wcspbrk(name, L"\\/:") || !wcscmp(name, L".") || !wcscmp(name, L".."))
        return ERROR_INVALID_NAME;
    return open_relative(parent, name, n, access, share, disposition, directory, out);
}

enum { SHARE_RW = FILE_SHARE_READ | FILE_SHARE_WRITE, SHARE_ALL = SHARE_RW | FILE_SHARE_DELETE };

/* Open the longest existing prefix without following any reparse points.
 * Traversal must not require read access to every ancestor of a workspace. */
static DWORD walk(wchar_t *wide, int create, HANDLE *out) {
    wchar_t *p = wide + 4; /* \\?\ */
    if (!wcsncmp(p, L"UNC\\", 4)) {
        p = wcschr(p + 4, '\\');
        if (!p) return ERROR_INVALID_NAME;
        ++p;
    }
    p = wcschr(p, '\\');
    if (!p) return ERROR_INVALID_NAME;
    ++p;
    wchar_t saved = *p;
    *p = 0;
    HANDLE h = CreateFileW(wide, FILE_TRAVERSE | FILE_READ_ATTRIBUTES, SHARE_ALL, NULL, OPEN_EXISTING,
                           FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT, NULL);
    *p = saved;
    if (h == INVALID_HANDLE_VALUE) return GetLastError();
    DWORD code = check_kind(h, 1, 0);
    if (code) return close_checked(h, code);
    size_t n = wcslen(p);
    if (n && p[n-1] == '\\') --n;
    while (n) {
        HANDLE prefix;
        code = open_relative(h, p, n, FILE_TRAVERSE, SHARE_RW, FILE_OPEN, 1, &prefix);
        if (!code) {
            code = close_checked(h, 0);
            h = prefix;
            p += n;
            if (*p) ++p;
            break;
        }
        if (!create || (code != ERROR_FILE_NOT_FOUND && code != ERROR_PATH_NOT_FOUND))
            return close_checked(h, code);
        while (n && p[n-1] != '\\') --n;
        if (n) --n;
        code = 0;
    }
    while (!code && *p) {
        wchar_t *next = wcschr(p, '\\');
        if (next) *next = 0;
        HANDLE owned = NULL;
        code = child(h, p, FILE_TRAVERSE, SHARE_RW, FILE_OPEN_IF, 1, &owned);
        code = close_checked(h, code);
        h = owned;
        if (!next) break;
        *next = '\\';
        p = next + 1;
    }
    if (code) return close_checked(h, code);
    *out = h;
    return 0;
}

typedef struct {
    HANDLE parent;
    wchar_t *path;
    wchar_t *leaf;
} Target;

static DWORD free_target(Target *target, DWORD code) {
    lite_free(target->path);
    return close_checked(target->parent, code);
}

static DWORD target_open(Target *target, const LitePath *path) {
    *target = (Target){0};
    DWORD code = wide_path(path, &target->path);
    if (code) return code;
    target->leaf = wcsrchr(target->path, '\\') + 1;
    if (!*target->leaf) return free_target(target, ERROR_DIRECTORY);
    wchar_t saved = *target->leaf;
    *target->leaf = 0;
    code = walk(target->path, 0, &target->parent);
    *target->leaf = saved;
    if (code) return free_target(target, code);
    return 0;
}

int32_t lite_fs_ensure_directory(LiteWriteError *error, const LitePath *path) {
    wchar_t *wide;
    DWORD code = wide_path(path, &wide);
    if (code) return failed(error, WRITE_PATH, code);
    HANDLE dir;
    code = walk(wide, 1, &dir);
    lite_free(wide);
    if (code) return failed(error, WRITE_OPEN, code);
    return CloseHandle(dir) || failed(error, WRITE_CLOSE, GetLastError());
}

static void hex(unsigned char *out, const void *bytes, size_t n) {
    static const unsigned char digits[] = "0123456789abcdef";
    const unsigned char *data = bytes;
    for (size_t i = 0; i < n; ++i) {
        out[2*i] = digits[data[i] >> 4];
        out[2*i+1] = digits[data[i] & 15];
    }
}

/* Hash a borrowed buffer or stream an opened file with bounded scratch
 * space. Generation includes the identity of this very handle, so replacing
 * a file by identical bytes also changes its token. */
static DWORD digest(HANDLE file, const void *data, ULONG length, unsigned char out[32]) {
    BCRYPT_HASH_HANDLE hash;
    NTSTATUS status = BCryptCreateHash(BCRYPT_SHA256_ALG_HANDLE, &hash, NULL, 0, NULL, 0, 0);
    if (status < 0) return RtlNtStatusToDosError(status);
    DWORD code = 0;
    if (file) {
        unsigned char *buffer = lite_alloc(65536);
        while (status >= 0) {
            DWORD got;
            if (!ReadFile(file, buffer, 65536, &got, NULL)) {
                code = GetLastError();
                break;
            }
            if (!got) break;
            status = BCryptHashData(hash, buffer, got, 0);
        }
        lite_free(buffer);
    } else if (length) {
        status = BCryptHashData(hash, (PUCHAR)data, length, 0);
    }
    if (!code && status >= 0) status = BCryptFinishHash(hash, out, 32, 0);
    NTSTATUS closed = BCryptDestroyHash(hash);
    if (status >= 0) status = closed;
    return !code && status < 0 ? RtlNtStatusToDosError(status) : code;
}

static int32_t digest_result(LiteString **out, LiteFsError *error, DWORD code,
                             const unsigned char bytes[32], const FILE_ID_INFO *id) {
    if (code) return lite_fs_system_error(error, code);
    unsigned char encoded[64 + 2 * sizeof(*id)];
    size_t start = id ? 2 * sizeof(*id) : 0;
    if (id) hex(encoded, id, sizeof(*id));
    hex(encoded + start, bytes, 32);
    *out = lite_owned(&(LiteView){encoded, start + 64});
    return 1;
}

int32_t lite_fs_text_digest(LiteString **out, LiteFsError *error, LiteString *const *text) {
    unsigned char bytes[32];
    DWORD code = digest(NULL, (*text)->data, (ULONG)(*text)->len, bytes);
    return digest_result(out, error, code, bytes, NULL);
}

int32_t lite_fs_bytes_digest(LiteString **out, LiteFsError *error, const LiteListView *data) {
    unsigned char bytes[32];
    DWORD code = digest(NULL, data->data, (ULONG)data->count, bytes);
    return digest_result(out, error, code, bytes, NULL);
}

int32_t lite_fs_file_digest(LiteString **out, LiteFsError *error, const LitePath *file) {
    wchar_t *wide = lite_fs_native_path(file, error);
    if (!wide) return 0;
    HANDLE h = CreateFileW(wide, GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING,
                           FILE_FLAG_SEQUENTIAL_SCAN | FILE_FLAG_BACKUP_SEMANTICS, NULL);
    DWORD code = h == INVALID_HANDLE_VALUE ? GetLastError() : 0;
    lite_free(wide);
    if (code) return lite_fs_system_error(error, code);
    unsigned char bytes[32];
    code = check_kind(h, 0, 0);
    if (!code) code = digest(h, NULL, 0, bytes);
    return digest_result(out, error, close_checked(h, code), bytes, NULL);
}

static int missing(DWORD code) {
    return code == ERROR_FILE_NOT_FOUND || code == ERROR_PATH_NOT_FOUND;
}

int32_t lite_fs_generation(LiteString **out, LiteFsError *error, const LitePath *file) {
    Target target;
    HANDLE h = NULL;
    DWORD code = target_open(&target, file);
    if (!code) {
        code = child(target.parent, target.leaf, GENERIC_READ, FILE_SHARE_READ, FILE_OPEN, 0, &h);
        code = free_target(&target, code);
    }
    if (missing(code)) {
        *out = lite_owned(&(LiteView){NULL, 0});
        return 1;
    }
    FILE_ID_INFO id;
    unsigned char bytes[32];
    if (!code && !GetFileInformationByHandleEx(h, FileIdInfo, &id, sizeof(id))) code = GetLastError();
    if (!code) code = digest(h, NULL, 0, bytes);
    return digest_result(out, error, close_checked(h, code), bytes, &id);
}

static DWORD same_object(HANDLE a, HANDLE b) {
    FILE_ID_INFO one, two;
    if (!GetFileInformationByHandleEx(a, FileIdInfo, &one, sizeof(one)) ||
        !GetFileInformationByHandleEx(b, FileIdInfo, &two, sizeof(two))) return GetLastError();
    return memcmp(&one, &two, sizeof(one)) ? ERROR_FILE_INVALID : 0;
}

/* Reject a short-name alias of an existing destination. In particular it
 * must not be possible to take two locks on long and short spellings. */
static DWORD check_leaf(HANDLE h, const wchar_t *leaf) {
    DWORD n = GetFinalPathNameByHandleW(h, NULL, 0, VOLUME_NAME_NONE);
    if (!n) return GetLastError();
    wchar_t *name = lite_alloc(n * sizeof(*name));
    DWORD got = GetFinalPathNameByHandleW(h, name, n, VOLUME_NAME_NONE);
    DWORD code = got ? 0 : GetLastError();
    if (got && got < n) {
        wchar_t *p = wcsrchr(name, '\\');
        if (!p || CompareStringOrdinal(p + 1, -1, leaf, -1, TRUE) != CSTR_EQUAL)
            code = ERROR_INVALID_NAME;
    } else if (got) {
        code = ERROR_INSUFFICIENT_BUFFER;
    }
    lite_free(name);
    return code;
}

static DWORD check_destination(const Target *target) {
    HANDLE h;
    DWORD code = child(target->parent, target->leaf, 0, SHARE_ALL, FILE_OPEN, 0, &h);
    if (code) return missing(code) ? 0 : code;
    return close_checked(h, check_leaf(h, target->leaf));
}

static DWORD random_suffix(wchar_t *out) {
    unsigned char bytes[16], encoded[32];
    NTSTATUS status = BCryptGenRandom(NULL, bytes, sizeof(bytes), BCRYPT_USE_SYSTEM_PREFERRED_RNG);
    if (status < 0) return RtlNtStatusToDosError(status);
    hex(encoded, bytes, sizeof(bytes));
    for (int i = 0; i < 32; ++i) out[i] = encoded[i];
    out[32] = 0;
    return 0;
}

/* Try only fresh random names. No open-existing fallback, even on retry. */
static DWORD create_unique(HANDLE parent, wchar_t *name, size_t prefix, int directory,
                           HANDLE *out, int32_t *stage) {
    for (int attempt = 0; attempt < 16; ++attempt) {
        *stage = WRITE_RANDOM;
        DWORD code = random_suffix(name + prefix);
        if (code) return code;
        *stage = WRITE_OPEN;
        code = child(parent, name, directory ? FILE_TRAVERSE : GENERIC_WRITE | DELETE,
                     directory ? SHARE_ALL : 0, FILE_CREATE, directory, out);
        if (code != ERROR_FILE_EXISTS && code != ERROR_ALREADY_EXISTS) return code;
    }
    return ERROR_ALREADY_EXISTS;
}

static DWORD remove_handle(HANDLE h) {
    FILE_DISPOSITION_INFO info = {TRUE};
    return SetFileInformationByHandle(h, FileDispositionInfo, &info, sizeof(info)) ? 0 : GetLastError();
}

typedef struct {
    Target target;
    HANDLE file;
    wchar_t staging[6 + 32 + 1];
    DWORD fault;
    int32_t fault_stage;
    int replace;
} Writer;

int32_t lite_fs_begin_write(LiteResource *out, LiteWriteError *error, const LitePath *file, const int32_t *mode) {
    if (*mode != WRITE_NEW && *mode != WRITE_REPLACE)
        return failed(error, WRITE_PATH, ERROR_INVALID_PARAMETER);
    Writer w = {0};
    DWORD code = target_open(&w.target, file);
    if (code) return failed(error, WRITE_PATH, code);
    wmemcpy(w.staging, L".lite-", 6);
    int32_t stage;
    code = create_unique(w.target.parent, w.staging, 6, 0, &w.file, &stage);
    if (code) return failed(error, stage, free_target(&w.target, code));
    w.replace = *mode == WRITE_REPLACE;
    Writer *owned = lite_alloc(sizeof(*owned));
    *owned = w;
    out->handle = owned;
    return 1;
}

void lite_fs_write(LiteProgress *out, LiteResource *slot, const LiteListView *bytes) {
    Writer *w = slot->handle;
    *out = (LiteProgress){0, w ? (int32_t)w->fault : ERROR_INVALID_HANDLE};
    if (!w || w->fault || !bytes->count) return;
    DWORD request = bytes->count > 65536 ? 65536 : (DWORD)bytes->count;
    DWORD done;
    if (!WriteFile(w->file, bytes->data, request, &done, NULL)) w->fault = GetLastError();
    else if (!done || done > request) w->fault = ERROR_WRITE_FAULT;
    else {
        out->written = (int32_t)done;
        return;
    }
    w->fault_stage = WRITE_DATA;
    if (!w->fault) w->fault = ERROR_WRITE_FAULT;
    out->code = (int32_t)w->fault;
}

int32_t lite_fs_flush(LiteWriteError *error, LiteResource *slot) {
    Writer *w = slot->handle;
    if (!w) return failed(error, WRITE_FLUSH, ERROR_INVALID_HANDLE);
    if (!w->fault && !FlushFileBuffers(w->file)) {
        w->fault = GetLastError();
        if (!w->fault) w->fault = ERROR_WRITE_FAULT;
        w->fault_stage = WRITE_FLUSH;
    }
    return !w->fault || failed(error, w->fault_stage, w->fault);
}

static int32_t append(LiteWriteError *error, LiteResource *slot, const unsigned char *p, uint64_t n) {
    do {
        LiteProgress step;
        lite_fs_write(&step, slot, &(LiteListView){p, n});
        if (step.code) {
            Writer *w = slot->handle;
            return failed(error, w ? w->fault_stage : WRITE_DATA, (DWORD)step.code);
        }
        n -= step.written;
        if (n) p += step.written;
    } while (n);
    return 1;
}

int32_t lite_fs_write_utf8(LiteWriteError *error, LiteResource *writer, LiteString *const *text) {
    return append(error, writer, (*text)->data, (*text)->len);
}

int32_t lite_fs_write_bytes(LiteWriteError *error, LiteResource *writer, const LiteListView *bytes) {
    return append(error, writer, bytes->data, bytes->count);
}

/* The Win32 SetFileInformationByHandle wrapper resolves a leaf against
 * the process cwd. NT FileRenameInformation with a simple name and a
 * null root renames within the opened file's own directory. winternl.h
 * omits this entry from the user-mode SDK. */
NTSYSAPI NTSTATUS NTAPI NtSetInformationFile(HANDLE, PIO_STATUS_BLOCK, PVOID, ULONG, FILE_INFORMATION_CLASS);
enum { RENAME_INFORMATION = 10 };

static DWORD install(const Writer *w) {
    size_t bytes = wcslen(w->target.leaf) * sizeof(wchar_t);
    DWORD length = (DWORD)(sizeof(FILE_RENAME_INFO) + bytes);
    FILE_RENAME_INFO *info = lite_alloc(length);
    memset(info, 0, length);
    info->ReplaceIfExists = (BOOLEAN)w->replace;
    info->RootDirectory = NULL;
    info->FileNameLength = (DWORD)bytes;
    memcpy(info->FileName, w->target.leaf, bytes);
    IO_STATUS_BLOCK io;
    NTSTATUS status = NtSetInformationFile(w->file, &io, info, length,
                                           (FILE_INFORMATION_CLASS)RENAME_INFORMATION);
    lite_free(info);
    return status < 0 ? RtlNtStatusToDosError(status) : 0;
}

static DWORD publish(Writer *w, int32_t *stage) {
    *stage = w->fault_stage;
    if (w->fault) return w->fault;
    *stage = WRITE_FLUSH;
    if (!FlushFileBuffers(w->file)) return GetLastError();
    *stage = WRITE_PATH;
    DWORD code = check_kind(w->file, 0, 1);
    if (code) return code;
    wchar_t saved = *w->target.leaf;
    *w->target.leaf = 0;
    HANDLE current;
    code = walk(w->target.path, 0, &current);
    *w->target.leaf = saved;
    if (code) return code;
    code = close_checked(current, same_object(current, w->target.parent));
    if (code) return code;
    if (w->replace && (code = check_destination(&w->target)) != 0) return code;
    *stage = WRITE_PUBLISH;
    return install(w);
}

static LiteFinish finish_writer(LiteResource *slot, int commit, int32_t *cleanup_stage) {
    Writer *w = slot->handle;
    slot->handle = NULL;
    if (!w) return (LiteFinish){WRITE_NOT_PUBLISHED, WRITE_CLOSE, ERROR_INVALID_HANDLE, 0};
    int32_t stage = WRITE_CLEANUP;
    DWORD code = commit ? publish(w, &stage) : 0;
    int state = commit && !code ? WRITE_PUBLISHED : WRITE_NOT_PUBLISHED;
    /* If the rename result or the new name cannot be confirmed, never
     * delete a file that might already be the visible destination. */
    if (stage == WRITE_PUBLISH) {
        if (!code) {
            code = check_leaf(w->file, w->target.leaf);
            if (code) state = WRITE_UNCERTAIN;
        } else if (check_leaf(w->file, w->staging)) {
            state = WRITE_UNCERTAIN;
        }
    }
    DWORD cleanup = state == WRITE_NOT_PUBLISHED ? remove_handle(w->file) : 0;
    DWORD closed = free_target(&w->target, close_checked(w->file, 0));
    lite_free(w);
    *cleanup_stage = cleanup ? WRITE_CLEANUP : WRITE_CLOSE;
    return (LiteFinish){state, code ? stage : 0, (int32_t)code, (int32_t)(cleanup ? cleanup : closed)};
}

void lite_fs_commit_report(LiteFinish *out, LiteResource *slot) {
    int32_t ignored;
    *out = finish_writer(slot, 1, &ignored);
}

void lite_fs_abort_report(LiteFinish *out, LiteResource *slot) {
    int32_t ignored;
    *out = finish_writer(slot, 0, &ignored);
}

// Preserve the old single-error precedence for existing callers.
static int32_t legacy_finish(LiteWriteError *error, LiteResource *slot, int commit) {
    int32_t cleanup_stage = 0;
    LiteFinish result = finish_writer(slot, commit, &cleanup_stage);
    if (!result.code && !result.cleanup_code) return 1;
    if (!result.code || cleanup_stage == WRITE_CLEANUP)
        failed(error, cleanup_stage, (DWORD)result.cleanup_code);
    else
        failed(error, result.stage, (DWORD)result.code);
    error->state = result.state;
    return 0;
}

int32_t lite_fs_commit(LiteWriteError *error, LiteResource *writer) {
    return legacy_finish(error, writer, 1);
}

int32_t lite_fs_abort(LiteWriteError *error, LiteResource *writer) {
    return legacy_finish(error, writer, 0);
}

void lite_fs_drop_writer(LiteResource *writer) {
    LiteWriteError ignored;
    if (writer->handle) lite_fs_abort(&ignored, writer);
}

typedef struct {
    LitePath path;
    HANDLE directory;
} Temp;

/* Validate the entire resulting segment with the same rules as std.path.
 * Replace the ASCII placeholder with an equally sized random suffix only
 * after we have the handle for this exact creation. */
static DWORD temp_name(const LitePath *parent, const LiteString *prefix, LitePath *out) {
    if (prefix->len > 4 * 255) return ERROR_FILENAME_EXCED_RANGE;
    LitePath base;
    DWORD code = absolute_path(parent, &base);
    if (code) return code;
    LiteString *leaf = lite_alloc(sizeof(*leaf) + prefix->len + 32);
    leaf->rc = 1;
    leaf->len = prefix->len + 32;
    memcpy(leaf->data, prefix->data, prefix->len);
    memset(leaf->data + prefix->len, '0', 32);
    int32_t ignored;
    if (!lite_fs_join(out, &ignored, &base, &leaf)) code = ERROR_INVALID_NAME;
    lite_release(base.text);
    lite_release(leaf);
    return code;
}

int32_t lite_fs_create_temp_dir_in(LiteResource *out, LiteWriteError *error, const LitePath *parent,
                                   LiteString *const *prefix) {
    Temp temp = {0};
    DWORD code = temp_name(parent, *prefix, &temp.path);
    if (code) return failed(error, WRITE_PATH, code);
    Target target;
    int32_t stage = WRITE_PATH;
    code = target_open(&target, &temp.path);
    if (!code) {
        size_t n = wcslen(target.leaf) - 32;
        code = create_unique(target.parent, target.leaf, n, 1, &temp.directory, &stage);
        if (!code) {
            unsigned char *suffix = temp.path.text->data + temp.path.text->len - 32;
            for (int i = 0; i < 32; ++i) suffix[i] = (unsigned char)target.leaf[n+i];
            stage = WRITE_CLOSE;
        }
        code = free_target(&target, code);
    }
    if (code) {
        lite_release(temp.path.text);
        return failed(error, stage, close_checked(temp.directory, code));
    }
    Temp *owned = lite_alloc(sizeof(*owned));
    *owned = temp;
    out->handle = owned;
    return 1;
}

void lite_fs_temp_path(LitePath *out, const LiteResource *slot) {
    const Temp *temp = slot->handle;
    lite_retain(temp->path.text);
    *out = temp->path;
}

/* The caller has reaped the process tree. Pin all children before removing
 * any. This also catches open writers, hard links, junctions and entries
 * swapped between enumeration and open. One handle per entry, no recursion. */
typedef struct { HANDLE h; int directory; } Entry;
typedef struct {
    Entry *entries;
    size_t count, capacity;
    ULONGLONG busy_since;
} Tree;

static void push(Tree *tree, HANDLE h, int directory) {
    if (tree->count == tree->capacity) {
        tree->capacity = tree->capacity ? tree->capacity * 2 : 16;
        tree->entries = lite_resize(tree->entries, tree->capacity * sizeof(Entry));
    }
    tree->entries[tree->count++] = (Entry){h, directory};
}

static DWORD pin_child(Tree *tree, HANDLE parent, const FILE_ID_EXTD_DIR_INFO *info) {
    if (info->FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) return ERROR_CANT_ACCESS_FILE;
    size_t n = info->FileNameLength / sizeof(wchar_t);
    if (!n || n > 255) return ERROR_INVALID_NAME;
    wchar_t name[256];
    wmemcpy(name, info->FileName, n);
    name[n] = 0;
    if (!wcscmp(name, L".") || !wcscmp(name, L"..")) return 0;
    int directory = !!(info->FileAttributes & FILE_ATTRIBUTE_DIRECTORY);
    HANDLE h;
    /* Process exit can precede the last reader closing an executable image.
     * Retry only a sharing conflict, against the pinned parent and the same
     * enumerated file ID. Budget the wait for the entire tree. Never loosen
     * the exclusive open or delete a subset while a child remains busy. */
    DWORD code;
    for (DWORD wait = 4;;) {
        code = child(parent, name, DELETE | (directory ? FILE_LIST_DIRECTORY : 0),
                     0, FILE_OPEN, directory, &h);
        if (code != ERROR_SHARING_VIOLATION) break;
        ULONGLONG now = GetTickCount64();
        if (!tree->busy_since) tree->busy_since = now;
        if (now - tree->busy_since >= 750) return code;
        Sleep(wait);
        if (wait < 64) wait *= 2;
    }
    if (code) return code;
    FILE_ID_INFO id;
    if (!GetFileInformationByHandleEx(h, FileIdInfo, &id, sizeof(id))) code = GetLastError();
    else if (memcmp(&id.FileId, &info->FileId, sizeof(id.FileId))) code = ERROR_FILE_INVALID;
    if (code) return close_checked(h, code);
    push(tree, h, directory);
    return 0;
}

static DWORD pin_children(Tree *tree, HANDLE parent, unsigned char *buffer) {
    while (GetFileInformationByHandleEx(parent, FileIdExtdDirectoryInfo, buffer, 65536)) {
        const FILE_ID_EXTD_DIR_INFO *info = (const FILE_ID_EXTD_DIR_INFO *)buffer;
        for (;;) {
            DWORD code = pin_child(tree, parent, info);
            if (code) return code;
            if (!info->NextEntryOffset) break;
            info = (const FILE_ID_EXTD_DIR_INFO *)((const unsigned char *)info + info->NextEntryOffset);
        }
    }
    DWORD code = GetLastError();
    return code == ERROR_NO_MORE_FILES ? 0 : code;
}

static DWORD remove_tree(HANDLE root) {
    Tree tree = {0};
    push(&tree, root, 1);
    unsigned char *buffer = lite_alloc(65536);
    DWORD code = 0;
    for (size_t i = 0; !code && i < tree.count; ++i) {
        Entry e = tree.entries[i];
        if (e.directory) code = pin_children(&tree, e.h, buffer);
    }
    lite_free(buffer);
    while (tree.count) {
        HANDLE h = tree.entries[--tree.count].h;
        if (!code) code = remove_handle(h);
        code = close_checked(h, code);
    }
    lite_free(tree.entries);
    return code;
}

static int32_t finish_temp(LitePath *keep, LiteWriteError *error, LiteResource *slot) {
    Temp *temp = slot->handle;
    slot->handle = NULL;
    if (!temp) return failed(error, WRITE_CLOSE, ERROR_INVALID_HANDLE);
    Target target;
    HANDLE current = NULL;
    int32_t stage = WRITE_PATH;
    DWORD code = target_open(&target, &temp->path);
    if (!code) {
        code = child(target.parent, target.leaf, keep ? FILE_TRAVERSE : DELETE | FILE_LIST_DIRECTORY,
                     FILE_SHARE_READ, FILE_OPEN, 1, &current);
        if (!code) code = same_object(current, temp->directory);
        code = free_target(&target, code);
    }
    if (!code) stage = WRITE_CLOSE;
    code = close_checked(temp->directory, code);
    if (!code && !keep) {
        stage = WRITE_CLEANUP;
        code = remove_tree(current);
    } else {
        code = close_checked(current, code);
    }
    if (!code && keep) *keep = temp->path;
    else lite_release(temp->path.text);
    lite_free(temp);
    return !code || failed(error, stage, code);
}

int32_t lite_fs_close_temp_dir(LiteWriteError *error, LiteResource *temp) {
    return finish_temp(NULL, error, temp);
}

int32_t lite_fs_keep_temp_dir(LitePath *out, LiteWriteError *error, LiteResource *temp) {
    return finish_temp(out, error, temp);
}

void lite_fs_drop_temp_dir(LiteResource *temp) {
    LiteWriteError ignored;
    if (temp->handle) lite_fs_close_temp_dir(&ignored, temp);
}

/* Coordinate local publishers without creating a user-visible lock file.
 * The name survives replacement of the target and is shared by equivalent
 * parent paths. The kernel releases it even on process termination. */
typedef struct { HANDLE event, parent; } Lock;

static DWORD acquire_event(const Target *target, HANDLE *out) {
    FILE_ID_INFO id;
    if (!GetFileInformationByHandleEx(target->parent, FileIdInfo, &id, sizeof(id))) return GetLastError();
    wchar_t upper[512];
    int n = LCMapStringEx(LOCALE_NAME_INVARIANT, LCMAP_UPPERCASE, target->leaf, -1,
                          upper, 512, NULL, NULL, 0);
    if (!n) return GetLastError();
    unsigned char hash[32], key[2 * (sizeof(id) + sizeof(hash))];
    DWORD code = digest(NULL, upper, (ULONG)(n * sizeof(wchar_t)), hash);
    if (code) return code;
    hex(key, &id, sizeof(id));
    hex(key + 2 * sizeof(id), hash, sizeof(hash));
    wchar_t name[160] = L"Global\\LiteLang.FileLock.";
    size_t offset = wcslen(name);
    for (size_t i = 0; i < sizeof(key); ++i) name[offset+i] = key[i];
    SetLastError(0);
    HANDLE event = CreateEventW(NULL, TRUE, FALSE, name);
    code = GetLastError();
    if (!event) return code;
    if (code == ERROR_ALREADY_EXISTS) return close_checked(event, ERROR_LOCK_VIOLATION);
    *out = event;
    return 0;
}

int32_t lite_fs_lock(LiteResource *out, LiteWriteError *error, const LitePath *file) {
    Target target;
    DWORD code = target_open(&target, file);
    if (code) return failed(error, WRITE_PATH, code);
    HANDLE event = NULL;
    code = check_destination(&target);
    if (!code) code = acquire_event(&target, &event);
    if (code) return failed(error, WRITE_LOCK, free_target(&target, code));
    Lock *lock = lite_alloc(sizeof(*lock));
    *lock = (Lock){event, target.parent};
    lite_free(target.path);
    out->handle = lock;
    return 1;
}

int32_t lite_fs_unlock(LiteWriteError *error, LiteResource *slot) {
    Lock *lock = slot->handle;
    slot->handle = NULL;
    if (!lock) return failed(error, WRITE_CLOSE, ERROR_INVALID_HANDLE);
    DWORD code = close_checked(lock->event, close_checked(lock->parent, 0));
    lite_free(lock);
    return !code || failed(error, WRITE_CLOSE, code);
}

void lite_fs_drop_lock(LiteResource *lock) {
    LiteWriteError ignored;
    if (lock->handle) lite_fs_unlock(&ignored, lock);
}
