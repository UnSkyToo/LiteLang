/* Observation only. Retain the exact frozen runtime operations. */
#define lite_release original_release
#define lite_retain original_retain
#define lite_report original_report
#include "core.c"
#undef lite_report
#undef lite_retain
#undef lite_release

static uint64_t literal_release;
static uint64_t other_literal;
static uint64_t counted_release;
static uint64_t counted_retain;
static uint64_t null_release;
static uint64_t word_retain;

static int is_word(const LiteString *s) {
    return s && !s->rc && s->len == 3 && memcmp(s->data, "let", 3) == 0;
}

void lite_release(LiteString *s) {
    if (!s) ++null_release;
    else if (s->rc) ++counted_release;
    else if (is_word(s)) ++literal_release;
    else ++other_literal;
    original_release(s);
}

void lite_retain(LiteString *s) {
    if (s && s->rc) ++counted_retain;
    if (is_word(s)) ++word_retain;
    original_retain(s);
}

void lite_report(void) {
    fprintf(stderr, "let_release=%llu let_retain=%llu other_literal=%llu null=%llu dec=%llu inc=%llu alloc=%llu copied=%llu\n",
            literal_release, word_retain, other_literal, null_release, counted_release,
            counted_retain, lite_test_allocations(), lite_test_copied_bytes());
    original_report();
}
