#include "platform.h"
#include <bcrypt.h>
#include <psapi.h>
#include <winternl.h>

#pragma comment(lib, "bcrypt.lib")
#pragma comment(lib, "ntdll.lib")

// Each private error enum has exactly one System(int) payload.
static int32_t system_failure(LiteEnvError *error, DWORD code) {
    *error = (LiteEnvError){0, 0, (int32_t)(code ? code : ERROR_GEN_FAILURE), 0};
    return 0;
}

int32_t lite_time_counter(int64_t *out, LiteEnvError *error) {
    LARGE_INTEGER value;
    if (!QueryPerformanceCounter(&value)) return system_failure(error, GetLastError());
    *out = value.QuadPart;
    return 1;
}

int32_t lite_time_frequency(int64_t *out, LiteEnvError *error) {
    LARGE_INTEGER value;
    if (!QueryPerformanceFrequency(&value)) return system_failure(error, GetLastError());
    if (value.QuadPart <= 0) return system_failure(error, ERROR_INVALID_DATA);
    *out = value.QuadPart;
    return 1;
}

int32_t lite_time_utc(int64_t *out, LiteEnvError *error) {
    FILETIME ft;
    GetSystemTimePreciseAsFileTime(&ft);
    const uint64_t epoch = UINT64_C(116444736000000000);
    uint64_t ticks = ((uint64_t)ft.dwHighDateTime << 32) | ft.dwLowDateTime;
    uint64_t delta = ticks < epoch ? epoch - ticks : ticks - epoch;
    if (delta > INT64_MAX / 100) return system_failure(error, ERROR_ARITHMETIC_OVERFLOW);
    *out = (int64_t)delta * (ticks < epoch ? -100 : 100);
    return 1;
}

int32_t lite_random_seed(uint64_t *out, LiteEnvError *error) {
    uint64_t value;
    NTSTATUS status = BCryptGenRandom(NULL, (PUCHAR)&value, sizeof(value), BCRYPT_USE_SYSTEM_PREFERRED_RNG);
    if (status < 0) return system_failure(error, RtlNtStatusToDosError(status));
    *out = value;
    return 1;
}

int32_t lite_bench_peak(uint64_t *out, LiteEnvError *error) {
    PROCESS_MEMORY_COUNTERS counters;
    if (!K32GetProcessMemoryInfo(GetCurrentProcess(), &counters, sizeof(counters)))
        return system_failure(error, GetLastError());
    *out = counters.PeakWorkingSetSize;
    return 1;
}
