#include "../lite.h"

#include <assert.h>
#include <string.h>

static const LiteSite site = {"lib/items.lite", 17, 9};

#ifdef LITE_TEST
static void cost(uint64_t allocations, uint64_t copies, uint64_t retains, uint64_t releases) {
    assert(lite_test_allocations() == allocations);
    assert(lite_test_list_copies() == copies);
    assert(lite_test_list_retains() == retains);
    assert(lite_test_list_releases() == releases);
}
#else
#define cost(allocations, copies, retains, releases) ((void)0)
#endif

static int32_t sum(LiteListView values) {
    int32_t result = 0;
    for (int32_t i = 0; i < (int32_t)values.count; ++i) {
        int32_t n = *(int32_t *)lite_list_at(&values, sizeof(n), i, &site);
        if (n < 0) continue;
        if (!n) break;
        result += n;
    }
    return result;
}

static void sample(void) {
    LiteList *builder = lite_list_new(4, 4, NULL, NULL);
    LiteListView all, part, saved;
    lite_list_reserve(builder, 6, &site);
    lite_list_view(&all, builder);
    const void *base = all.data;
    assert(base && !all.count);
    lite_list_reserve(builder, 3, &site);
    int32_t numbers[] = {9, 12, -1, 30, 0, 7};
    for (int i = 0; i < 6; ++i) lite_list_add(builder, &numbers[i]);
    assert(lite_list_count(builder) == 6 && lite_list_capacity(builder) == 6);
    cost(2, 0, 0, 0);

    /* Model the emitter's From(move b) and cleanup of the moved binding. */
    LiteList *list = builder;
    builder = NULL;
    lite_list_release(builder);
    lite_list_view(&all, list);
    assert(all.data == base && all.count == 6);
    cost(2, 0, 0, 0);
    lite_list_range(&part, &all, 4, 1, lite_list_offset(6, 1, &site), &site);
    assert(part.data == (const int32_t *)base + 1 && part.count == 4);
    assert(sum(part) == 42);
    cost(2, 0, 0, 0);

    LiteList *copy = lite_list_copy(&part, 4, 4, NULL, NULL);
    lite_list_view(&saved, copy);
    assert(saved.data != part.data && saved.count == 4);
    cost(4, 4, 0, 0);
    lite_list_range(&part, &part, 4, 2, 3, &site);
    assert(part.count == 1 && sum(part) == 30);
    lite_list_range(&part, &all, 4, lite_list_offset(6, 0, &site), 6, &site);
    assert(!part.count && part.data == (const int32_t *)base + 6);
    assert(lite_list_offset(6, 6, &site) == 0);
    lite_list_release(list);
    assert(sum(saved) == 42 && !memcmp(saved.data, &numbers[1], 16));
    lite_list_release(copy);
    cost(4, 4, 0, 2);
}

/* The inactive payload deliberately isn't a valid pointer. */
typedef struct {
    int32_t tag;
    union { LiteString *text; LiteList *list; uint64_t bits; } payload;
} Item;

static int kept, dropped;

static void keep(void *slot) {
    Item *item = slot;
    ++kept;
    if (item->tag == 1) lite_retain(item->payload.text);
    if (item->tag == 2) lite_list_retain(item->payload.list);
}

static void drop(void *slot) {
    Item *item = slot;
    ++dropped;
    if (item->tag == 1) lite_release(item->payload.text);
    if (item->tag == 2) lite_list_release(item->payload.list);
}

static void nested(void) {
    LiteList *inner = lite_list_new(sizeof(Item), 8, keep, drop);
    LiteList *outer = lite_list_new(sizeof(Item), 8, keep, drop);
    LiteString *text = lite_int(42);
    Item word = {1, {.text = text}};
    Item child = {2, {.list = inner}};
    Item number = {0, {.bits = UINT64_MAX}};
    lite_list_add(inner, &word);
    lite_list_reserve(outer, 3, &site);
    lite_list_add(outer, &child);
    lite_retain(text);
    lite_list_add(outer, &word);
    lite_list_add(outer, &number);
    LiteListView original, view;
    lite_list_view(&original, outer);
    assert(text->rc == 2 && !kept && !dropped);
    cost(5, 0, 0, 0);

    LiteList *copy = lite_list_copy(&original, sizeof(Item), 8, keep, drop);
    lite_list_view(&view, copy);
    assert(view.data != original.data && view.count == 3);
    assert(text->rc == 3 && kept == 3 && !dropped);
    cost(7, 3, 1, 0);
    lite_list_retain(copy);
    lite_list_release(copy);
    for (int i = 0; i < 3; ++i) {
        const Item *item = lite_list_at(&view, sizeof(Item), i, &site);
        assert((uintptr_t)item % 8 == 0 && item->tag == 2 - i);
    }
    assert(kept == 3 && !dropped);
    cost(7, 3, 2, 1);

    /* An already retained read can replace its own slot. Growth relocates
     * bytes only. Removing a value transfers the old slot's ownership. */
    lite_retain(text);
    lite_list_set(outer, 1, &word, &site);
    assert(text->rc == 3 && dropped == 1);
    lite_list_add(outer, &number);
    assert(lite_list_count(outer) == 4 && lite_list_capacity(outer) >= 4);
    Item removed;
    for (int i = 0; i < 2; ++i) {
        lite_list_remove(outer, &removed, &site);
        assert(!removed.tag && removed.payload.bits == UINT64_MAX);
    }
    lite_list_remove(outer, &removed, &site);
    assert(removed.tag == 1 && removed.payload.text == text && text->rc == 3);
    assert(kept == 3 && dropped == 1);
    cost(8, 3, 2, 1);

    lite_list_view(&original, outer);
    int32_t capacity = lite_list_capacity(outer);
    lite_list_clear(outer);
    lite_list_clear(outer);
    assert(!lite_list_count(outer) && lite_list_capacity(outer) == capacity && dropped == 2);
    lite_list_add(outer, &number);
    LiteListView reused;
    lite_list_view(&reused, outer);
    assert(reused.count == 1 && reused.data == original.data);
    lite_list_release(outer);
    assert(dropped == 3 && text->rc == 3);
    cost(8, 3, 2, 3);

    Item saved = *(Item *)lite_list_at(&view, sizeof(Item), 0, &site);
    keep(&saved);
    cost(8, 3, 3, 3);
    lite_list_release(copy);
    assert(dropped == 6 && text->rc == 2);
    lite_release(removed.payload.text);
    lite_list_view(&view, saved.payload.list);
    assert(view.count == 1 && ((const Item *)view.data)->payload.text == text);
    assert(text->rc == 1 && text->len == 2 && !memcmp(text->data, "42", 2));
    drop(&saved);
    assert(kept == 4 && dropped == 8);
    cost(8, 3, 3, 6);
#ifdef LITE_TEST
    assert(lite_test_copied_bytes() == 2);
#endif
}

static void empty(void) {
    LiteList *list = lite_list_new(1, 1, NULL, NULL);
    LiteListView view;
    lite_list_reserve(list, 0, &site);
    lite_list_view(&view, list);
    lite_list_range(&view, &view, 1, 0, lite_list_offset(0, 0, &site), &site);
    LiteList *copy = lite_list_copy(&view, 1, 1, NULL, NULL);
    assert(!view.count && !lite_list_count(copy));
    cost(2, 0, 0, 0);
    /* Empty records have distinct one-byte slots. Exercise repeated growth. */
    for (int i = 0; i < 4097; ++i) {
        unsigned char value = (unsigned char)i;
        lite_list_add(list, &value);
    }
    lite_list_view(&view, list);
    assert(view.count == 4097);
    for (int i = 0; i < 4097; ++i) {
        unsigned char *p = lite_list_at(&view, 1, i, &site);
        assert(p == (const unsigned char *)view.data + i && *p == (unsigned char)i);
    }
    lite_list_release(copy);
    lite_list_release(list);
#ifdef LITE_TEST
    assert(lite_test_allocations() <= 16);
#endif
}

static void partial(void) {
    /* A failing later element leaves only the initialized prefix to drop. */
    LiteList *list = lite_list_new(sizeof(Item), 8, keep, drop);
    lite_list_reserve(list, 128, &site);
    Item word = {1, {.text = lite_int(7)}};
    lite_list_add(list, &word);
    lite_list_release(list);
    assert(!kept && dropped == 1);
    cost(3, 0, 0, 1);
}

static void reuse(void) {
    LiteList *builder = lite_list_new(1, 1, NULL, NULL);
    unsigned char bytes[] = "ABCD";
    lite_list_add(builder, &bytes[0]);
    lite_list_add(builder, &bytes[1]);
    LiteListView source, first, second;
    lite_list_view(&source, builder);
    LiteList *snapshot = lite_list_copy(&source, 1, 1, NULL, NULL);
    lite_list_set(builder, 0, &bytes[2], &site);
    lite_list_set(builder, 1, &bytes[3], &site);
    lite_list_view(&second, builder);
    lite_list_view(&first, snapshot);
    assert(second.data == source.data && first.data != source.data);
    assert(first.count == 2 && !memcmp(first.data, "AB", 2));
    assert(second.count == 2 && !memcmp(second.data, "CD", 2));
    cost(4, 2, 0, 0);
    lite_list_release(snapshot);
    lite_list_release(builder);
}

static void keep_string(void *slot) { lite_retain(*(LiteString **)slot); }
static void drop_string(void *slot) { lite_release(*(LiteString **)slot); }

/* Compare identical read-only work over a moved buffer and a snapshot. */
static void strings(int snapshot) {
    LiteList *builder = lite_list_new(8, 8, keep_string, drop_string);
    lite_list_reserve(builder, 2, &site);
    LiteString *words[] = {lite_int(12), lite_int(34)};
    lite_list_add(builder, &words[0]);
    lite_list_add(builder, &words[1]);
    LiteListView source;
    lite_list_view(&source, builder);
    cost(4, 0, 0, 0);
    LiteList *list = builder;
    if (snapshot) list = lite_list_copy(&source, 8, 8, keep_string, drop_string);
    else builder = NULL;
    for (int n = 0; n < 100; ++n) {
        LiteListView view;
        lite_list_view(&view, list);
        lite_list_range(&view, &view, 8, 0, 2, &site);
        assert((view.data != source.data) == snapshot);
        int32_t bytes = 0;
        for (int i = 0; i < 2; ++i) {
            LiteString *s = *(LiteString **)lite_list_at(&view, 8, i, &site);
            assert(s == words[i] && s->rc == (snapshot ? 2u : 1u));
            bytes += lite_bytes(s);
        }
        assert(bytes == 4);
    }
    cost(snapshot ? 6 : 4, snapshot ? 2 : 0, 0, 0);
    lite_list_release(builder);
    assert(words[0]->rc == 1 && words[1]->rc == 1);
    lite_list_release(list);
    cost(snapshot ? 6 : 4, snapshot ? 2 : 0, 0, snapshot ? 2 : 1);
}

static void invalid(const char *arg) {
    if (!strcmp(arg, "zero")) lite_list_new(0, 1, NULL, NULL);
    if (!strcmp(arg, "alignment")) lite_list_new(6, 3, NULL, NULL);
    if (!strcmp(arg, "stride")) lite_list_new(5, 4, NULL, NULL);
    if (!strcmp(arg, "overaligned")) lite_list_new(16, 16, NULL, NULL);
    if (!strcmp(arg, "overflow"))
        lite_list_reserve(lite_list_new(UINT64_MAX, 1, NULL, NULL), 2, &site);
    LiteListView view = {NULL, (uint64_t)INT32_MAX + 1};
    if (!strcmp(arg, "length")) lite_list_copy(&view, 1, 1, NULL, NULL);
    LiteList *list = lite_list_new(4, 4, NULL, NULL);
    int32_t value = 7;
    if (!strcmp(arg, "remove")) lite_list_remove(list, &value, &site);
    for (int i = 0; i < 3; ++i) lite_list_add(list, &value);
    lite_list_view(&view, list);
    if (!strcmp(arg, "reserve")) lite_list_reserve(list, -1, &site);
    if (!strcmp(arg, "set")) lite_list_set(list, 3, &value, &site);
    if (!strcmp(arg, "negative")) lite_list_at(&view, 4, -1, &site);
    if (!strcmp(arg, "end")) lite_list_at(&view, 4, lite_list_offset(3, 0, &site), &site);
    if (!strcmp(arg, "before")) lite_list_offset(3, 4, &site);
    if (!strcmp(arg, "after")) lite_list_offset(3, INT32_MIN, &site);
    if (!strcmp(arg, "reversed")) lite_list_range(&view, &view, 4, 2, 1, &site);
    if (!strcmp(arg, "start")) lite_list_range(&view, &view, 4, -1, 3, &site);
    if (!strcmp(arg, "past")) lite_list_range(&view, &view, 4, 0, 4, &site);
    lite_list_release(list);
}

int main(int argc, char **argv) {
    if (argc != 2) return 2;
    if (!strcmp(argv[1], "sample")) sample();
    else if (!strcmp(argv[1], "nested")) nested();
    else if (!strcmp(argv[1], "empty")) empty();
    else if (!strcmp(argv[1], "partial")) partial();
    else if (!strcmp(argv[1], "reuse")) reuse();
    else if (!strcmp(argv[1], "freeze")) strings(0);
    else if (!strcmp(argv[1], "snapshot")) strings(1);
    else {
        invalid(argv[1]);
        return 2;
    }
#ifdef LITE_TEST
    lite_report();
#endif
    return 0;
}
