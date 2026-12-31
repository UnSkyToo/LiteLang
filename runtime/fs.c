#include "platform.h"

#include <string.h>

/* Normalize lexically, with an explicit drive or UNC share for absolute
 * paths. Never consult the process's current directory or per-drive state.
 * Keep the spelling of names (including case and Unicode normalization). */
static int separator(unsigned char c) { return c == '/' || c == '\\'; }

static int valid_segment(const unsigned char *p, size_t n) {
    if (!n || p[n-1] == '.' || p[n-1] == ' ') return 0;
    for (size_t i = 0; i < n; ++i)
        if (p[i] < 32 || strchr("\\/:*?\"<>|", p[i])) return 0;

    /* Device names also work with extensions. Don't let a relative path
     * select a console or port instead of a disk file. */
    size_t stem = 0;
    while (stem < n && p[stem] != '.') ++stem;
    while (stem && p[stem-1] == ' ') --stem;
    if (stem < 3 || stem > 7) return 1;
    char name[8] = {0};
    for (size_t i = 0; i < stem; ++i)
        name[i] = (char)(p[i] >= 'a' && p[i] <= 'z' ? p[i] - 32 : p[i]);
    if (!strcmp(name, "CON") || !strcmp(name, "NUL") || !strcmp(name, "AUX") ||
        !strcmp(name, "PRN") || !strcmp(name, "CONIN$") || !strcmp(name, "CONOUT$")) return 0;
    if (!strncmp(name, "LPT", 3) || !strncmp(name, "COM", 3)) {
        if (stem == 4 && p[3] >= '1' && p[3] <= '9') return 0;
        if (stem == 5 && p[3] == 0xc2 && (p[4] == 0xb9 || p[4] == 0xb2 || p[4] == 0xb3)) return 0;
    }
    return 1;
}

static size_t component_end(const unsigned char *p, size_t i, size_t n) {
    while (i < n && !separator(p[i])) ++i;
    return i;
}

static size_t last_start(const unsigned char *p, size_t n) {
    while (n && p[n-1] != '\\') --n;
    return n;
}

/* Roots include a final backslash. Relative paths have no root. */
static size_t root_length(const LiteString *s) {
    if (s->data[0] == '\\') {
        size_t server = component_end(s->data, 2, s->len);
        return component_end(s->data, server + 1, s->len) + 1;
    }
    return s->len >= 3 && s->data[1] == ':' ? 3 : 0;
}

/* Work in place on an owned buffer with one spare byte for a UNC root. */
static int32_t normalize(LitePath *out, int32_t *error, LiteString *s) {
    unsigned char *p = s->data;
    size_t n = s->len, i = 0, used = 0;
    if (!n) goto invalid;
    if (n >= 2 && p[1] == ':') {
        if (n < 3 || !separator(p[2]) ||
            !((p[0] >= 'a' && p[0] <= 'z') || (p[0] >= 'A' && p[0] <= 'Z'))) goto invalid;
        p[2] = '\\';
        used = i = 3;
    } else if (separator(p[0])) {
        if (n < 2 || !separator(p[1])) goto invalid;
        size_t server = component_end(p, 2, n);
        if (server == n || !valid_segment(p + 2, server - 2)) goto invalid;
        size_t share = component_end(p, server + 1, n);
        if (!valid_segment(p + server + 1, share - server - 1)) goto invalid;
        p[0] = p[1] = p[server] = p[share] = '\\';
        used = i = share + 1;
    }
    size_t root = used, floor = root;
    while (i < n) {
        if (separator(p[i])) { ++i; continue; }
        size_t start = i;
        i = component_end(p, i, n);
        size_t len = i - start;
        if (len == 1 && p[start] == '.') continue;
        int parent = len == 2 && p[start] == '.' && p[start+1] == '.';
        if (parent) {
            if (used > floor) {
                size_t last = last_start(p, used);
                used = last > root ? last - 1 : root;
                continue;
            }
            if (root) continue;
        } else if (!valid_segment(p + start, len)) goto invalid;
        if (used > root) p[used++] = '\\';
        memmove(p + used, p + start, len);
        used += len;
        if (parent) floor = used; /* Leading .. cannot cancel another .. */
    }
    if (!used) p[used++] = '.';
    if (used > INT32_MAX) goto invalid;
    s->len = used;
    out->text = s;
    return 1;

invalid:
    lite_free(s);
    *error = PATH_INVALID;
    return 0;
}

static LiteString *path_buffer(size_t n) {
    LiteString *s = lite_alloc(sizeof(*s) + n + 1);
    s->rc = 1;
    s->len = n;
    return s;
}

int32_t lite_fs_parse(LitePath *out, int32_t *error, LiteString *const *text) {
    LiteString *s = path_buffer((*text)->len);
    memcpy(s->data, (*text)->data, s->len);
#ifdef LITE_TEST
    lite_test_note_copy(s->len);
#endif
    return normalize(out, error, s);
}

static int32_t combine(LitePath *out, int32_t *error, const LiteString *a, const LiteString *b) {
    size_t n = a->len + b->len + 1;
    if (n > INT32_MAX) {
        *error = PATH_INVALID;
        return 0;
    }
    LiteString *s = path_buffer(n);
    memcpy(s->data, a->data, a->len);
    s->data[a->len] = '\\';
    memcpy(s->data + a->len + 1, b->data, b->len);
#ifdef LITE_TEST
    lite_test_note_copy(n - 1);
#endif
    return normalize(out, error, s);
}

int32_t lite_fs_resolve(LitePath *out, int32_t *error, const LitePath *base, const LitePath *input) {
    if (!root_length(base->text)) {
        *error = PATH_BASE;
        return 0;
    }
    if (root_length(input->text)) {
        lite_retain(input->text);
        *out = *input;
        return 1;
    }
    return combine(out, error, base->text, input->text);
}

int32_t lite_fs_join(LitePath *out, int32_t *error, const LitePath *parent, LiteString *const *segment) {
    if (!valid_segment((*segment)->data, (*segment)->len)) {
        *error = PATH_SEGMENT;
        return 0;
    }
    return combine(out, error, parent->text, *segment);
}

LiteString *lite_fs_parent(const LitePath *path) {
    const LiteString *s = path->text;
    size_t root = root_length(s);
    size_t start = last_start(s->data, s->len);
    /* Empty string is a private sentinel, converted to None by std.path. */
    size_t len = s->len == root ? 0 : start > root ? start - 1 : start;
    return lite_owned(&(LiteView){s->data, len});
}

LiteString *lite_fs_file_name(const LitePath *path) {
    const LiteString *s = path->text;
    size_t start = last_start(s->data, s->len);
    return lite_owned(&(LiteView){s->data + start, s->len - start});
}

int32_t lite_fs_cwd(LitePath *out, LiteEnvError *error) {
    DWORD capacity = 256;
    for (;;) {
        wchar_t *wide = lite_alloc(sizeof(wchar_t) * capacity);
        DWORD n = GetCurrentDirectoryW(capacity, wide);
        if (!n) {
            DWORD code = GetLastError();
            lite_free(wide);
            *error = (LiteEnvError){ENV_SYSTEM, 0, (int32_t)code, 0};
            return 0;
        }
        if (n >= capacity) {
            lite_free(wide);
            capacity = n;
            continue;
        }
        LiteString *s = lite_platform_string(wide);
        lite_free(wide);
        int32_t ignored;
        if (s && normalize(out, &ignored, lite_resize(s, sizeof(*s) + s->len + 1))) return 1;
        *error = (LiteEnvError){ENV_INVALID_NAME, 0, 0, 0};
        return 0;
    }
}

static int32_t fail(LiteFsError *error, int32_t tag, int32_t value) {
    *error = (LiteFsError){tag, 0, value, 0, 0, 0};
    return 0;
}

static int32_t system_error(LiteFsError *error, DWORD code) {
    int32_t tag;
    switch (code) {
    case ERROR_FILE_NOT_FOUND: case ERROR_PATH_NOT_FOUND: case ERROR_INVALID_DRIVE:
        tag = FS_NOT_FOUND; break;
    case ERROR_ACCESS_DENIED: case ERROR_SHARING_VIOLATION: case ERROR_LOCK_VIOLATION:
        tag = FS_DENIED; break;
    case ERROR_DIRECTORY:
        tag = FS_WRONG_KIND; break;
    case ERROR_NO_UNICODE_TRANSLATION: case ERROR_INVALID_NAME:
        tag = FS_INVALID_NAME; break;
    default:
        tag = FS_SYSTEM;
    }
    return fail(error, tag, (int32_t)code);
}

/* Normalized absolute paths can use the long path namespace. Leave room for
 * the directory search suffix and the terminating NUL. */
static wchar_t *native_path(const LitePath *path, LiteFsError *error) {
    const LiteString *s = path->text;
    int absolute = root_length(s) != 0;
    int unc = s->data[0] == '\\';
    int prefix = unc ? 8 : absolute ? 4 : 0;
    int skip = unc ? 2 : 0;
    const char *bytes = (const char *)s->data + skip;
    int length = (int)s->len - skip;
    int n = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, bytes, length, NULL, 0);
    if (!n) {
        system_error(error, GetLastError());
        return NULL;
    }
    wchar_t *wide = lite_alloc(((size_t)n + prefix + 3) * sizeof(wchar_t));
    if (prefix) wmemcpy(wide, L"\\\\?\\UNC\\", prefix);
    if (!MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, bytes, length, wide + prefix, n)) {
        system_error(error, GetLastError());
        lite_free(wide);
        return NULL;
    }
    wide[(size_t)prefix + n] = 0;
    return wide;
}

int32_t lite_fs_is_reparse_point(uint8_t *out, LiteFsError *error, const LitePath *file) {
    wchar_t *wide = native_path(file, error);
    if (!wide) return 0;
    DWORD attrs = GetFileAttributesW(wide);
    if (attrs == INVALID_FILE_ATTRIBUTES) system_error(error, GetLastError());
    lite_free(wide);
    if (attrs == INVALID_FILE_ATTRIBUTES) return 0;
    *out = (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0;
    return 1;
}

int32_t lite_fs_file_identity(LiteString **out, LiteFsError *error, const LitePath *file) {
    wchar_t *wide = native_path(file, error);
    if (!wide) return 0;
    HANDLE handle = CreateFileW(wide, 0, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                                NULL, OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS, NULL);
    if (handle == INVALID_HANDLE_VALUE) system_error(error, GetLastError());
    lite_free(wide);
    if (handle == INVALID_HANDLE_VALUE) return 0;

    FILE_ID_INFO id;
    _Static_assert(sizeof(id) == 24, "volume serial and 128-bit file ID");
    BOOL ok = GetFileInformationByHandleEx(handle, FileIdInfo, &id, sizeof(id));
    if (!ok) system_error(error, GetLastError());
    if (!CloseHandle(handle) && ok) return system_error(error, GetLastError());
    if (!ok) return 0;

    static const unsigned char hex[] = "0123456789abcdef";
    const unsigned char *data = (const unsigned char *)&id;
    unsigned char encoded[2 * sizeof(id)];
    for (size_t i = 0; i < sizeof(id); ++i) {
        encoded[2*i] = hex[data[i] >> 4];
        encoded[2*i+1] = hex[data[i] & 15];
    }
    *out = lite_owned(&(LiteView){encoded, sizeof(encoded)});
    return 1;
}

/* Full reads must check EOF even at the exact limit. Prefix reads never
 * probe the next byte or allocate for the rest of a potentially huge file. */
static LiteString *read_data(HANDLE handle, LiteFsError *error, int32_t limit, int prefix) {
    LARGE_INTEGER size;
    if (!GetFileSizeEx(handle, &size)) {
        system_error(error, GetLastError());
        return NULL;
    }
    if (!prefix && size.QuadPart > limit) {
        fail(error, FS_TOO_LARGE, limit);
        return NULL;
    }
    DWORD length = size.QuadPart > limit ? (DWORD)limit : size.LowPart;
    LiteString *s = lite_alloc(sizeof(*s) + length);
    s->rc = 1;
    s->len = length;
    DWORD used = 0;
    for (;;) {
        unsigned char extra;
        DWORD request = length - used, count = 0;
        if (prefix && !request) return s;
        if (request > 65536) request = 65536;
        if (!ReadFile(handle, request ? s->data + used : &extra, request ? request : 1, &count, NULL)) {
            system_error(error, GetLastError());
            break;
        }
        if (!count) {
            if (prefix || used == length) {
                s->len = used;
                return s;
            }
            system_error(error, ERROR_HANDLE_EOF);
            break;
        }
        if (used == length) {
            if (used == (DWORD)limit) fail(error, FS_TOO_LARGE, limit);
            else system_error(error, ERROR_FILE_INVALID);
            break;
        }
        used += count;
    }
    lite_free(s);
    return NULL;
}

static HANDLE open_input(const LitePath *file, LiteFsError *error) {
    wchar_t *wide = native_path(file, error);
    if (!wide) return NULL;
    DWORD attrs = GetFileAttributesW(wide);
    if (attrs == INVALID_FILE_ATTRIBUTES || (attrs & FILE_ATTRIBUTE_DIRECTORY)) {
        system_error(error, attrs == INVALID_FILE_ATTRIBUTES ? GetLastError() : ERROR_DIRECTORY);
        lite_free(wide);
        return NULL;
    }
    HANDLE handle = CreateFileW(wide, GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_DELETE, NULL,
                                OPEN_EXISTING, FILE_FLAG_SEQUENTIAL_SCAN, NULL);
    if (handle == INVALID_HANDLE_VALUE) system_error(error, GetLastError());
    lite_free(wide);
    if (handle == INVALID_HANDLE_VALUE) return NULL;
    return handle;
}

int32_t lite_fs_open_reader(LiteResource *out, LiteFsError *error, const LitePath *file) {
    HANDLE h = open_input(file, error);
    if (!h) return 0;
    out->handle = h;
    return 1;
}

int32_t lite_fs_read_chunk(LiteChunk *out, LiteStreamError *error, LiteResource *reader, const int32_t *limit) {
    if (*limit <= 0) {
        *error = (LiteStreamError){STREAM_INVALID_LIMIT, 0, *limit, 0};
        return 0;
    }
    unsigned char buffer[16384];
    DWORD requested = (DWORD)*limit < sizeof(buffer) ? (DWORD)*limit : (DWORD)sizeof(buffer);
    DWORD done;
    if (!ReadFile(reader->handle, buffer, requested, &done, NULL)) {
        *error = (LiteStreamError){STREAM_SYSTEM, 0, (int32_t)GetLastError(), 0};
        return 0;
    }
    if (done > requested) {
        *error = (LiteStreamError){STREAM_INVALID_PROGRESS, 0, 0, 0};
        return 0;
    }
    out->bytes = lite_list_copy(&(LiteListView){buffer, done}, 1, 1, NULL, NULL);
    out->eof = done == 0;
    return 1;
}

int32_t lite_fs_close_reader(LiteFsError *error, LiteResource *reader) {
    HANDLE h = reader->handle;
    reader->handle = NULL;
    if (!h) return system_error(error, ERROR_INVALID_HANDLE);
    return CloseHandle(h) || system_error(error, GetLastError());
}

void lite_fs_drop_reader(LiteResource *reader) {
    LiteFsError ignored;
    if (reader->handle) lite_fs_close_reader(&ignored, reader);
}

static LiteString *read_file(const LitePath *file, LiteFsError *error, int32_t limit, int prefix) {
    if (limit < 0) {
        fail(error, FS_INVALID_LIMIT, limit);
        return NULL;
    }
    HANDLE handle = open_input(file, error);
    if (!handle) return NULL;
    LiteString *s = read_data(handle, error, limit, prefix);
    if (!CloseHandle(handle) && s) {
        system_error(error, GetLastError());
        lite_free(s);
        return NULL;
    }
    return s;
}

static int32_t read_bytes(LiteList **out, LiteFsError *error, const LitePath *file, int32_t limit, int prefix) {
    LiteString *s = read_file(file, error, limit, prefix);
    if (!s) return 0;
    *out = lite_list_copy(&(LiteListView){s->data, s->len}, 1, 1, NULL, NULL);
    lite_free(s);
    return 1;
}

int32_t lite_fs_read_bytes(LiteList **out, LiteFsError *error, const LitePath *file, const int32_t *limit) {
    return read_bytes(out, error, file, *limit, 0);
}

int32_t lite_fs_read_prefix(LiteList **out, LiteFsError *error, const LitePath *file, const int32_t *count) {
    return read_bytes(out, error, file, *count, 1);
}

/* Keep the read-only object usable without pulling in the writer or CNG. */
wchar_t *lite_fs_native_path(const LitePath *path, LiteFsError *error) {
    return native_path(path, error);
}

int32_t lite_fs_system_error(LiteFsError *error, DWORD code) {
    return system_error(error, code);
}

/* Same invalid-prefix convention as std.io. In particular, a bad continuation
 * byte is outside the interval, but a truncated sequence runs to EOF. */
static int32_t validate(const LiteString *s, LiteFsError *error) {
    int32_t n = (int32_t)s->len;
    int32_t i = 0, start = 0;
    while (i < n) {
        start = i;
        unsigned char lead = s->data[i++];
        if (lead < 0x80) continue;
        if (lead < 0xc2 || lead > 0xf4) goto invalid;
        int left = lead < 0xe0 ? 1 : lead < 0xf0 ? 2 : 3;
        int low = lead == 0xe0 ? 0xa0 : lead == 0xf0 ? 0x90 : 0x80;
        int high = lead == 0xed ? 0x9f : lead == 0xf4 ? 0x8f : 0xbf;
        while (left--) {
            if (i == n || s->data[i] < low || s->data[i] > high) goto invalid;
            ++i;
            low = 0x80;
            high = 0xbf;
        }
    }
    return 1;
invalid:
    *error = (LiteFsError){FS_INVALID_UTF8, 0, start, i, n, 0};
    return 0;
}

int32_t lite_fs_read_utf8(LiteString **out, LiteFsError *error, const LitePath *file, const int32_t *limit) {
    LiteString *s = read_file(file, error, *limit, 0);
    if (!s) return 0;
    if (!validate(s, error)) {
        lite_free(s);
        return 0;
    }
    *out = s;
    return 1;
}

static void retain_entry(void *slot) { lite_retain(((LiteDirEntry *)slot)->name); }
static void release_entry(void *slot) { lite_release(((LiteDirEntry *)slot)->name); }

static int32_t entry_kind(DWORD attrs) {
    if (attrs & FILE_ATTRIBUTE_REPARSE_POINT) return ENTRY_REPARSE;
    if (attrs & FILE_ATTRIBUTE_DIRECTORY) return ENTRY_DIRECTORY;
    if (attrs & FILE_ATTRIBUTE_DEVICE) return ENTRY_OTHER;
    return ENTRY_FILE;
}

static int32_t enumerate(HANDLE search, WIN32_FIND_DATAW *data, LiteList *list, LiteFsError *error) {
    do {
        if (!wcscmp(data->cFileName, L".") || !wcscmp(data->cFileName, L"..")) continue;
        LiteDirEntry entry = {lite_platform_string(data->cFileName), entry_kind(data->dwFileAttributes)};
        if (!entry.name) return fail(error, FS_INVALID_NAME, 0);
        lite_list_add(list, &entry);
    } while (FindNextFileW(search, data));
    DWORD code = GetLastError();
    return code == ERROR_NO_MORE_FILES || system_error(error, code);
}

int32_t lite_fs_read_dir(LiteList **out, LiteFsError *error, const LitePath *directory) {
    wchar_t *wide = native_path(directory, error);
    if (!wide) return 0;
    DWORD attrs = GetFileAttributesW(wide);
    if (attrs == INVALID_FILE_ATTRIBUTES || !(attrs & FILE_ATTRIBUTE_DIRECTORY)) {
        system_error(error, attrs == INVALID_FILE_ATTRIBUTES ? GetLastError() : ERROR_DIRECTORY);
        lite_free(wide);
        return 0;
    }
    size_t n = wcslen(wide);
    if (wide[n-1] != '\\') wide[n++] = '\\';
    wide[n++] = '*';
    wide[n] = 0;
    WIN32_FIND_DATAW data;
    HANDLE search = FindFirstFileW(wide, &data);
    DWORD code = search == INVALID_HANDLE_VALUE ? GetLastError() : ERROR_SUCCESS;
    lite_free(wide);
    if (code && code != ERROR_FILE_NOT_FOUND) return system_error(error, code);

    LiteList *list = lite_list_new(sizeof(LiteDirEntry), 8, retain_entry, release_entry);
    if (search != INVALID_HANDLE_VALUE) {
        int32_t ok = enumerate(search, &data, list, error);
        if (!FindClose(search) && ok) ok = system_error(error, GetLastError());
        if (!ok) {
            lite_list_release(list);
            return 0;
        }
    }
    *out = list;
    return 1;
}
