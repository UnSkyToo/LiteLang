/* X07 feasibility only. No public LiteLang u16/f64 or floating Key. */
#include <assert.h>
#include <float.h>
#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

extern double sample(uint16_t, double, int64_t, double, double);
extern double from_unsigned(uint64_t);
extern double negative_zero(void);
extern double tiny(void);
extern uint16_t read_word(const unsigned char *);

static void roundtrip(double x) {
    char text[48], *end;
    int n = snprintf(text, sizeof text, "%.17g", x);
    assert(n > 0 && n < (int)sizeof text);
    double y = strtod(text, &end);
    assert(!*end && memcmp(&x, &y, sizeof x) == 0);
}

int main(void) {
    unsigned char raw[] = {0, 0xfe, 0xff};
    assert(read_word(raw+1) == 65534);
    assert(sample(65535, 0.5, -65536, 2.0, 8.25) == 5.75);
    assert(isnan(sample(1, NAN, 1, 0.0, 0.0)));
    assert(isinf(sample(1, INFINITY, 1, 0.0, 0.0)));
    assert(signbit(negative_zero()) && !signbit(0.0));
    assert(tiny() > 0 && tiny() < DBL_MIN);
    roundtrip(negative_zero());
    roundtrip(0.0);
    roundtrip(tiny());
    roundtrip(DBL_MAX);
    roundtrip(0.1);
    assert(from_unsigned(UINT64_C(9007199254740992)) == 9007199254740992.0);
    assert(from_unsigned(UINT64_C(9007199254740993)) == 9007199254740992.0);
    assert(from_unsigned(UINT64_MAX) == 18446744073709551616.0);
    return 0;
}
