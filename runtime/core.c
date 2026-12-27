#include "lite.h"

#include <fcntl.h>
#include <io.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#define WIN32_LEAN_AND_MEAN
#include <windows.h>

static void fail(const char *message) {
    fprintf(stderr, "lite: %s\n", message);
    exit(EXIT_FAILURE);
}

void lite_panic(int32_t line, int32_t column, int32_t kind) {
    fprintf(stderr, "lite: %d:%d: %s\n", line, column,
            kind == 2 ? "division by zero" : "integer overflow");
    exit(EXIT_FAILURE);
}

#ifdef LITE_TEST
static uint64_t calls;
static uint64_t live;

void lite_report(void) {
    fprintf(stderr, "lite:alloc calls=%llu live=%llu\n", calls, live);
}
#endif

void *lite_resize(void *p, uint64_t bytes) {
#ifdef LITE_TEST
    ++calls;
    if (!p) ++live;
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
    if (p) --live;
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
    memcpy(s->data, a->data, a->len);
    memcpy(s->data + a->len, b->data, b->len);
    return s;
}

LiteString *lite_int(int32_t i) {
    char buf[sizeof("-2147483648")];
    int len = snprintf(buf, sizeof(buf), "%d", i);
    LiteString *s = new_string((uint64_t)len);
    memcpy(s->data, buf, s->len);
    return s;
}

LiteString *lite_bool(int32_t b) {
    LiteString *s = new_string(b ? 4 : 5);
    memcpy(s->data, b ? "true" : "false", s->len);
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

void lite_append(LiteBuilder *b, LiteString *s) {
    if (!s->len) return;
    uint64_t used = b->buffer ? b->buffer->len : 0;
    uint64_t len = combined_length(used, s->len);
    if (len > b->capacity) {
        uint64_t capacity = b->capacity ? b->capacity * 2 : 32;
        if (capacity < len) capacity = len;
        if (capacity > INT32_MAX) capacity = INT32_MAX;
        b->buffer = lite_resize(b->buffer, sizeof(LiteString) + capacity);
        b->capacity = capacity;
        b->buffer->rc = 1;
    }
    memcpy(b->buffer->data + used, s->data, s->len);
    b->buffer->len = len;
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

static void write_console(HANDLE out, const WCHAR *data, DWORD count) {
    while (count) {
        DWORD n;
        if (!WriteConsoleW(out, data, count, &n, NULL) || !n) fail("stdout write failed");
        data += n;
        count -= n;
    }
}

void lite_print(LiteString *s) {
    static int initialized;
    static HANDLE console;
    if (!initialized) {
        DWORD mode;
        HANDLE out = GetStdHandle(STD_OUTPUT_HANDLE);
        if (GetConsoleMode(out, &mode)) {
            console = out;
        } else if (_setmode(_fileno(stdout), _O_BINARY) == -1) {
            fail("cannot set stdout to binary mode");
        }
        initialized = 1;
    }
    if (!console) {
        if (fwrite(s->data, 1, s->len, stdout) != s->len || fputc('\n', stdout) == EOF)
            fail("stdout write failed");
        return;
    }

    /* Avoid changing the console's global code page. End each UTF-8 chunk
     * on a scalar boundary, even when a character spans four bytes. */
    WCHAR buf[1024];
    for (uint64_t pos = 0; pos < s->len;) {
        uint64_t end = pos + 1024;
        if (end > s->len) end = s->len;
        while (end < s->len && (s->data[end] & 0xc0) == 0x80) --end;
        int n = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS,
                                    (const char *)s->data + pos, (int)(end - pos), buf, 1024);
        if (!n) fail("invalid UTF-8");
        write_console(console, buf, (DWORD)n);
        pos = end;
    }
    write_console(console, L"\r\n", 2);
}
