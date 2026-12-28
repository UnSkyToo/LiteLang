#ifndef LITE_RUNTIME_H
#define LITE_RUNTIME_H

#include <stdint.h>

/* Internal x64 ABI shared with the LLVM emitter. Results of constructors,
 * concatenation and formatting are owned. Other string arguments are borrowed.
 * A literal has rc=0, len and exactly len UTF-8 bytes, with no required NUL. */
typedef struct {
    uint64_t rc;
    uint64_t len;
    unsigned char data[];
} LiteString;
typedef struct LiteBuilder LiteBuilder;

/* v0.3 lists. A builder owns the same buffer as its frozen list. Elements
 * are moved in and out, copied only by snapshots and explicit value reads.
 * Empty record elements use stride 1. Maximum x64 element alignment is 8. */
typedef struct LiteList LiteList;
typedef void (*LiteElementOp)(void *slot);
typedef struct { const void *data; uint64_t count; } LiteListView;
typedef struct { const char *file; int32_t line; int32_t column; } LiteSite;
LiteList *lite_list_new(uint64_t stride, uint64_t align, LiteElementOp retain, LiteElementOp release);
void lite_list_retain(LiteList *list);
void lite_list_release(LiteList *list); /* NULL after move */
int32_t lite_list_count(const LiteList *list);
int32_t lite_list_capacity(const LiteList *list);
void lite_list_view(LiteListView *out, const LiteList *list);
int32_t lite_list_offset(int32_t length, int32_t from_end, const LiteSite *site);
void *lite_list_at(const LiteListView *view, uint64_t stride, int32_t i, const LiteSite *site);
void lite_list_range(LiteListView *out, const LiteListView *view, uint64_t stride, int32_t start, int32_t end, const LiteSite *site);
LiteList *lite_list_copy(const LiteListView *v, uint64_t stride, uint64_t align, LiteElementOp retain, LiteElementOp release);
void lite_list_reserve(LiteList *list, int32_t total, const LiteSite *site);
void lite_list_add(LiteList *list, void *owned_value);
void lite_list_set(LiteList *list, int32_t i, void *owned_value, const LiteSite *site);
void lite_list_remove(LiteList *list, void *out, const LiteSite *site);
void lite_list_clear(LiteList *list);

void lite_retain(LiteString *s);
int32_t lite_next_identity(void);
void lite_release(LiteString *s);
LiteString *lite_concat(LiteString *a, LiteString *b);
LiteString *lite_int(int32_t i);
LiteString *lite_bool(int32_t b);
int32_t lite_equal(LiteString *a, LiteString *b);
int32_t lite_bytes(LiteString *s);
int32_t lite_runes(LiteString *s);
void lite_print(LiteString *s);
LiteBuilder *lite_builder(void);
void lite_append(LiteBuilder *b, LiteString *s);
LiteString *lite_finish(LiteBuilder *b); /* consumes b */
void lite_drop(LiteBuilder *b);         /* NULL for a moved binding */
void lite_panic(int32_t line, int32_t column, int32_t kind); /* 1 overflow, 2 division by zero */

/* A view does not own its UTF-8 bytes. All output slots are caller-allocated.
 * Decoded scalars are i32. byte_at returns an unsigned byte zero-extended to i32. */
typedef struct {
    const unsigned char *data;
    uint64_t len;
} LiteView;
void lite_view(LiteView *out, const LiteString *s);
void lite_view_range(LiteView *out, const LiteString *s, int32_t start, int32_t end,
                     int32_t line, int32_t col);
LiteString *lite_owned(const LiteView *v);
int32_t lite_view_equal(const LiteView *v, const LiteString *s);
int32_t lite_boundary(const LiteString *s, int32_t pos);
int32_t lite_byte_at(const LiteView *v, int32_t pos, int32_t line, int32_t col);
int32_t lite_char_at(const LiteView *v, int32_t pos, int32_t line, int32_t col);
int32_t lite_utf8_length(int32_t scalar);
void lite_append_char(LiteBuilder *b, int32_t scalar);

/* Private std.io bindings return i32 success=1, failure=0. An enum is an i32
 * zero-based tag, padding and an 8-byte aligned payload. Both I/O enums have
 * a common prefix. InvalidUtf8 also carries the full input byte count. */
typedef struct {
    int32_t tag;
    int32_t padding;
    int32_t value;
    int32_t end;
} LiteIoError;
typedef struct {
    LiteIoError base;
    int32_t input_length;
    int32_t padding;
} LiteInputError;
int32_t lite_io_read(LiteString **out, LiteIoError *error);
int32_t lite_io_read_full(LiteString **out, LiteInputError *error);
int32_t lite_io_write(LiteIoError *error, LiteString *const *text);
int32_t lite_io_flush(LiteIoError *error);
int32_t lite_io_error_line(LiteIoError *error, LiteString *const *text);
/* At program exit check outstanding legacy print writes. Returns the original
 * exit code on success and a nonzero code on write or flush failure. */
int32_t lite_io_end(int32_t code);

/* Internal allocation API also used by the optional GC. */
void *lite_alloc(uint64_t bytes);
void *lite_resize(void *p, uint64_t bytes);
void lite_free(void *p);

/* Shared handles point at the object's field storage. Field offsets in bytes
 * are computed by the emitter, including strings nested in ordinary values.
 * Descriptor and offset vectors have static storage duration. */
typedef struct {
    uint64_t size;
    uint64_t ref_count;
    const uint64_t *refs;
    uint64_t string_count;
    const uint64_t *strings;
    /* Optional generated finalizer for tagged values. Fixed offsets and this
     * function must not both release the same fields. */
    void (*finalize)(void *object);
} LiteLayout;
typedef struct LiteRoot {
    struct LiteRoot *prev;
    void **slot;
} LiteRoot;

void *lite_gc_alloc(const LiteLayout *layout);
void lite_gc_push(LiteRoot *root, void **slot);
void lite_gc_pop(LiteRoot *root);
void lite_gc_collect(void);
uint64_t lite_gc_live(void);

#ifdef LITE_TEST
void lite_gc_probe(void); /* full collection, stderr "lite:gc live=N" */
void lite_report(void);   /* stderr "lite:alloc calls=N live=M" */
uint64_t lite_test_allocations(void);
uint64_t lite_test_copied_bytes(void); /* UTF-8 bytes copied by the runtime */
void lite_test_note_copy(uint64_t len);
uint64_t lite_test_list_copies(void);
uint64_t lite_test_list_retains(void);
uint64_t lite_test_list_releases(void);
#endif
#endif
