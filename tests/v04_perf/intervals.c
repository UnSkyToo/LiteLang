/* The compiler's program.obj is unchanged. Replace only io.obj, using the
 * compiler's own io.c and intercepting the benchmark's literal markers.
 * Keep QPC and allocation runs separate. Never instrument resolver.exe. */
#define lite_print original_print
#include "io.c"
#undef lite_print

enum { TREE, BUILD, LOOKUP, PHASES };
static int phase = -1;
static int visits[PHASES];
static const char *labels[] = { "tree", "build", "lookup" };
#ifdef LITE_TEST
static uint64_t alloc_start, copy_start, calls[PHASES], copies[PHASES];
#else
static LARGE_INTEGER start;
static int64_t ticks[PHASES];
#endif

static int marker(const LiteString *s, const char *name) {
    return s->len == strlen(name) && !memcmp(s->data, name, (size_t)s->len);
}

void lite_print(LiteString *s) {
#ifndef LITE_TEST
    LARGE_INTEGER end;
    QueryPerformanceCounter(&end);
#endif
    if (phase >= 0) {
        if (!marker(s, "end")) exit(90);
#ifdef LITE_TEST
        calls[phase] += lite_test_allocations() - alloc_start;
        copies[phase] += lite_test_copied_bytes() - copy_start;
#else
        ticks[phase] += end.QuadPart - start.QuadPart;
#endif
        ++visits[phase];
        phase = -1;
        return;
    }
    for (int i = 0; i < PHASES; ++i) {
        if (marker(s, labels[i])) {
            phase = i;
#ifdef LITE_TEST
            alloc_start = lite_test_allocations();
            copy_start = lite_test_copied_bytes();
#else
            QueryPerformanceCounter(&start);
#endif
            return;
        }
    }
    original_print(s);
#ifndef LITE_TEST
    LARGE_INTEGER hz;
    QueryPerformanceFrequency(&hz);
    fprintf(stderr, "hz %lld\n", hz.QuadPart);
#endif
    for (int i = 0; i < PHASES; ++i) {
        fprintf(stderr, "%s %d ", labels[i], visits[i]);
#ifdef LITE_TEST
        fprintf(stderr, "%llu %llu\n", calls[i], copies[i]);
#else
        fprintf(stderr, "%lld\n", ticks[i]);
#endif
    }
}
