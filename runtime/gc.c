#include "lite.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* Handles point immediately past this header. The work list borrows a
 * separate link so tracing deep graphs needs neither recursion nor malloc. */
typedef struct Block {
    struct Block *next;
    const LiteLayout *layout;
    struct Block *pending;
    int marked;
} Block;

static LiteRoot *roots;
static Block *blocks;

#ifndef LITE_TEST
#define MIN_THRESHOLD (64 * 1024)
static uint64_t heap_bytes;
static uint64_t threshold = MIN_THRESHOLD;
#endif

void lite_gc_push(LiteRoot *root, void **slot) {
    root->prev = roots;
    root->slot = slot;
    roots = root;
}

void lite_gc_pop(LiteRoot *root) {
    if (roots != root) {
        fputs("lite: unbalanced GC roots\n", stderr);
        exit(EXIT_FAILURE);
    }
    roots = root->prev;
}

static void mark(Block **pending, void *handle) {
    if (!handle) return;
    Block *b = (Block *)handle - 1;
    if (b->marked) return;
    b->marked = 1;
    b->pending = *pending;
    *pending = b;
}

static void *field(Block *b, uint64_t offset) {
    void *value;
    memcpy(&value, (unsigned char *)(b + 1) + offset, sizeof(value));
    return value;
}

void lite_gc_collect(void) {
    Block *pending = NULL;
    for (LiteRoot *r = roots; r; r = r->prev) mark(&pending, *r->slot);
    while (pending) {
        Block *b = pending;
        pending = b->pending;
        const LiteLayout *layout = b->layout;
        for (uint64_t i = 0; i < layout->ref_count; ++i)
            mark(&pending, field(b, layout->refs[i]));
    }

    Block **link = &blocks;
    while (*link) {
        Block *b = *link;
        if (b->marked) {
            b->marked = 0;
            link = &b->next;
            continue;
        }
        const LiteLayout *layout = b->layout;
        for (uint64_t i = 0; i < layout->string_count; ++i)
            lite_release(field(b, layout->strings[i]));
        if (layout->finalize) layout->finalize(b + 1);
        *link = b->next;
#ifndef LITE_TEST
        heap_bytes -= sizeof(Block) + layout->size;
#endif
        lite_free(b);
    }
#ifndef LITE_TEST
    threshold = heap_bytes > UINT64_MAX / 2 ? UINT64_MAX : heap_bytes * 2;
    if (threshold < MIN_THRESHOLD) threshold = MIN_THRESHOLD;
#endif
}

void *lite_gc_alloc(const LiteLayout *layout) {
    if (layout->size > UINT64_MAX - sizeof(Block)) {
        fputs("lite: shared object too large\n", stderr);
        exit(EXIT_FAILURE);
    }
    uint64_t bytes = sizeof(Block) + layout->size;
#ifdef LITE_TEST
    lite_gc_collect();
#else
    if (heap_bytes >= threshold || bytes > threshold - heap_bytes) lite_gc_collect();
    heap_bytes += bytes;
#endif
    Block *b = lite_alloc(bytes);
    b->next = blocks;
    b->layout = layout;
    b->marked = 0;
    blocks = b;
    /* A subsequent allocation may trace a partially initialized object. */
    memset(b + 1, 0, layout->size);
    return b + 1;
}

uint64_t lite_gc_live(void) {
    uint64_t count = 0;
    for (Block *b = blocks; b; b = b->next) ++count;
    return count;
}

#ifdef LITE_TEST
void lite_gc_probe(void) {
    lite_gc_collect();
    fprintf(stderr, "lite:gc live=%llu\n", lite_gc_live());
}
#endif
