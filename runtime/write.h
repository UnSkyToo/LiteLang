#ifndef LITE_WRITE_H
#define LITE_WRITE_H

#include "platform.h"

/* Private Windows x64 ABI. A consuming call takes the entire slot, even on
 * failure. Drop is idempotent on a cleared slot and never publishes. */
typedef struct { int32_t written, code; } LiteProgress;
typedef struct { int32_t state, stage, code, cleanup_code; } LiteFinish;
_Static_assert(sizeof(LiteProgress) == 8 && sizeof(LiteFinish) == 16, "write report layouts");
typedef struct { int32_t tag, pad, stage, code, state, tail; } LiteWriteError;
enum { WRITE_NEW, WRITE_REPLACE };
enum { WRITE_NOT_PUBLISHED, WRITE_PUBLISHED, WRITE_UNCERTAIN };
enum {
    WRITE_PATH = 1, WRITE_OPEN, WRITE_DATA, WRITE_FLUSH, WRITE_CLOSE,
    WRITE_PUBLISH, WRITE_CLEANUP, WRITE_LOCK, WRITE_RANDOM
};

_Static_assert(sizeof(LiteResource) == 8 && sizeof(LiteWriteError) == 24 &&
               offsetof(LiteWriteError, stage) == 8 && offsetof(LiteWriteError, state) == 16,
               "std.fs resource and failure layouts");

int32_t lite_fs_read_prefix(LiteList **out, LiteFsError *error, const LitePath *file, const int32_t *count);
int32_t lite_fs_file_digest(LiteString **out, LiteFsError *error, const LitePath *file);
int32_t lite_fs_text_digest(LiteString **out, LiteFsError *error, LiteString *const *text);
int32_t lite_fs_bytes_digest(LiteString **out, LiteFsError *error, const LiteListView *data);
int32_t lite_fs_generation(LiteString **out, LiteFsError *error, const LitePath *file);

int32_t lite_fs_ensure_directory(LiteWriteError *error, const LitePath *path);
int32_t lite_fs_begin_write(LiteResource *out, LiteWriteError *error, const LitePath *file, const int32_t *mode);
int32_t lite_fs_write_utf8(LiteWriteError *error, LiteResource *writer, LiteString *const *text);
int32_t lite_fs_write_bytes(LiteWriteError *error, LiteResource *writer, const LiteListView *bytes);
void lite_fs_write(LiteProgress *out, LiteResource *writer, const LiteListView *bytes);
int32_t lite_fs_flush(LiteWriteError *error, LiteResource *writer);
void lite_fs_commit_report(LiteFinish *out, LiteResource *writer);
void lite_fs_abort_report(LiteFinish *out, LiteResource *writer);
int32_t lite_fs_commit(LiteWriteError *error, LiteResource *writer);
int32_t lite_fs_abort(LiteWriteError *error, LiteResource *writer);
void lite_fs_drop_writer(LiteResource *writer);

int32_t lite_fs_create_temp_dir_in(LiteResource *out, LiteWriteError *error, const LitePath *parent,
                                   LiteString *const *prefix);
void lite_fs_temp_path(LitePath *out, const LiteResource *temp);
int32_t lite_fs_close_temp_dir(LiteWriteError *error, LiteResource *temp);
int32_t lite_fs_keep_temp_dir(LitePath *out, LiteWriteError *error, LiteResource *temp);
void lite_fs_drop_temp_dir(LiteResource *temp);

int32_t lite_fs_lock(LiteResource *out, LiteWriteError *error, const LitePath *file);
int32_t lite_fs_unlock(LiteWriteError *error, LiteResource *lock);
void lite_fs_drop_lock(LiteResource *lock);

int32_t lite_fs_system_error(LiteFsError *error, DWORD code);

#endif
