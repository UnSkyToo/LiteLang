/* Relink the compiler's unchanged program.obj and core.obj with its own
 * list.c. Interpose only the Count reads in lists.lite. View.Count is an
 * inline length read, and the final one-element check is outside Measure. */
#define lite_list_count original_count
#include "list.c"
#undef lite_list_count
#include <windows.h>

enum { SNAPSHOT, MOVE, VIEW, PASS, WALK, SAVE, EMPTY, PHASES };
static int phase, running, rounds;
static const void *source, *snapshot;
static LARGE_INTEGER start;
static int64_t elapsed[PHASES];

#ifdef LITE_TEST
static uint64_t before[5], totals[PHASES][5];

static void counters(uint64_t *out) {
    out[0] = lite_test_allocations();
    out[1] = lite_test_copied_bytes();
    out[2] = lite_test_list_copies();
    out[3] = lite_test_list_retains();
    out[4] = lite_test_list_releases();
}
#endif

static void report_cost(void) {
    LARGE_INTEGER hz;
    QueryPerformanceFrequency(&hz);
    if (running || phase || !rounds) return;
    printf("{\"rounds\":%d,\"hz\":%lld,\"ticks\":[", rounds, hz.QuadPart);
    for (int i = 0; i < PHASES; ++i)
        printf("%s%lld", i ? "," : "", elapsed[i]);
    printf("]");
#ifdef LITE_TEST
    printf(",\"counters\":[");
    for (int i = 0; i < PHASES; ++i) {
        uint64_t *t = totals[i];
        printf("%s[%llu,%llu,%llu,%llu,%llu]", i ? "," : "", t[0], t[1], t[2], t[3], t[4]);
    }
    printf("]");
#endif
    printf("}\n");
}

int32_t lite_list_count(const LiteList *list) {
    LARGE_INTEGER end;
    QueryPerformanceCounter(&end);
    int32_t count = original_count(list);
    if (!running && count == 1) return count;
    LiteListView v;
    lite_list_view(&v, list);
    if (count != 64 || !v.data) fail("unexpected measurement boundary");
    if (!running && phase == SNAPSHOT) {
        if (!rounds && atexit(report_cost)) fail("cannot register cost report");
        source = v.data;
    } else if (phase == SNAPSHOT) {
        if (v.data == source) fail("ToList aliased the source");
        snapshot = v.data;
    } else if (phase == MOVE) {
        if (v.data != source) fail(running ? "From replaced storage" : "Clear/refill replaced storage");
    } else if (v.data != snapshot) {
        fail("unexpected snapshot storage");
    }
    if (!running) {
        running = 1;
#ifdef LITE_TEST
        counters(before);
#endif
        QueryPerformanceCounter(&start);
    } else {
        elapsed[phase] += end.QuadPart - start.QuadPart;
#ifdef LITE_TEST
        uint64_t after[5];
        counters(after);
        for (int i = 0; i < 5; ++i) totals[phase][i] += after[i] - before[i];
#endif
        running = 0;
        if (++phase == PHASES) {
            phase = 0;
            ++rounds;
        }
    }
    return count;
}
