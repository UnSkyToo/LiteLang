#include "../lite.h"

#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <assert.h>
#include <string.h>

static HANDLE pipe_input(const char *data, DWORD size) {
    HANDLE input, writer;
    DWORD written;
    assert(CreatePipe(&input, &writer, NULL, 4096));
    assert(SetStdHandle(STD_INPUT_HANDLE, input));
    if (size) assert(WriteFile(writer, data, size, &written, NULL) && written == size);
    assert(CloseHandle(writer));
    return input;
}

static void invalid(const char *data, DWORD size, int32_t start, int32_t end) {
    HANDLE input = pipe_input(data, size);
    LiteString *s = NULL;
    LiteIoError error;
    assert(!lite_io_read(&s, &error) && !s);
    assert(!error.tag && !error.padding && error.value == start && error.end == end);
    assert(CloseHandle(input));
    input = pipe_input(data, size);
    LiteInputError full;
    assert(!lite_io_read_full(&s, &full) && !s);
    assert(full.base.value == start && full.base.end == end && full.input_length == (int32_t)size);
    assert(CloseHandle(input));
}

static void redirected(void) {
    LiteString *s;
    LiteIoError error = {-1, 0, 0, 0};
    HANDLE input = pipe_input(NULL, 0);
    assert(lite_io_read(&s, &error) && error.tag == -1);
    assert(s->rc == 1 && s->len == 0);
    lite_release(s);
    assert(CloseHandle(input));

    /* No BOM stripping, CRLF translation, NUL truncation or DOS EOF. */
    static const char data[] = "\xef\xbb\xbf\r\n中\0\x1aZ";
    input = pipe_input(data, sizeof(data) - 1);
    assert(lite_io_read(&s, &error));
    assert(s->len == sizeof(data) - 1 && !memcmp(s->data, data, s->len));
    assert(lite_io_write(&error, &s));
    assert(lite_io_error_line(&error, &s));
    lite_release(s);
    assert(lite_io_flush(&error));
    assert(CloseHandle(input));

    invalid("a\x80", 2, 1, 2);
    invalid("\xc0\x80", 2, 0, 1);
    invalid("\xe0\x9f\x80", 3, 0, 1);
    invalid("\xed\xa0\x80", 3, 0, 1);
    invalid("\xf0\x80\x80\x80", 4, 0, 1);
    invalid("\xf4\x90\x80\x80", 4, 0, 1);
    invalid("\xf5\x80\x80\x80", 4, 0, 1);
    invalid("\xef\xbb\xbf中\xf0\x90\x80", 9, 6, 9);
    invalid("a\xe4\xb8!", 4, 1, 3);
    invalid("a\xf0\x90\x80!", 5, 1, 4);
    invalid("a\xc2", 2, 1, 2);
}

static void limits(void) {
    const DWORD limit = 67108864;
    WCHAR path[MAX_PATH];
    assert(GetTempFileNameW(L".", L"lio", 0, path));
    HANDLE file = CreateFileW(path, GENERIC_READ | GENERIC_WRITE, 0, NULL, OPEN_EXISTING,
                              FILE_ATTRIBUTE_TEMPORARY | FILE_FLAG_DELETE_ON_CLOSE, NULL);
    assert(file != INVALID_HANDLE_VALUE && SetStdHandle(STD_INPUT_HANDLE, file));
    static unsigned char spaces[65536];
    memset(spaces, ' ', sizeof(spaces));
    DWORD written;
    for (DWORD i = 0; i < limit; i += sizeof(spaces)) {
        assert(WriteFile(file, spaces, sizeof(spaces), &written, NULL));
        assert(written == sizeof(spaces));
    }
    assert(SetFilePointer(file, 0, NULL, FILE_BEGIN) == 0);
    LiteString *s = NULL;
    LiteIoError error;
    assert(lite_io_read(&s, &error) && s->len == limit);
    assert(s->data[0] == ' ' && s->data[limit - 1] == ' ');
    lite_release(s);
    s = NULL;
    assert(WriteFile(file, " ", 1, &written, NULL) && written == 1);
    assert(SetFilePointer(file, 0, NULL, FILE_BEGIN) == 0);
    assert(!lite_io_read(&s, &error) && !s);
    assert(error.tag == 2 && error.value == 67108864 && !error.end);
    /* Even a bad first byte must not mask TooLarge. */
    assert(SetFilePointer(file, 0, NULL, FILE_BEGIN) == 0);
    assert(WriteFile(file, "\xff", 1, &written, NULL) && written == 1);
    assert(SetFilePointer(file, 0, NULL, FILE_BEGIN) == 0);
    assert(!lite_io_read(&s, &error) && !s);
    assert(error.tag == 2 && error.value == 67108864 && !error.end);
    assert(CloseHandle(file));
}

static int closed_pipe(const char *mode, int size) {
    HANDLE reader, writer;
    assert(CreatePipe(&reader, &writer, NULL, 4096) && CloseHandle(reader));
    int is_error = !strcmp(mode, "stderr");
    DWORD stream = is_error ? STD_ERROR_HANDLE : STD_OUTPUT_HANDLE;
    HANDLE original = GetStdHandle(stream);
    assert(SetStdHandle(stream, writer));
    LiteBuilder *b = lite_builder();
    for (int i = 0; i < size; ++i) lite_append_char(b, 'x');
    LiteString *s = lite_finish(b);
    LiteIoError error;
    if (!strcmp(mode, "print")) {
        lite_print(s);
        lite_release(s);
        int code = lite_io_end(0);
        assert(SetStdHandle(stream, original) && CloseHandle(writer));
        return code;
    }
    if (is_error) {
        assert(!lite_io_error_line(&error, &s));
    } else {
        assert(!strcmp(mode, "stdout"));
        static const struct { uint64_t rc, len; unsigned char data[1]; } lf = {0, 1, {'\n'}};
        LiteString *newline = (LiteString *)&lf;
        int success = lite_io_write(&error, &s) && lite_io_write(&error, &newline);
        if (size == 1) assert(success);
        assert(!success || !lite_io_flush(&error));
    }
    assert(error.tag == is_error);
    assert(error.value == ERROR_BROKEN_PIPE || error.value == ERROR_NO_DATA);
    lite_release(s);
    assert(SetStdHandle(stream, original) && CloseHandle(writer));
    return lite_io_end(2);
}

int main(int argc, char **argv) {
    if (argc == 3) return closed_pipe(argv[1], !strcmp(argv[2], "short") ? 1 : 16384);
    HANDLE original = GetStdHandle(STD_INPUT_HANDLE);
    redirected();
    limits();
    assert(SetStdHandle(STD_INPUT_HANDLE, original));
#ifdef LITE_TEST
    lite_report();
#endif
    return lite_io_end(0);
}
