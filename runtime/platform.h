#ifndef LITE_PLATFORM_H
#define LITE_PLATFORM_H

#include "lite.h"
#include <stddef.h>
#include <wchar.h>
#ifndef WIN32_LEAN_AND_MEAN
#define WIN32_LEAN_AND_MEAN
#endif
#include <windows.h>

/* Windows x64 private ABI. All input slots are borrowed. Throwing functions
 * initialize only the selected output (1 = owned value, 0 = error).
 * Payload-free enums lower to i32. Others have an eight-byte payload offset. */
typedef struct { LiteString *text; } LitePath;
typedef struct { void *handle; } LiteResource;
typedef struct { LiteList *bytes; uint8_t eof; } LiteChunk;
typedef struct { int32_t tag, pad, code, tail; } LiteStreamError;
enum { STREAM_INVALID_LIMIT, STREAM_SYSTEM, STREAM_INVALID_PROGRESS };
_Static_assert(sizeof(LiteChunk) == 16 && offsetof(LiteChunk, eof) == 8 &&
               sizeof(LiteStreamError) == 16 && offsetof(LiteStreamError, code) == 8,
               "std.io chunk and stream error layouts");
typedef struct { LiteString *name; int32_t kind; } LiteDirEntry;
typedef struct { int32_t tag, pad, code, tail; } LiteEnvError;
typedef struct { int32_t tag, pad, value, end, input_length, tail; } LiteFsError;
enum { PATH_INVALID, PATH_SEGMENT, PATH_BASE };
enum { ENV_SYSTEM, ENV_INVALID_NAME };
enum { ENTRY_FILE, ENTRY_DIRECTORY, ENTRY_REPARSE, ENTRY_OTHER };
enum {
    FS_NOT_FOUND, FS_DENIED, FS_WRONG_KIND, FS_INVALID_UTF8,
    FS_TOO_LARGE, FS_INVALID_LIMIT, FS_SYSTEM, FS_INVALID_NAME
};

_Static_assert(sizeof(LitePath) == 8 && sizeof(LiteDirEntry) == 16 &&
               offsetof(LiteDirEntry, kind) == 8 && sizeof(LiteEnvError) == 16 &&
               offsetof(LiteEnvError, code) == 8 && sizeof(LiteFsError) == 24 &&
               offsetof(LiteFsError, value) == 8 && offsetof(LiteFsError, input_length) == 16,
               "platform values must match the LLVM layout");

int32_t lite_fs_parse(LitePath *out, int32_t *error, LiteString *const *text);
int32_t lite_fs_resolve(LitePath *out, int32_t *error, const LitePath *base, const LitePath *input);
int32_t lite_fs_join(LitePath *out, int32_t *error, const LitePath *parent, LiteString *const *segment);
LiteString *lite_fs_parent(const LitePath *path);
LiteString *lite_fs_file_name(const LitePath *path);
int32_t lite_fs_cwd(LitePath *out, LiteEnvError *error);
/* UTF-16 Win32 spelling of a normalized path. Caller frees with lite_free. */
wchar_t *lite_fs_native_path(const LitePath *path, LiteFsError *error);
int32_t lite_fs_read_bytes(LiteList **out, LiteFsError *error, const LitePath *file, const int32_t *limit);
int32_t lite_fs_open_reader(LiteResource *out, LiteFsError *error, const LitePath *file);
int32_t lite_fs_read_chunk(LiteChunk *out, LiteStreamError *error, LiteResource *reader, const int32_t *limit);
int32_t lite_fs_close_reader(LiteFsError *error, LiteResource *reader);
void lite_fs_drop_reader(LiteResource *reader);
int32_t lite_fs_read_utf8(LiteString **out, LiteFsError *error, const LitePath *file, const int32_t *limit);
int32_t lite_fs_read_dir(LiteList **out, LiteFsError *error, const LitePath *directory);
int32_t lite_fs_is_reparse_point(uint8_t *out, LiteFsError *error, const LitePath *file);
int32_t lite_fs_file_identity(LiteString **out, LiteFsError *error, const LitePath *file);
LiteList *lite_args(int32_t argc, wchar_t **argv);

/* Shared by args.obj and fs.obj without making either require the other.
 * A lone UTF-16 surrogate is an error, never a replacement character. */
static inline LiteString *lite_platform_string(const wchar_t *wide) {
    int length = (int)wcslen(wide);
    int n = length ? WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, wide, length,
                                         NULL, 0, NULL, NULL) : 0;
    if (length && !n) return NULL;
    LiteString *s = lite_alloc(sizeof(*s) + n);
    s->rc = 1;
    s->len = n;
    if (n && !WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, wide, length,
                                  (char *)s->data, n, NULL, NULL)) {
        lite_free(s);
        return NULL;
    }
    return s;
}

#endif
