#include "lite.h"

#include <stddef.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#define WIN32_LEAN_AND_MEAN
#include <windows.h>

_Static_assert(sizeof(LiteIoError) == 16 && offsetof(LiteIoError, value) == 8 &&
               sizeof(LiteInputError) == 24 && offsetof(LiteInputError, input_length) == 16,
               "std.io errors must match the active LLVM payload");

enum { INVALID_UTF8, INPUT_IO, TOO_LARGE };
enum { OUTPUT_STDOUT, OUTPUT_STDERR };
enum { INPUT_LIMIT = 64 * 1024 * 1024, READ_CHUNK = 64 * 1024 };

static int32_t platform_code(DWORD code) {
    return code <= INT32_MAX ? (int32_t)code : 0;
}

static int32_t failure(LiteIoError *error, int32_t tag, int32_t value, int32_t end) {
    *error = (LiteIoError){tag, 0, value, end};
    return 0;
}

/* Report the same maximal invalid prefix as Rust's Utf8Error. A rejected
 * continuation byte is excluded. A truncated sequence extends through EOF. */
static int32_t validate(const unsigned char *data, int32_t len, LiteIoError *error) {
    for (int32_t i = 0; i < len;) {
        int32_t start = i;
        unsigned char first = data[i++];
        if (first < 0x80) continue;
        if (first < 0xc2 || first > 0xf4)
            return failure(error, INVALID_UTF8, start, i);

        int remaining = first < 0xe0 ? 1 : first < 0xf0 ? 2 : 3;
        /* Exclude overlong encodings, surrogates and values above U+10FFFF. */
        int low = first == 0xe0 ? 0xa0 : first == 0xf0 ? 0x90 : 0x80;
        int high = first == 0xed ? 0x9f : first == 0xf4 ? 0x8f : 0xbf;
        while (remaining--) {
            if (i == len || data[i] < low || data[i] > high)
                return failure(error, INVALID_UTF8, start, i);
            ++i;
            low = 0x80;
            high = 0xbf;
        }
    }
    return 1;
}

static int32_t read_all(LiteString **out, LiteIoError *error, int32_t *input_length) {
    HANDLE input = GetStdHandle(STD_INPUT_HANDLE);
    DWORD mode;
    if (GetConsoleMode(input, &mode)) return failure(error, INPUT_IO, -1, 0);

    /* Read directly into the eventual string. Only commit its slot after EOF
     * and validation. Probe one extra byte at the limit without growing it. */
    DWORD capacity = 4096, used = 0;
    LiteString *s = lite_alloc(sizeof(*s) + capacity);
    for (;;) {
        if (used == capacity && capacity < INPUT_LIMIT) {
            capacity *= 2;
            s = lite_resize(s, sizeof(*s) + capacity);
        }
        unsigned char extra;
        DWORD count = 0, request = capacity - used;
        if (request > READ_CHUNK) request = READ_CHUNK;
        if (!ReadFile(input, request ? s->data + used : &extra,
                      request ? request : 1, &count, NULL)) {
            DWORD code = GetLastError();
            if (code == ERROR_BROKEN_PIPE || code == ERROR_HANDLE_EOF) break;
            if (code != ERROR_MORE_DATA || !count) {
                lite_free(s);
                return failure(error, INPUT_IO, platform_code(code), 0);
            }
        }
        if (!count) break;
        if (used == INPUT_LIMIT) {
            lite_free(s);
            return failure(error, TOO_LARGE, INPUT_LIMIT, 0);
        }
        used += count;
    }
    *input_length = (int32_t)used;
    if (!validate(s->data, (int32_t)used, error)) {
        lite_free(s);
        return 0;
    }
    if (used < capacity) s = lite_resize(s, sizeof(*s) + used);
    s->rc = 1;
    s->len = used;
    *out = s;
    return 1;
}

int32_t lite_io_read(LiteString **out, LiteIoError *error) {
    int32_t length;
    return read_all(out, error, &length);
}

int32_t lite_io_read_full(LiteString **out, LiteInputError *error) {
    LiteInputError result = {0};
    if (read_all(out, &result.base, &result.input_length)) return 1;
    *error = result;
    return 0;
}

/* Synchronous Win32 handles bypass CRT text mode and preserve the OS error.
 * Flush drains our buffer to the handle. FlushFileBuffers would instead wait
 * for a pipe reader to consume the data and can deadlock a protocol. */
typedef struct {
    HANDLE handle;
    BOOL console;
    DWORD used;
    unsigned char bytes[4096];
} Output;

static Output streams[2];

static Output *stream(int tag) {
    Output *out = &streams[tag];
    if (!out->handle) {
        DWORD mode;
        out->handle = GetStdHandle(tag == OUTPUT_STDOUT ? STD_OUTPUT_HANDLE : STD_ERROR_HANDLE);
        out->console = GetConsoleMode(out->handle, &mode);
    }
    return out;
}

/* Internal status is -1 for success, or a nonnegative platform error code. */
static int32_t write_all(Output *out, const unsigned char *data, DWORD count) {
    while (count) {
        DWORD written;
        if (!WriteFile(out->handle, data, count, &written, NULL))
            return platform_code(GetLastError());
        if (!written) return 0;
        data += written;
        count -= written;
    }
    return -1;
}

static int32_t drain(Output *out) {
    DWORD count = out->used;
    out->used = 0; /* A failed write may already have committed a prefix. */
    return write_all(out, out->bytes, count);
}

static int32_t write_console(HANDLE handle, const unsigned char *data, DWORD count) {
    WCHAR buf[1024];
    while (count) {
        DWORD chunk = count < 1024 ? count : 1024;
        while (chunk < count && (data[chunk] & 0xc0) == 0x80) --chunk;
        int len = MultiByteToWideChar(CP_UTF8, MB_ERR_INVALID_CHARS, (const char *)data,
                                      (int)chunk, buf, 1024);
        if (!len) return platform_code(GetLastError());
        for (DWORD pos = 0; pos < (DWORD)len;) {
            DWORD written;
            if (!WriteConsoleW(handle, buf + pos, (DWORD)len - pos, &written, NULL))
                return platform_code(GetLastError());
            if (!written) return 0;
            pos += written;
        }
        count -= chunk;
        data += chunk;
    }
    return -1;
}

static int32_t write_bytes(Output *out, const unsigned char *data, DWORD count) {
    if (out->console) return write_console(out->handle, data, count);
    if (count > sizeof(out->bytes) - out->used) {
        int32_t status = drain(out);
        if (status >= 0) return status;
        if (count > sizeof(out->bytes)) return write_all(out, data, count);
    }
    memcpy(out->bytes + out->used, data, count);
#ifdef LITE_TEST
    lite_test_note_copy(count);
#endif
    out->used += count;
    return -1;
}

int32_t lite_io_write(LiteIoError *error, LiteString *const *text) {
    int32_t status = write_bytes(stream(OUTPUT_STDOUT), (*text)->data, (DWORD)(*text)->len);
    return status < 0 ? 1 : failure(error, OUTPUT_STDOUT, status, 0);
}

int32_t lite_io_flush(LiteIoError *error) {
    int32_t status = drain(&streams[OUTPUT_STDOUT]);
    return status < 0 ? 1 : failure(error, OUTPUT_STDOUT, status, 0);
}

int32_t lite_io_error_line(LiteIoError *error, LiteString *const *text) {
    Output *out = stream(OUTPUT_STDERR);
    int32_t status = write_bytes(out, (*text)->data, (DWORD)(*text)->len);
    if (status < 0) status = write_bytes(out, (const unsigned char *)"\n", 1);
    if (status < 0) status = drain(out);
    return status < 0 ? 1 : failure(error, OUTPUT_STDERR, status, 0);
}

/* A fatal runtime error calls exit() before main reaches lite_io_end. Keep
 * legacy print's earlier output in that case, just as CRT buffering did. */
static void flush_before_exit(void) {
    (void)drain(&streams[OUTPUT_STDOUT]);
}

void lite_print(LiteString *s) {
    static int registered;
    Output *out = stream(OUTPUT_STDOUT);
    if (!registered) {
        if (atexit(flush_before_exit)) {
            fputs("lite: cannot register stdout flush\n", stderr);
            exit(EXIT_FAILURE);
        }
        registered = 1;
    }
    const unsigned char *newline = (const unsigned char *)(out->console ? "\r\n" : "\n");
    if (write_bytes(out, s->data, (DWORD)s->len) >= 0 ||
        write_bytes(out, newline, out->console ? 2 : 1) >= 0) {
        fputs("lite: stdout write failed\n", stderr);
        exit(EXIT_FAILURE);
    }
}

int32_t lite_io_end(int32_t code) {
    LiteIoError error;
    if (lite_io_flush(&error)) return code;
    fputs("lite: stdout write failed\n", stderr);
    return EXIT_FAILURE;
}
