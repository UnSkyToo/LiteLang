#include "../lite.h"

#include <assert.h>
#include <stdlib.h>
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

static const struct {
    uint64_t rc, len;
    unsigned char data[9];
} sample = {0, 9, {'A', 0xe4, 0xb8, 0xad, 0xf0, 0x9f, 0x92, 0xa1, 'Z'}};

static int is_keyword(const LiteView *v) {
    static const struct {
        uint64_t rc, len;
        unsigned char data[3];
    } keyword = {0, 3, {'l', 'e', 't'}};
    return lite_view_equal(v, (const LiteString *)&keyword);
}

static void views(void) {
    LiteString *s = (LiteString *)&sample;
    for (int i = -1; i <= 10; ++i)
        assert(lite_boundary(s, i) == (i == 0 || i == 1 || i == 4 || i == 8 || i == 9));
    LiteView v;
    lite_view(&v, s);
    assert(lite_view_equal(&v, s));
    assert(lite_byte_at(&v, 2, 1, 1) == 184);
    assert(lite_char_at(&v, 4, 1, 1) == 0x1f4a1);
    lite_view_range(&v, s, 1, 4, 1, 1);
    assert(lite_char_at(&v, 0, 1, 1) == 0x4e2d);
    assert(!lite_view_equal(&v, s));

    LiteBuilder *builder = lite_builder();
    lite_append(builder, s);
    for (int i = 0; i < 2; ++i) {
        lite_append_char(builder, 'l');
        lite_append_char(builder, 'e');
        lite_append_char(builder, i ? 'T' : 't');
    }
    lite_append_char(builder, 0);
    lite_append_char(builder, 'Z');
    LiteString *source = lite_finish(builder);
#ifdef LITE_TEST
    uint64_t calls = lite_test_allocations(), copied = lite_test_copied_bytes();
#endif
    for (int i = 0; i < 10000; ++i) {
        int start = i % 2 ? 12 : 9;
        lite_view_range(&v, source, start, start + 3, 1, 1);
        LiteView alias = v;
        assert(alias.data == source->data + start && alias.len == 3);
        assert(is_keyword(&alias) == (i % 2 == 0));
        assert(source->rc == 1);
    }
    lite_view_range(&v, source, 14, 17, 1, 1);
    assert(!lite_char_at(&v, 1, 1, 1));
#ifdef LITE_TEST
    assert(lite_test_allocations() == calls && lite_test_copied_bytes() == copied);
#endif
    LiteString *owned = lite_owned(&v);
#ifdef LITE_TEST
    assert(lite_test_allocations() == calls + 1 && lite_test_copied_bytes() == copied + 3);
#endif
    lite_release(source);
    assert(owned->rc == 1 && owned->len == 3 && !memcmp(owned->data, "T\0Z", 3));
    lite_release(owned);
}

static void scalars(void) {
    unsigned char bytes[256];
    LiteView raw = {bytes, sizeof(bytes)};
    for (int i = 0; i < 256; ++i) {
        bytes[i] = (unsigned char)i;
        assert(lite_byte_at(&raw, i, 1, 1) == i);
    }
    LiteBuilder *b = lite_builder();
    for (int ch = 0; ch <= 0x10ffff; ++ch) {
        if (ch >= 0xd800 && ch <= 0xdfff) continue;
        lite_append_char(b, ch);
    }
    LiteString *all = lite_finish(b);
    LiteView v;
    lite_view(&v, all);
    int pos = 0;
    for (int ch = 0; ch <= 0x10ffff; ++ch) {
        if (ch >= 0xd800 && ch <= 0xdfff) continue;
        int width = 1 + (ch >= 128) + (ch >= 2048) + (ch >= 65536);
        assert(lite_utf8_length(ch) == width);
        assert(lite_boundary(all, pos) && lite_char_at(&v, pos, 1, 1) == ch);
        pos += width;
    }
    assert(lite_bytes(all) == pos && lite_runes(all) == 0x110000 - 0x800);
    assert(!memcmp(all->data + pos - 4, "\xf4\x8f\xbf\xbf", 4));
    lite_release(all);
}

int main(int argc, char **argv) {
    LiteView view;
    if (argc == 3) {
        int start = atoi(argv[1]), end = atoi(argv[2]);
        lite_view_range(&view, (const LiteString *)&sample, start, end, 5, 9);
        assert(view.data == sample.data + start && view.len == (uint64_t)(end - start));
        LiteString *owned = lite_owned(&view);
        assert(lite_view_equal(&view, owned));
        lite_release(owned);
        return 0;
    }
    if (argc == 2) {
        lite_view(&view, (const LiteString *)&sample);
        if (!strcmp(argv[1], "negative")) lite_byte_at(&view, -1, 4, 7);
        if (!strcmp(argv[1], "eof")) lite_char_at(&view, 9, 4, 7);
        if (!strcmp(argv[1], "inside")) lite_char_at(&view, 2, 4, 7);
        if (!strcmp(argv[1], "surrogate")) lite_utf8_length(0xd800);
        if (!strcmp(argv[1], "too_high")) lite_utf8_length(0x110000);
        LiteString limit = {0, INT32_MAX};
        if (!strcmp(argv[1], "length")) lite_concat(&limit, (LiteString *)&literal);
        if (!strcmp(argv[1], "overflow")) lite_panic(12, 7, 1);
        if (!strcmp(argv[1], "division")) lite_panic(23, 14, 2);
        if (!strcmp(argv[1], "print_panic")) {
            lite_print((LiteString *)&sample);
            lite_panic(23, 14, 2);
        }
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
    views();
    scalars();
#ifdef LITE_TEST
    lite_report();
#endif
    return lite_io_end(0);
}
