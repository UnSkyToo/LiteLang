/* Independent Win64 caller for the generated ABI and private decimal helpers. */
#include "lite.h"
#include <assert.h>
#include <stddef.h>
#include <stdio.h>
#include <string.h>

typedef struct { uint8_t flag; int64_t n; uint32_t word; uint64_t wide; int32_t count; } Row;
typedef struct { int32_t tag; Row data; } Packet;
_Static_assert(offsetof(Row, n) == 8 && offsetof(Row, word) == 16 &&
               offsetof(Row, wide) == 24 && offsetof(Row, count) == 32, "Win64 Row");
_Static_assert(offsetof(Packet, data) == 8 && sizeof(Packet) == 48, "Win64 Packet");
extern void bridge(Packet *, int32_t, uint32_t, int64_t, uint64_t, uint8_t, int32_t);
extern int32_t lite_parse_integer(void *, int32_t *, const LiteString *, int32_t);
extern LiteString *lite_format_integer(uint64_t, int32_t);

static void row_test(int32_t count, uint32_t word, int64_t n, uint64_t wide, uint8_t flag, int32_t delta) {
    struct { uint64_t guard; Packet packet; uint64_t tail; } box;
    memset(&box, 0xa5, sizeof box);
    bridge(&box.packet, count, word, n, wide, flag, delta);
    assert(box.guard == UINT64_C(0xa5a5a5a5a5a5a5a5) && box.tail == box.guard);
    const Row *r = &box.packet.data;
    assert(box.packet.tag == 1 && r->flag == flag && r->n == n + count);
    assert(r->word == word / 2 && r->wide == (wide ^ word) && r->count == count + delta);
}

static void parse(const char *text, size_t len, int width, int expected_error, uint64_t value) {
    const LiteView bytes = {(const unsigned char *)text, len};
    LiteString *s = lite_owned(&bytes);
    int32_t error = 27;
    uint64_t out[2] = {UINT64_MAX, UINT64_MAX};
    const int32_t ok = lite_parse_integer(out, &error, s, width);
    assert(ok == (expected_error < 0) && out[1] == UINT64_MAX);
    if (ok) {
        uint64_t mask = width == 8 ? UINT8_MAX : width == 32 || width == -32 ? UINT32_MAX : UINT64_MAX;
        assert(out[0] == (value | ~mask) && error == 27);
    } else {
        assert(error == expected_error && out[0] == UINT64_MAX);
    }
    lite_release(s);
}

#define PARSE(s, w, e, v) parse(s, sizeof(s)-1, w, e, v)
static void roundtrip(uint64_t n, int sign) {
    char expected[32];
    int count = sign ? snprintf(expected, sizeof expected, "%lld", (int64_t)n) :
                       snprintf(expected, sizeof expected, "%llu", n);
    LiteString *s = lite_format_integer(n, sign);
    assert(count >= 1 && s->len == (uint64_t)count && !memcmp(s->data, expected, s->len));
    parse(expected, s->len, sign ? -64 : 64, -1, n);
    lite_release(s);
}

static uint32_t advance(uint64_t *state) {
    uint64_t old = *state;
    *state = old * UINT64_C(6364136223846793005) + 109;
    uint32_t bits = (uint32_t)(((old >> 18) ^ old) >> 27);
    unsigned rot = (unsigned)(old >> 59);
    return (bits >> rot) | (bits << ((32 - rot) % 32));
}

int main(void) {
    row_test(-3, UINT32_MAX, INT64_MAX, UINT64_MAX, 255, 10);
    row_test(32767, 0x80000003u, INT64_MIN, UINT64_C(0xdeadbeef01020304), 128, -65536);
    PARSE("", 64, 0, 0);
    PARSE("-", -64, 0, 0);
    PARSE("-0", -32, -1, 0);
    PARSE("-0", 64, 0, 0);
    PARSE("1\0", -64, 0, 0);
    PARSE("+1", 8, 0, 0);
    PARSE(" 1", 32, 0, 0);
    PARSE("1 ", -32, 0, 0);
    PARSE("000255", 8, -1, 255);
    PARSE("256", 8, 1, 0);
    PARSE("256x", 8, 0, 0);
    PARSE("4294967295", 32, -1, UINT32_MAX);
    PARSE("4294967296", 32, 1, 0);
    PARSE("-2147483648", -32, -1, UINT32_C(2147483648));
    PARSE("-2147483649", -32, 1, 0);
    PARSE("2147483648", -32, 1, 0);
    PARSE("9223372036854775808", -64, 1, 0);
    PARSE("-9223372036854775809", -64, 1, 0);
    PARSE("18446744073709551616", 64, 1, 0);
    PARSE("18446744073709551616999999!", 64, 0, 0);
    roundtrip(INT64_MAX, 1);
    roundtrip(UINT64_C(1) << 63, 1);
    roundtrip(UINT64_MAX, 0);
    roundtrip(0, 0);
    const uint32_t words[] = {0xa15c02b7u, 0x7b47f409u, 0xba1d3330u, 0x83d2f293u, 0xbfa4784bu, 0xcbed606eu};
    uint64_t state = 0;
    advance(&state);
    state += 42;
    advance(&state);
    for (unsigned i = 0; i < 6; ++i) assert(advance(&state) == words[i]);
    for (unsigned i = 0; i < 4096; ++i) {
        advance(&state);
        roundtrip(state, 0);
        roundtrip(state, 1);
    }
    return 0;
}
