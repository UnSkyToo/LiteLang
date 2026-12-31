#include "../../../runtime/write.h"
#include <assert.h>
#include <bcrypt.h>
#include <stdio.h>
#include <string.h>

static int inject;
static NTSTATUS seed(BCRYPT_ALG_HANDLE alg, PUCHAR bytes, ULONG n, ULONG flags) {
    if (inject) {
        memset(bytes, 0, n);
        return (NTSTATUS)0xc0000001;
    }
    return BCryptGenRandom(alg, bytes, n, flags);
}

static void clock_value(FILETIME *out) {
    if (!inject) { GetSystemTimePreciseAsFileTime(out); return; }
    uint64_t value = inject == 1 ? UINT64_C(116444735999999999) : UINT64_MAX;
    memcpy(out, &value, sizeof(value));
}

#define BCryptGenRandom seed
#define GetSystemTimePreciseAsFileTime clock_value
#include "../../../runtime/measure.c"

int main(void) {
    LiteEnvError error = {-1};
    int64_t ticks = 0, frequency = 0, utc = 0;
    LARGE_INTEGER before = {0}, after = {0}, actual = {0};
    assert(QueryPerformanceFrequency(&actual) && QueryPerformanceCounter(&before));
    assert(lite_time_counter(&ticks, &error) && lite_time_frequency(&frequency, &error));
    assert(QueryPerformanceCounter(&after) && ticks >= before.QuadPart && ticks <= after.QuadPart);
    assert(frequency == actual.QuadPart && lite_time_utc(&utc, &error));
    assert(utc > INT64_C(1600000000000000000) && utc % 100 == 0);
    uint64_t peak = 0, value = 0;
    assert(lite_bench_peak(&peak, &error) && peak > 0);
    assert(lite_random_seed(&value, &error) && error.tag == -1);
    inject = 1;
    value = 123;
    assert(!lite_random_seed(&value, &error) && error.tag == 0 && error.code && value == 123);
    assert(lite_time_utc(&utc, &error) && utc == -100);
    inject = 2;
    assert(!lite_time_utc(&utc, &error) && error.code == ERROR_ARITHMETIC_OVERFLOW && utc == -100);

    LiteString *hex;
    LiteFsError failure;
    const char *expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    assert(lite_fs_bytes_digest(&hex, &failure, &(LiteListView){"abc", 3}));
    assert(hex->len == 64 && !memcmp(hex->data, expected, 64));
    lite_release(hex);
    puts("qpc frequency utc pre-epoch overflow peak seed failure digest");
#ifdef LITE_TEST
    lite_report();
#endif
    return 0;
}
