#include "lite.h"
#include <string.h>

/* Private LLVM ABI. A negative width denotes a signed destination. Inputs
 * are borrowed, and only the selected result or NumericError is written. */
int32_t lite_parse_integer(void *out, int32_t *error, const LiteString *text, int32_t width) {
    uint64_t limit;
    uint64_t i = 0, magnitude = 0;
    int overflow = 0;
    const int negative = width < 0 && text->len && text->data[0] == '-';
    switch (width) {
        case 8: limit = UINT8_MAX; break;
        case 32: limit = UINT32_MAX; break;
        case 64: limit = UINT64_MAX; break;
        case -32: limit = (uint64_t)INT32_MAX + negative; break;
        case -64: limit = (uint64_t)INT64_MAX + negative; break;
        default: goto invalid;
    }
    if (negative) ++i;
    if (i == text->len) goto invalid;
    for (; i < text->len; ++i) {
        const unsigned c = text->data[i];
        if (c < '0' || c > '9') goto invalid;
        /* Keep validating the tail after overflow so syntax has priority. */
        const unsigned digit = c - '0';
        if (magnitude > (limit - digit) / 10) overflow = 1;
        else if (!overflow) magnitude = magnitude * 10 + digit;
    }
    if (overflow) {
        *error = 1;
        return 0;
    }
    /* Unsigned negation also represents INT64_MIN without signed overflow.
     * The target ABI is little-endian Win64. */
    const uint64_t bits = negative ? UINT64_C(0) - magnitude : magnitude;
    memcpy(out, &bits, width == 8 ? 1 : (width == 32 || width == -32) ? 4 : 8);
    return 1;

invalid:
    *error = 0;
    return 0;
}

/* The emitter extends to 64 bits according to the source type. The only
 * allocation is the returned owned string, including for UINT64_MAX. */
LiteString *lite_format_integer(uint64_t bits, int32_t is_signed) {
    unsigned char digits[20];
    unsigned i = sizeof digits;
    const int negative = is_signed && (bits >> 63);
    uint64_t n = negative ? UINT64_C(0) - bits : bits;
    do {
        digits[--i] = (unsigned char)('0' + n % 10);
        n /= 10;
    } while (n);
    if (negative) digits[--i] = '-';
    const LiteView view = {digits + i, sizeof digits - i};
    return lite_owned(&view);
}
