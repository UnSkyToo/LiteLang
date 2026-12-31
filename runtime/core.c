#include "lite.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static void fail(const char *message) {
    fprintf(stderr, "lite: %s\n", message);
    exit(EXIT_FAILURE);
}

int32_t lite_next_identity(void) {
    static int32_t last;
    if (last == INT32_MAX) fail("identity space exhausted");
    return ++last;
}

void lite_panic(int32_t line, int32_t column, int32_t kind) {
    fprintf(stderr, "lite: %d:%d: %s\n", line, column,
            kind == 2 ? "division by zero" : "integer overflow");
    exit(EXIT_FAILURE);
}

#ifdef LITE_TEST
// Background process pumps allocate byte buffers. They never access Lite
// values or list reference counts. Only these two probes are shared.
#ifdef _WIN32
#include <intrin.h>
static volatile __int64 calls, live;
#define COUNT_UP(value) ((void)_InterlockedIncrement64(&(value)))
#define COUNT_DOWN(value) ((void)_InterlockedDecrement64(&(value)))
#define COUNT_READ(value) ((uint64_t)_InterlockedCompareExchange64(&(value), 0, 0))
#else
static uint64_t calls, live;
#define COUNT_UP(value) (++(value))
#define COUNT_DOWN(value) (--(value))
#define COUNT_READ(value) (value)
#endif
static uint64_t copied;
static uint64_t list_copies;
static uint64_t list_retains;
static uint64_t list_releases;

uint64_t lite_test_allocations(void) { return COUNT_READ(calls); }
uint64_t lite_test_copied_bytes(void) { return copied; }
void lite_test_note_copy(uint64_t len) { copied += len; }

/* Keep the report linkable even when the program does not use list.obj. */
uint64_t lite_test_list_copies(void) { return list_copies; }
uint64_t lite_test_list_retains(void) { return list_retains; }
uint64_t lite_test_list_releases(void) { return list_releases; }
void lite_test_note_list_copy(uint64_t count) { list_copies += count; }
void lite_test_note_list_retain(void) { ++list_retains; }
void lite_test_note_list_release(void) { ++list_releases; }

static int report_enabled(const char *name) {
    size_t size;
    char flag[2];
    return !getenv_s(&size, flag, sizeof(flag), name) && size == 2 && flag[0] == '1';
}

void lite_report(void) {
    if (report_enabled("LITE_TEST_COPIES"))
        fprintf(stderr, "lite:copy bytes=%llu\n", copied);
    if (report_enabled("LITE_TEST_LIST"))
        fprintf(stderr, "lite:list copies=%llu retains=%llu releases=%llu\n",
                list_copies, list_retains, list_releases);
    fprintf(stderr, "lite:alloc calls=%llu live=%llu\n", COUNT_READ(calls), COUNT_READ(live));
}
#endif

/* Count explicit text copies, independently of allocator growth and encoding. */
static void copy_text(unsigned char *dest, const void *src, uint64_t len) {
#ifdef LITE_TEST
    lite_test_note_copy(len);
#endif
    if (len) memcpy(dest, src, len);
}

void *lite_resize(void *p, uint64_t bytes) {
#ifdef LITE_TEST
    COUNT_UP(calls);
    if (!p) COUNT_UP(live);
#endif
    void *result = realloc(p, bytes ? bytes : 1);
    if (!result) fail("out of memory");
    return result;
}

void *lite_alloc(uint64_t bytes) {
    return lite_resize(NULL, bytes);
}

void lite_free(void *p) {
#ifdef LITE_TEST
    if (p) COUNT_DOWN(live);
#endif
    free(p);
}

void lite_retain(LiteString *s) {
    if (!s || !s->rc) return;
    if (s->rc == UINT64_MAX) fail("string reference count overflow");
    ++s->rc;
}

void lite_release(LiteString *s) {
    if (s && s->rc && !--s->rc) lite_free(s);
}

/* ByteLength and RuneCount both return a Lite int. Bound the size before
 * adding the header, growing a buffer or narrowing a length. */
static uint64_t combined_length(uint64_t a, uint64_t b) {
    if (a > INT32_MAX || b > INT32_MAX - a) fail("string too long");
    return a + b;
}

static LiteString *new_string(uint64_t len) {
    LiteString *s = lite_alloc(sizeof(LiteString) + len);
    s->rc = 1;
    s->len = len;
    return s;
}

LiteString *lite_concat(LiteString *a, LiteString *b) {
    LiteString *s = new_string(combined_length(a->len, b->len));
    copy_text(s->data, a->data, a->len);
    copy_text(s->data + a->len, b->data, b->len);
    return s;
}

LiteString *lite_int(int32_t i) {
    char buf[sizeof("-2147483648")];
    int len = snprintf(buf, sizeof(buf), "%d", i);
    LiteString *s = new_string((uint64_t)len);
    copy_text(s->data, buf, s->len);
    return s;
}

LiteString *lite_bool(int32_t b) {
    LiteString *s = new_string(b ? 4 : 5);
    copy_text(s->data, b ? "true" : "false", s->len);
    return s;
}

int32_t lite_equal(LiteString *a, LiteString *b) {
    return a == b || (a->len == b->len && !memcmp(a->data, b->data, a->len));
}

int32_t lite_bytes(LiteString *s) {
    if (s->len > INT32_MAX) fail("string too long");
    return (int32_t)s->len;
}

int32_t lite_runes(LiteString *s) {
    /* Literals are valid UTF-8 and all string operations preserve it. */
    int32_t count = 0;
    int32_t len = lite_bytes(s);
    for (int32_t i = 0; i < len; ++i) {
        if ((s->data[i] & 0xc0) != 0x80) ++count;
    }
    return count;
}

static void text_error(int32_t line, int32_t col, const char *message) {
    fprintf(stderr, "lite: %d:%d: %s\n", line, col, message);
    exit(EXIT_FAILURE);
}

void lite_view(LiteView *out, const LiteString *s) {
    out->data = s->data;
    out->len = s->len;
}

int32_t lite_boundary(const LiteString *s, int32_t pos) {
    return pos >= 0 && ((uint64_t)pos == s->len ||
           ((uint64_t)pos < s->len && (s->data[pos] & 0xc0) != 0x80));
}

void lite_view_range(LiteView *out, const LiteString *s, int32_t start, int32_t end,
                     int32_t line, int32_t col) {
    if (start > end || !lite_boundary(s, start) || !lite_boundary(s, end))
        text_error(line, col, "invalid UTF-8 byte range");
    out->data = s->data + start;
    out->len = (uint64_t)(end - start);
}

LiteString *lite_owned(const LiteView *v) {
    LiteString *s = new_string(v->len);
    copy_text(s->data, v->data, v->len);
    return s;
}

int32_t lite_view_equal(const LiteView *v, const LiteString *s) {
    return v->len == s->len && (!v->len || !memcmp(v->data, s->data, v->len));
}

int32_t lite_byte_at(const LiteView *v, int32_t pos, int32_t line, int32_t col) {
    if (pos < 0 || (uint64_t)pos >= v->len)
        text_error(line, col, "byte index out of bounds");
    return v->data[pos];
}

int32_t lite_char_at(const LiteView *v, int32_t pos, int32_t line, int32_t col) {
    int32_t first = lite_byte_at(v, pos, line, col);
    if (first < 0x80) return first;
    if (first < 0xc0) text_error(line, col, "not a UTF-8 scalar boundary");
    /* Strings are valid UTF-8 and views always end on a scalar boundary. */
    int width = first < 0xe0 ? 2 : first < 0xf0 ? 3 : 4;
    int32_t scalar = first & (0x7f >> width);
    for (int i = 1; i < width; ++i)
        scalar = (scalar << 6) | (v->data[pos + i] & 0x3f);
    return scalar;
}

int32_t lite_utf8_length(int32_t scalar) {
    if (scalar < 0 || (scalar >= 0xd800 && scalar <= 0xdfff) || scalar > 0x10ffff)
        fail("invalid Unicode scalar");
    return scalar < 0x80 ? 1 : scalar < 0x800 ? 2 : scalar < 0x10000 ? 3 : 4;
}

struct LiteBuilder {
    LiteString *buffer;
    uint64_t capacity;
};

LiteBuilder *lite_builder(void) {
    LiteBuilder *b = lite_alloc(sizeof(*b));
    b->buffer = NULL;
    b->capacity = 0;
    return b;
}

static unsigned char *extend(LiteBuilder *b, uint64_t extra) {
    uint64_t used = b->buffer ? b->buffer->len : 0;
    uint64_t len = combined_length(used, extra);
    if (len > b->capacity) {
        uint64_t capacity = b->capacity ? b->capacity * 2 : 32;
        if (capacity < len) capacity = len;
        if (capacity > INT32_MAX) capacity = INT32_MAX;
        b->buffer = lite_resize(b->buffer, sizeof(LiteString) + capacity);
        b->capacity = capacity;
        b->buffer->rc = 1;
    }
    b->buffer->len = len;
    return b->buffer->data + used;
}

void lite_append(LiteBuilder *b, LiteString *s) {
    if (s->len) copy_text(extend(b, s->len), s->data, s->len);
}

void lite_append_char(LiteBuilder *b, int32_t scalar) {
    static const unsigned char prefix[] = {0, 0, 0xc0, 0xe0, 0xf0};
    int width = lite_utf8_length(scalar);
    unsigned char *dest = extend(b, (uint64_t)width);
    for (int i = width - 1; i > 0; --i) {
        dest[i] = (unsigned char)(0x80 | (scalar & 0x3f));
        scalar >>= 6;
    }
    dest[0] = (unsigned char)(prefix[width] | scalar);
}

LiteString *lite_finish(LiteBuilder *b) {
    LiteString *s = b->buffer;
    lite_free(b);
    return s ? s : new_string(0);
}

void lite_drop(LiteBuilder *b) {
    if (!b) return;
    lite_free(b->buffer);
    lite_free(b);
}
