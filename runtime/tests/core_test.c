#include "../lite.h"

#include <assert.h>
#include <string.h>

/* Match the emitter's read-only, unterminated literal layout. */
static const struct {
    uint64_t rc, len;
    unsigned char data[15];
} literal = {0, 15, { /* A中👩‍💻 */
    'A', 0xe4, 0xb8, 0xad, 0xf0, 0x9f, 0x91, 0xa9,
    0xe2, 0x80, 0x8d, 0xf0, 0x9f, 0x92, 0xbb
}};

static void check_owned(LiteString *s, const char *expected) {
    assert(s->len == strlen(expected));
    assert(!memcmp(s->data, expected, s->len));
    lite_release(s);
}

static void strings(void) {
    LiteString *text = (LiteString *)&literal;
    lite_retain(text);
    lite_release(text);
    assert(text->rc == 0);
    assert(lite_bytes(text) == 15 && lite_runes(text) == 5);

    LiteString *empty = lite_finish(lite_builder());
    assert(!lite_bytes(empty) && !lite_runes(empty));
    LiteString *copy = lite_concat(empty, text);
    assert(lite_equal(copy, text) && !lite_equal(copy, empty));
    lite_retain(copy);
    lite_release(copy);
    assert(lite_equal(copy, text));

    static const struct {
        uint64_t rc, len;
        unsigned char data[3];
    } first = {0, 3, {'\0', '\n', 'A'}}, second = {0, 3, {'\0', '\n', 'a'}};
    assert(!lite_equal((LiteString *)&first, (LiteString *)&second));
    LiteString *line = lite_concat(copy, (LiteString *)&first);
    lite_release(copy);
    assert(lite_runes(line) == 8);
    lite_print(line);

    LiteBuilder *b = lite_builder();
    lite_append(b, empty);
    lite_release(empty);
    for (int i = 0; i < 1000; ++i) lite_append(b, line);
    LiteString *result = lite_finish(b);
    assert(lite_bytes(result) == 18000 && lite_runes(result) == 8000);
    for (uint64_t i = 0; i < result->len; i += line->len)
        assert(!memcmp(result->data + i, line->data, line->len));
    lite_release(result);
    lite_release(line);

    b = lite_builder();
    lite_append(b, text);
    lite_drop(b);
    lite_drop(NULL);
    lite_retain(NULL);
    lite_release(NULL);
    check_owned(lite_int(INT32_MIN), "-2147483648");
    check_owned(lite_int(INT32_MAX), "2147483647");
    check_owned(lite_int(0), "0");
    check_owned(lite_bool(0), "false");
    check_owned(lite_bool(1), "true");
}

int main(int argc, char **argv) {
    if (argc == 2) {
        LiteString limit = {0, INT32_MAX};
        if (!strcmp(argv[1], "length")) lite_concat(&limit, (LiteString *)&literal);
        if (!strcmp(argv[1], "overflow")) lite_panic(12, 7, 1);
        if (!strcmp(argv[1], "division")) lite_panic(23, 14, 2);
        return 2;
    }
#ifdef LITE_TEST
    void *p = lite_alloc(1);
    p = lite_resize(p, 128);
    lite_report();
    lite_free(p);
    lite_free(NULL);
    lite_report();
#endif
    strings();
#ifdef LITE_TEST
    lite_report();
#endif
    return 0;
}
