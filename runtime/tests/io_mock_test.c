/* Replace only the Win32 calls at the device boundary. Keep the actual
 * buffering, UTF-8 decoding, short-write loops and ABI entry points. */
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <assert.h>
#include <stdint.h>
#include <string.h>

static DWORD input_mode, input_calls;
static BOOL console;
static DWORD calls, fail_at, zero_at, limit, received_size;
static unsigned char received[8192];
static DWORD expected_handle;

static BOOL mock_read(HANDLE handle, unsigned char *data, DWORD request, DWORD *count) {
    assert((DWORD)(uintptr_t)handle == STD_INPUT_HANDLE && request > 0);
    ++input_calls;
    if (input_calls == 1) {
        data[0] = 0xff; /* A read failure must take precedence over bad UTF-8. */
        *count = 1;
        return TRUE;
    }
    assert(input_calls == 2);
    SetLastError(input_mode);
    return FALSE;
}

static BOOL mock_write(HANDLE handle, const void *data, DWORD count, DWORD *written, DWORD unit) {
    assert((DWORD)(uintptr_t)handle == expected_handle && count);
    assert(unit == (console ? 2u : 1u));
    ++calls;
    if (calls == fail_at) {
        SetLastError(ERROR_WRITE_FAULT);
        return FALSE;
    }
    if (calls == zero_at) {
        *written = 0;
        return TRUE;
    }
    *written = count < limit ? count : limit;
    assert(*written && received_size + *written * unit <= sizeof(received));
    memcpy(received + received_size, data, *written * unit);
    received_size += *written * unit;
    return TRUE;
}

#define GetStdHandle(id) ((HANDLE)(uintptr_t)(id))
#define GetConsoleMode(h, mode) ((void)(mode), console)
#define ReadFile(h, data, n, count, op) mock_read(h, data, n, count)
#define WriteFile(h, data, n, count, op) mock_write(h, data, n, count, 1)
#define WriteConsoleW(h, data, n, count, op) mock_write(h, data, n, count, 2)
#include "../io.c"

static void reset(DWORD handle) {
    memset(streams, 0, sizeof(streams));
    calls = fail_at = zero_at = received_size = 0;
    expected_handle = handle;
    limit = 2;
    console = FALSE;
}

static void reads(void) {
    LiteIoError error;
    LiteString *sentinel = lite_int(5), *out = sentinel;
    console = TRUE;
    assert(!lite_io_read(&out, &error) && !input_calls);
    assert(error.tag == 1 && error.value == -1 && out == sentinel);
    console = FALSE;
    input_mode = ERROR_READ_FAULT;
    assert(!lite_io_read(&out, &error) && input_calls == 2);
    assert(error.tag == 1 && error.value == ERROR_READ_FAULT && out == sentinel);
    input_mode = 0xffffffff;
    input_calls = 0;
    assert(!lite_io_read(&out, &error) && input_calls == 2);
    assert(error.tag == 1 && !error.value && out == sentinel);
    lite_release(sentinel);
}

static void writes(void) {
    LiteIoError error = {99, 0, 0, 0};
    LiteString *s = lite_int(12345);
    reset(STD_OUTPUT_HANDLE);
#ifdef LITE_TEST
    uint64_t copied = lite_test_copied_bytes();
#endif
    assert(lite_io_write(&error, &s) && !calls);
    assert(lite_io_flush(&error) && error.tag == 99);
#ifdef LITE_TEST
    assert(lite_test_copied_bytes() == copied + 5);
#endif
    assert(calls == 3 && received_size == 5 && !memcmp(received, "12345", 5));
    assert(lite_io_end(7) == 7 && calls == 3);

    reset(STD_OUTPUT_HANDLE);
    zero_at = 2;
    assert(lite_io_write(&error, &s));
    assert(!lite_io_flush(&error) && error.tag == 0 && error.value == 0);
    assert(calls == 2 && received_size == 2 && !memcmp(received, "12", 2));
    assert(lite_io_end(2) == 2 && calls == 2);

    reset(STD_OUTPUT_HANDLE);
    fail_at = 2;
    assert(lite_io_write(&error, &s) && !calls);
    assert(!lite_io_flush(&error) && error.tag == 0 && error.value == ERROR_WRITE_FAULT);
    assert(lite_io_flush(&error) && calls == 2 && received_size == 2);

    reset(STD_OUTPUT_HANDLE);
    fail_at = 1;
    lite_print(s);
    assert(!calls && lite_io_end(0) != 0 && calls == 1);

    reset(STD_ERROR_HANDLE);
    assert(lite_io_error_line(&error, &s) && calls == 3);
    assert(received_size == 6 && !memcmp(received, "12345\n", 6));
    reset(STD_ERROR_HANDLE);
    fail_at = 3;
    assert(!lite_io_error_line(&error, &s) && calls == 3 && received_size == 4);
    assert(error.tag == 1 && error.value == ERROR_WRITE_FAULT);
    assert(lite_io_end(2) == 2 && calls == 3);
    assert(s->rc == 1);
    lite_release(s);

    LiteBuilder *b = lite_builder();
    for (int i = 0; i < 5000; ++i) lite_append_char(b, 'x');
    s = lite_finish(b);
    reset(STD_OUTPUT_HANDLE);
    fail_at = 2;
    assert(!lite_io_write(&error, &s) && calls == 2 && received_size == 2);
    assert(error.tag == 0 && error.value == ERROR_WRITE_FAULT);
    assert(lite_io_end(2) == 2 && calls == 2);
    lite_release(s);
}

static void consoles(void) {
    reset(STD_OUTPUT_HANDLE);
    console = TRUE;
    LiteIoError error;
    LiteBuilder *b = lite_builder();
    for (int i = 0; i < 1023; ++i) lite_append_char(b, 'A');
    lite_append_char(b, 0x1f4a1);
    lite_append_char(b, 0);
    LiteString *s = lite_finish(b);
    assert(lite_io_write(&error, &s) && lite_io_flush(&error));
    assert(received_size == 1026 * 2);
    assert(!memcmp(received + 1023 * 2, "\x3d\xd8\xa1\xdc\0\0", 6));
    reset(STD_OUTPUT_HANDLE);
    console = TRUE;
    zero_at = 1;
    assert(!lite_io_write(&error, &s) && calls == 1 && !received_size);
    assert(!error.tag && !error.value);
    reset(STD_ERROR_HANDLE);
    console = TRUE;
    fail_at = 1;
    assert(!lite_io_error_line(&error, &s) && calls == 1 && !received_size);
    assert(error.tag == 1 && error.value == ERROR_WRITE_FAULT);
    lite_release(s);
}

int main(void) {
    reads();
    writes();
    consoles();
#ifdef LITE_TEST
    lite_report();
#endif
    return 0;
}
