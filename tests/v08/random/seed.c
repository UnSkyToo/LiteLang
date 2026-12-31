/* Independent Windows bridge probe. Only this translation unit injects faults. */
#include "../../../runtime/platform.h"
#include <assert.h>
#include <bcrypt.h>
#include <string.h>

static int calls;

static NTSTATUS seed_probe(BCRYPT_ALG_HANDLE handle, PUCHAR bytes, ULONG count, ULONG flags) {
    assert(!handle && count == 8 && flags == BCRYPT_USE_SYSTEM_PREFERRED_RNG);
    ++calls;
    memset(bytes, calls == 1 ? 0 : 0xff, count);
    /* Deliberately write the temporary output even on access denied. */
    return calls == 3 ? (NTSTATUS)0xc0000022 : 0;
}

#define BCryptGenRandom seed_probe
#include "../../../runtime/measure.c"
#undef BCryptGenRandom

int main(void) {
    uint64_t value = 42;
    LiteEnvError error = { -1, 0, -1, 0 };
    assert(lite_random_seed(&value, &error) == 1 && value == 0);
    assert(lite_random_seed(&value, &error) == 1 && value == UINT64_MAX);
    assert(error.tag == -1 && error.code == -1);
    value = 42;
    assert(lite_random_seed(&value, &error) == 0 && value == 42);
    assert(error.tag == 0 && error.code == ERROR_ACCESS_DENIED && calls == 3);
    return 0;
}
