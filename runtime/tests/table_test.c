#include "../table.h"

#include <assert.h>
#include <stddef.h>
#include <stdio.h>
#include <string.h>

static uint64_t kept, dropped, comparisons;

static void keep_string(void *slot) {
    ++kept;
    lite_retain(*(LiteString **)slot);
}

static void drop_string(void *slot) {
    ++dropped;
    lite_release(*(LiteString **)slot);
}

#ifdef LITE_TEST
/* Intercept explicit storage copies only in this translation unit. core.c
 * measures UTF-8 copies separately. The normal build links table.c as-is. */
static uint64_t storage;
#define memcpy(dest, src, n) (storage += (n), memcpy(dest, src, n))
#define memmove(dest, src, n) (storage += (n), memmove(dest, src, n))
#include "../table.c"
#undef memcpy
#undef memmove

typedef struct {
    uint64_t allocations, text, bytes, retains, releases;
} Cost;

static Cost counters(void) {
    return (Cost){lite_test_allocations(), lite_test_copied_bytes(), storage, kept, dropped};
}

static Cost before;
#define START() (before = counters())
static void measure(const char *name, uint64_t allocations, uint64_t text, uint64_t bytes,
                    uint64_t retains, uint64_t releases) {
    Cost now = counters();
    Cost delta = {now.allocations - before.allocations, now.text - before.text,
                  now.bytes - before.bytes, now.retains - before.retains,
                  now.releases - before.releases};
    printf("%s allocations=%llu utf8_bytes=%llu slot_bytes=%llu key_retains=%llu key_releases=%llu\n",
           name, delta.allocations, delta.text, delta.bytes, delta.retains, delta.releases);
    assert(delta.allocations == allocations && delta.text == text && delta.bytes == bytes);
    assert(delta.retains == retains && delta.releases == releases);
}
#else
#define START() ((void)0)
#define measure(...) ((void)0)
#endif

static const LiteSite site = {"lib/names.lite", 19, 7};
typedef struct { int32_t scope, name; } Key;
typedef struct { Key key; int32_t value; } Pair;

static uint64_t constant_hash(const void *slot) {
    (void)slot;
    return 0;
}

static int32_t same_key(const void *a, const void *b) {
    const Key *x = a, *y = b;
    ++comparisons;
    return x->scope == y->scope && x->name == y->name;
}

static const LiteTableLayout collisions = {
    sizeof(Pair), sizeof(Key), offsetof(Pair, value), sizeof(int32_t),
    constant_hash, same_key, NULL, NULL, NULL, NULL
};

static void collision_test(void) {
    LiteTable *table = lite_table_new(&collisions);
    enum { N = 257 };
    int32_t old = -1;
    for (int32_t i = 0; i < N; ++i) {
        Key key = {i, 42};
        assert(lite_table_put(table, &key, &i, &old, 0, &site));
        assert(old == -1);
    }
    assert(lite_table_count(table) == N && lite_table_capacity(table) >= N);
    comparisons = 0;
    for (int32_t i = 0; i < N; ++i) {
        Key key = {i, 42};
        assert(lite_table_find(table, &key, &old, 1, &site) && old == i);
        const Pair *pair = lite_table_entry(table, i);
        assert(pair->key.scope == i && pair->key.name == 42 && pair->value == i);
    }
    assert(comparisons == N * (N + 1) / 2);
    Key missing = {0, 43};
    assert(!lite_table_find(table, &missing, &old, 0, &site) && old == N - 1);
    assert(comparisons == N * (N + 1) / 2 + N);
#ifdef LITE_TEST
    printf("collision hash=0 keys=%d hits=%d misses=1 comparisons=%llu\n", N, N, comparisons);
#endif
    Key first = {0, 42}, mid = {N / 2, 42};
    int32_t value = 99;
    for (int i = 0; i < 2; ++i)
        assert(!lite_table_put(table, &first, &value, &old, 0, &site) && !old);
    assert(!lite_table_put(table, &first, &value, &old, 2, &site) && !old);
    assert(lite_table_remove(table, &mid, &old) && old == N / 2);
    assert(!lite_table_remove(table, &mid, &old) && old == N / 2);
    assert(lite_table_put(table, &mid, &value, NULL, 2, &site));
    lite_table_reserve(table, 1001, &site);
    lite_table_reserve(table, 0, &site);
    assert(lite_table_capacity(table) == 1001);
    LiteTable *snapshot = lite_table_copy(table);
    lite_table_clear(table);
    lite_table_clear(table);
    assert(lite_table_count(table) == 0 && lite_table_capacity(table) == 1001);
    assert(!lite_table_find(table, &first, NULL, 0, &site));
    assert(lite_table_put(table, &first, &value, NULL, 1, &site));
    lite_table_release(table);
    for (int32_t i = 0; i < N; ++i) {
        int32_t scope = i == N - 1 ? N / 2 : i + (i >= N / 2);
        Key key = {scope, 42};
        const Pair *pair = lite_table_entry(snapshot, i);
        assert(pair->key.scope == scope);
        assert(lite_table_find(snapshot, &key, &old, 1, &site));
        assert(old == (scope == 0 || scope == N / 2 ? value : scope));
    }
    lite_table_release(snapshot);
}

static uint64_t byte_hash(const void *slot) { return *(const unsigned char *)slot; }
static int32_t byte_equal(const void *a, const void *b) {
    ++comparisons;
    return *(const unsigned char *)a == *(const unsigned char *)b;
}

static int32_t empty_equal(const void *a, const void *b) {
    (void)a;
    (void)b;
    return 1;
}

static void empty_fields_test(void) {
    /* LLVM leaves the value at offset zero after an empty key. An empty
     * value may instead be at the one-past offset of the entry. */
    LiteTableLayout layout = {4, 0, 0, 4, constant_hash, empty_equal, NULL, NULL, NULL, NULL};
    LiteTable *table = lite_table_new(&layout);
    unsigned char key = 1;
    int32_t n = 42, old = -1;
    assert(lite_table_put(table, &key, &n, NULL, 0, &site));
    assert(!lite_table_put(table, &key, &n, &old, 0, &site) && old == n);
    assert(*(int32_t *)lite_table_entry(table, 0) == n);
    lite_table_release(table);

    layout.stride = 1;
    layout.value_size = 0;
    layout.value_offset = 1;
    for (int i = 0; i < 3; ++i) {
        table = lite_table_new(&layout);
        assert(lite_table_put(table, &key, NULL, NULL, 0, &site));
        assert(!lite_table_put(table, &key, NULL, NULL, 0, &site));
        assert(lite_table_find(table, &key, NULL, 1, &site));
        assert(lite_table_remove(table, &key, NULL));
        lite_table_release(table);
        if (i == 0) layout.value_offset = 0; /* Set<Empty> */
        if (i == 1) { /* Dictionary<byte, Empty> */
            layout.key_size = layout.value_offset = 1;
            layout.hash = byte_hash;
            layout.equal = byte_equal;
        }
    }
}

static void set_test(void) {
    LiteTableLayout layout = {1, 1, 0, 0, byte_hash, byte_equal, NULL, NULL, NULL, NULL};
    LiteTable *set = lite_table_new(&layout);
    LiteTable *empty = lite_table_copy(set);
    assert(!lite_table_count(empty) && !lite_table_capacity(empty));
    lite_table_release(empty);
    /* Compare against a linear model through mixed bucket collisions,
     * head/tail deletions, growth and repeated reuse of the same keys. */
    unsigned char order[256];
    int32_t count = 0;
    uint32_t state = 42;
    for (int i = 0; i < 4096; ++i) {
        state = state * 1664525u + 1013904223u;
        unsigned char key = (unsigned char)(state >> 24);
        unsigned char *p = memchr(order, key, count);
        if (state & 1) {
            assert(lite_table_put(set, &key, NULL, NULL, 0, &site) == !p);
            if (!p) order[count++] = key;
        } else {
            assert(lite_table_remove(set, &key, NULL) == (p != NULL));
            if (p) {
                --count;
                memmove(p, p + 1, (size_t)(order + count - p));
            }
        }
        assert(lite_table_count(set) == count);
        for (int32_t j = 0; j < count; ++j) {
            assert(*(unsigned char *)lite_table_entry(set, j) == order[j]);
            assert(lite_table_find(set, order + j, NULL, 0, &site));
        }
    }
    comparisons = 0;
    for (int32_t i = 0; i < 256; ++i) {
        unsigned char key = (unsigned char)i;
        assert(lite_table_find(set, &key, NULL, 0, &site) == (memchr(order, key, count) != NULL));
    }
    assert(comparisons == (uint64_t)count);
    lite_table_release(set);
}

static uint64_t string_hash(const void *slot) {
    return lite_hash_string(*(LiteString *const *)slot);
}

static int32_t string_equal(const void *a, const void *b) {
    return lite_equal(*(LiteString *const *)a, *(LiteString *const *)b);
}

typedef struct { LiteString *key; int32_t value; } Name;
static const LiteTableLayout names = {
    sizeof(Name), sizeof(LiteString *), offsetof(Name, value), sizeof(int32_t),
    string_hash, string_equal, keep_string, drop_string, NULL, NULL
};

static void view_test(void) {
    LiteTable *table = lite_table_new(&names);
    lite_table_reserve(table, 1, &site);
    LiteView input = {(const unsigned char *)"!A\0中?", 7};
    LiteString *source = lite_owned(&input);
    LiteView key;
    lite_view_range(&key, source, 1, 6, 1, 1);
    int32_t value = 20, other = 22, old = -1;
    START();
    assert(!lite_table_find_view(table, &key, &old) && old == -1);
    measure("view-find-miss", 0, 0, 0, 0, 0);
    START();
    assert(lite_table_put_view(table, &key, &value, &old) && old == -1);
    measure("view-insert-miss", 1, 5, sizeof(LiteString *) + sizeof(value), 0, 0);
    const Name *first = lite_table_entry(table, 0);
    assert(source->rc == 1 && first->key->rc == 1 && first->key->data != key.data);
    lite_release(source);
    source = lite_owned(&input);
    lite_view_range(&key, source, 1, 6, 1, 1);
    assert(lite_view_equal(&key, first->key));
    START();
    for (int i = 0; i < 100; ++i) assert(lite_table_find_view(table, &key, NULL));
    measure("view-contains-hit-100", 0, 0, 0, 0, 0);
    START();
    for (int i = 0; i < 100; ++i) {
        assert(lite_table_find_view(table, &key, &old) && old == value);
    }
    measure("view-find-hit-100", 0, 0, 100 * sizeof(old), 0, 0);
    START();
    for (int i = 0; i < 100; ++i) {
        assert(!lite_table_put_view(table, &key, &other, &old) && old == value);
    }
    measure("view-insert-hit-100", 0, 0, 100 * sizeof(old), 0, 0);
    assert(source->rc == 1 && first->key->rc == 1 && lite_table_capacity(table) == 1);
    LiteString *equal = lite_owned(&key);
    lite_release(source);
    assert(lite_table_find(table, &equal, &old, 1, &site) && old == value);
    LiteView different = {(const unsigned char *)"A\0文", 5};
    assert(!lite_table_find_view(table, &different, NULL));
    /* A borrowed source slot must survive the growth it triggers. */
    LiteString *second = lite_owned(&different);
    assert(lite_table_put(table, &second, &first->value, NULL, 0, &site));
    lite_release(second);
    assert(lite_table_find_view(table, &different, &old) && old == value);
    LiteView empty = {NULL, 0};
    assert(lite_table_put_view(table, &empty, &other, NULL));
    assert(lite_table_find_view(table, &empty, &old) && old == other);
    assert(lite_table_remove(table, &equal, &old) && old == value);
    lite_release(equal);
    lite_table_release(table);
}

static void transfer_test(void) {
    LiteTable *builder = lite_table_new(&names);
    lite_table_reserve(builder, 8, &site);
    LiteString *keys[] = {lite_int(10), lite_int(11), lite_int(12)};
    for (int32_t i = 0; i < 3; ++i)
        assert(lite_table_put(builder, &keys[i], &i, NULL, 0, &site));
    assert(lite_table_remove(builder, &keys[1], NULL));
    const Name *base = lite_table_entry(builder, 0);
    START();
    LiteTable *snapshot = lite_table_copy(builder);
    measure("snapshot-after-remove", 3, 0, 2 * sizeof(Name), 2, 0);
    assert(lite_table_entry(snapshot, 0) != base);
    int32_t value = 42;
    assert(!lite_table_put(builder, &keys[0], &value, NULL, 3, &site));
    START();
    /* Model From(move b), including cleanup of the moved binding. */
    LiteTable *frozen = builder;
    builder = NULL;
    lite_table_release(builder);
    measure("move-after-remove", 0, 0, 0, 0, 0);
    assert(lite_table_entry(frozen, 0) == base && lite_table_capacity(frozen) == 8);
    assert(base[0].key == keys[0] && base[0].value == 42);
    assert(base[1].key == keys[2] && base[1].value == 2);
    START();
    lite_table_retain(frozen);
    measure("share", 0, 0, 0, 0, 0);
#ifdef LITE_TEST
    assert(frozen->rc == 2);
#endif
    lite_table_release(frozen);
    START();
    for (int i = 0; i < 100; ++i) {
        const Name *item = lite_table_entry(frozen, i % 2);
        assert(item == base + i % 2 && item->value == (i % 2 ? 2 : 42));
    }
    measure("borrow-100", 0, 0, 0, 0, 0);
    lite_table_release(frozen);
    const Name *saved = lite_table_entry(snapshot, 0);
    assert(saved[0].key == keys[0] && !saved[0].value);
    assert(saved[1].key == keys[2] && saved[1].value == 2);
    lite_table_release(snapshot);
    for (int i = 0; i < 3; ++i) {
        assert(keys[i]->rc == 1);
        lite_release(keys[i]);
    }
}

/* A tagged value with inactive garbage, an immutable set or a string. */
typedef struct {
    int32_t tag;
    union { LiteTable *set; LiteString *text; uint64_t bits; } payload;
} Item;
typedef struct { LiteString *key; Item value; } Record;
static int value_kept, value_dropped;

static void keep_item(void *slot) {
    Item *item = slot;
    ++value_kept;
    if (item->tag == 1) lite_table_retain(item->payload.set);
    if (item->tag == 2) lite_retain(item->payload.text);
}

static void drop_item(void *slot) {
    Item *item = slot;
    ++value_dropped;
    if (item->tag == 1) lite_table_release(item->payload.set);
    if (item->tag == 2) lite_release(item->payload.text);
}

static const LiteTableLayout records = {
    sizeof(Record), sizeof(LiteString *), offsetof(Record, value), sizeof(Item),
    string_hash, string_equal, keep_string, drop_string, keep_item, drop_item
};

static void nested_test(void) {
    LiteTableLayout strings = {8, 8, 0, 0, string_hash, string_equal, keep_string, drop_string, NULL, NULL};
    LiteTable *inner = lite_table_new(&strings);
    LiteString *a = lite_int(10), *b = lite_int(20), *c = lite_int(30);
    LiteView view;
    lite_view(&view, a);
    assert(lite_table_put(inner, &a, NULL, NULL, 0, &site));
    assert(lite_table_find_view(inner, &view, NULL));
    assert(!lite_table_put(inner, &a, NULL, NULL, 0, &site));
    assert(a->rc == 2);
    LiteTable *table = lite_table_new(&records);
    Item set = {1, {.set = inner}}, word = {2, {.text = c}};
    Item none = {0, {.bits = UINT64_MAX}}, old = none;
    assert(lite_table_put(table, &a, &set, NULL, 0, &site));
    lite_table_release(inner);
    assert(lite_table_put(table, &b, &none, NULL, 0, &site));
    assert(value_kept == 2 && !value_dropped && a->rc == 3);
    assert(lite_table_find(table, &b, &old, 0, &site) && !old.tag);
    drop_item(&old);
    assert(!lite_table_find(table, &c, &old, 0, &site));
    assert(!lite_table_put_view(table, &view, &word, &old));
    assert(old.tag == 1 && c->rc == 1 && value_kept == 4);
    drop_item(&old);
    LiteTable *copy = lite_table_copy(table);
    assert(value_kept == 6 && value_dropped == 2);
    assert(!lite_table_put(table, &a, &word, &old, 2, &site));
    assert(old.tag == 1 && old.payload.set == inner && c->rc == 2);
    assert(value_kept == 7 && value_dropped == 2);
    assert(!lite_table_put(table, &a, &none, NULL, 3, &site));
    assert(c->rc == 1 && value_dropped == 3);
    lite_table_clear(table);
    assert(value_dropped == 5);
    lite_table_release(table);
    Item removed;
    assert(lite_table_remove(copy, &a, &removed) && removed.tag == 1);
    assert(value_kept == 8 && value_dropped == 5);
    lite_table_release(copy);
    drop_item(&old);
    assert(lite_table_find_view(removed.payload.set, &view, NULL) && a->rc == 2);
    drop_item(&removed);
    assert(value_kept == value_dropped && a->rc == 1 && b->rc == 1);
    lite_release(a);
    lite_release(b);
    lite_release(c);
}

static void partial_test(void) {
    /* Simulate propagation during evaluation of a later initializer.
     * The unfinished argument is caller-owned, only the prefix is stored. */
    LiteTable *table = lite_table_new(&records);
    lite_table_reserve(table, 128, &site);
    uint64_t keys_before = dropped;
    int values_before = value_dropped;
    for (int32_t i = 0; i < 3; ++i) {
        LiteString *key = lite_int(i);
        if (i == 2) {
            lite_release(key);
            break;
        }
        Item word = {2, {.text = lite_int(i + 10)}};
        assert(lite_table_put(table, &key, &word, NULL, 1, &site));
        lite_release(key);
        lite_release(word.payload.text);
    }
    assert(lite_table_count(table) == 2);
    lite_table_release(table);
    assert(dropped - keys_before == 2 && value_dropped - values_before == 2);
#ifdef LITE_TEST
    printf("partial capacity=128 prefix=2 key_releases=%llu value_releases=%d\n",
           dropped - keys_before, value_dropped - values_before);
#endif
}

static void invalid(const char *arg) {
    LiteTableLayout layout = collisions;
    if (!strcmp(arg, "overlap")) layout.value_offset = 1;
    if (!strcmp(arg, "zero")) layout.stride = 0;
    if (!strcmp(arg, "size")) layout.value_size = UINT64_MAX;
    if (!strcmp(arg, "overflow")) layout.stride = UINT64_MAX;
    LiteTable *table = lite_table_new(&layout);
    Key key = {1, 42};
    int32_t value = 20;
    if (!strcmp(arg, "overflow")) lite_table_reserve(table, 2, &site);
    if (!strcmp(arg, "negative")) lite_table_reserve(table, -1, &site);
    if (!strcmp(arg, "read")) lite_table_find(table, &key, &value, 1, &site);
    if (!strcmp(arg, "write")) lite_table_put(table, &key, &value, NULL, 3, &site);
    lite_table_put(table, &key, &value, NULL, 1, &site);
    if (!strcmp(arg, "duplicate")) lite_table_put(table, &key, &value, NULL, 1, &site);
    if (!strcmp(arg, "end")) lite_table_entry(table, 1);
    if (!strcmp(arg, "before")) lite_table_entry(table, -1);
    lite_table_release(table);
}

int main(int argc, char **argv) {
    if (argc == 2) {
        invalid(argv[1]);
        return 2;
    }
    collision_test();
    empty_fields_test();
    set_test();
    view_test();
    transfer_test();
    nested_test();
    partial_test();
#ifdef LITE_TEST
    lite_report();
#endif
    return 0;
}
