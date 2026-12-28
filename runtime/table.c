#include "table.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

/* Bucket heads and entry links share one allocation. Each head belongs to
 * the bucket at this index; hash and next belong to the ordered entry here.
 * Links are one-based so zero denotes the end even for a full table. */
typedef struct {
    uint64_t hash;
    int32_t next, head;
} Index;

struct LiteTable {
    uint64_t rc;
    LiteTableLayout layout;
    int32_t count, capacity;
    unsigned char *data;
    Index *index;
};

static void fail(const char *message) {
    fprintf(stderr, "lite: %s\n", message);
    exit(EXIT_FAILURE);
}

static void fault(const LiteSite *site, const char *message) {
    if (!site) fail(message);
    fprintf(stderr, "lite: %s:%d:%d: %s\n", site->file, site->line, site->column, message);
    exit(EXIT_FAILURE);
}

static uint64_t hash_bytes(const unsigned char *data, uint64_t len) {
    uint64_t hash = UINT64_C(14695981039346656037);
    for (uint64_t i = 0; i < len; ++i)
        hash = (hash ^ data[i]) * UINT64_C(1099511628211);
    return hash;
}

uint64_t lite_hash_string(const LiteString *s) {
    return hash_bytes(s->data, s->len);
}

LiteTable *lite_table_new(const LiteTableLayout *layout) {
    /* LLVM empty fields occupy zero bytes. Only the stride of a whole
     * entry must be positive, even when both fields are empty. */
    if (!layout || !layout->hash || !layout->equal ||
        !layout->stride || layout->key_size > layout->stride ||
        layout->value_offset > layout->stride ||
        layout->value_size > layout->stride - layout->value_offset ||
        ((layout->value_size || layout->value_offset) && layout->value_offset < layout->key_size))
        fail("invalid table layout");
    LiteTable *table = lite_alloc(sizeof(*table));
    *table = (LiteTable){1, *layout, 0, 0, NULL, NULL};
    return table;
}

void lite_table_retain(LiteTable *table) {
    if (!table) return;
    if (table->rc == UINT64_MAX) fail("table reference count overflow");
    ++table->rc;
}

int32_t lite_table_count(const LiteTable *table) { return table->count; }
int32_t lite_table_capacity(const LiteTable *table) { return table->capacity; }

static unsigned char *entry(const LiteTable *table, int32_t i) {
    return table->data + table->layout.stride * i;
}

void *lite_table_entry(const LiteTable *table, int32_t index) {
    if (index < 0 || index >= table->count) fail("table index out of bounds");
    return entry(table, index);
}

static void drop_entry(const LiteTableLayout *layout, unsigned char *slot, void *out) {
    if (layout->release_key) layout->release_key(slot);
    if (!layout->value_size) return;
    void *value = slot + layout->value_offset;
    if (out) memcpy(out, value, layout->value_size);
    else if (layout->release_value) layout->release_value(value);
}

static void drop_all(LiteTable *table) {
    if (!table->layout.release_key && !table->layout.release_value) return;
    for (int32_t i = 0; i < table->count; ++i)
        drop_entry(&table->layout, entry(table, i), NULL);
}

static void clear_heads(LiteTable *table) {
    for (int32_t i = 0; i < table->count; ++i)
        table->index[table->index[i].hash % table->capacity].head = 0;
}

void lite_table_clear(LiteTable *table) {
    drop_all(table);
    clear_heads(table);
    table->count = 0;
}

void lite_table_release(LiteTable *table) {
    if (!table || --table->rc) return;
    drop_all(table);
    lite_free(table->index);
    lite_free(table->data);
    lite_free(table);
}

static void link_entry(LiteTable *table, int32_t i, uint64_t hash) {
    int32_t *head = &table->index[hash % table->capacity].head;
    table->index[i].hash = hash;
    table->index[i].next = *head;
    *head = i + 1;
}

/* Keep the old buffer alive until any borrowed insertion arguments have
 * been copied. Relocation transfers ownership without element callbacks. */
static void *grow(LiteTable *table, int32_t capacity) {
    uint64_t stride = table->layout.stride;
    if (stride > SIZE_MAX / (uint64_t)capacity) fail("table storage size overflow");
    void *old = table->data;
    table->data = lite_alloc(stride * capacity);
    if (table->count) memcpy(table->data, old, stride * table->count);
    table->index = lite_resize(table->index, sizeof(Index) * capacity);
    table->capacity = capacity;
    for (int32_t i = 0; i < capacity; ++i) table->index[i].head = 0;
    for (int32_t i = 0; i < table->count; ++i) link_entry(table, i, table->index[i].hash);
    return old;
}

void lite_table_reserve(LiteTable *table, int32_t capacity, const LiteSite *site) {
    if (capacity < 0) fault(site, "negative table capacity");
    if (capacity > table->capacity) lite_free(grow(table, capacity));
}

LiteTable *lite_table_copy(const LiteTable *table) {
    const LiteTableLayout *layout = &table->layout;
    LiteTable *copy = lite_table_new(layout);
    lite_table_reserve(copy, table->count, NULL);
    if (table->count) memcpy(copy->data, table->data, layout->stride * table->count);
    for (int32_t i = 0; i < table->count; ++i) {
        unsigned char *slot = entry(copy, i);
        if (layout->retain_key) layout->retain_key(slot);
        if (layout->value_size && layout->retain_value)
            layout->retain_value(slot + layout->value_offset);
        link_entry(copy, i, table->index[i].hash);
    }
    copy->count = table->count;
    return copy;
}

static int32_t lookup(const LiteTable *table, uint64_t hash, const void *key, const LiteView *view) {
    if (!table->count) return -1;
    int32_t link = table->index[hash % table->capacity].head;
    while (link) {
        int32_t i = link - 1;
        const Index *node = &table->index[i];
        if (node->hash == hash) {
            const void *slot = entry(table, i);
            if (view ? lite_view_equal(view, *(LiteString *const *)slot)
                     : table->layout.equal(key, slot))
                return i;
        }
        link = node->next;
    }
    return -1;
}

static int32_t read_value(const LiteTable *table, int32_t i, void *out) {
    if (i < 0) return 0;
    const LiteTableLayout *layout = &table->layout;
    if (out && layout->value_size) {
        memcpy(out, entry(table, i) + layout->value_offset, layout->value_size);
        if (layout->retain_value) layout->retain_value(out);
    }
    return 1;
}

int32_t lite_table_find(const LiteTable *table, const void *key, void *out,
                        int32_t required, const LiteSite *site) {
    int32_t i = lookup(table, table->layout.hash(key), key, NULL);
    if (i < 0 && required) fault(site, "missing dictionary key");
    return read_value(table, i, out);
}

int32_t lite_table_find_view(const LiteTable *table, const LiteView *key, void *out) {
    return read_value(table, lookup(table, hash_bytes(key->data, key->len), NULL, key), out);
}

static void append(LiteTable *table, uint64_t hash, const void *key, const void *value,
                   int owned_key) {
    void *old = NULL;
    if (table->count == table->capacity) {
        if (table->count == INT32_MAX) fail("table too long");
        int32_t capacity = table->capacity > INT32_MAX / 2 ? INT32_MAX : table->capacity * 2;
        old = grow(table, capacity ? capacity : 4);
    }
    const LiteTableLayout *layout = &table->layout;
    unsigned char *slot = entry(table, table->count);
    if (layout->key_size) memcpy(slot, key, layout->key_size);
    if (!owned_key && layout->retain_key) layout->retain_key(slot);
    if (layout->value_size) {
        void *dest = slot + layout->value_offset;
        memcpy(dest, value, layout->value_size);
        if (layout->retain_value) layout->retain_value(dest);
    }
    link_entry(table, table->count, hash);
    ++table->count;
    if (old) lite_free(old);
}

int32_t lite_table_put(LiteTable *table, const void *key, const void *value, void *out,
                       int32_t mode, const LiteSite *site) {
    const LiteTableLayout *layout = &table->layout;
    uint64_t hash = layout->hash(key);
    int32_t i = lookup(table, hash, key, NULL);
    if (i < 0) {
        if (mode == 3) fault(site, "missing dictionary key");
        append(table, hash, key, value, 0);
        return 1;
    }
    if (mode == 1) fault(site, "duplicate dictionary key");
    if (mode == 0) {
        read_value(table, i, out);
    } else if (layout->value_size) {
        void *dest = entry(table, i) + layout->value_offset;
        if (dest == value) {
            read_value(table, i, out);
            return 0;
        }
        if (out) memcpy(out, dest, layout->value_size);
        else if (layout->release_value) layout->release_value(dest);
        memcpy(dest, value, layout->value_size);
        if (layout->retain_value) layout->retain_value(dest);
    }
    return 0;
}

int32_t lite_table_put_view(LiteTable *table, const LiteView *key, const void *value, void *out) {
    uint64_t hash = hash_bytes(key->data, key->len);
    if (read_value(table, lookup(table, hash, NULL, key), out)) return 0;
    LiteString *owned = lite_owned(key);
    append(table, hash, &owned, value, 1);
    return 1;
}

int32_t lite_table_remove(LiteTable *table, const void *key, void *out) {
    int32_t i = lookup(table, table->layout.hash(key), key, NULL);
    if (i < 0) return 0;
    unsigned char *slot = entry(table, i);
    drop_entry(&table->layout, slot, out);
    /* Compact on removal so iteration, snapshots and From(move) all use
     * the same dense prefix. Only hash codes move, never bucket heads. */
    clear_heads(table);
    --table->count;
    uint64_t stride = table->layout.stride;
    if (i < table->count) memmove(slot, slot + stride, stride * (table->count - i));
    for (int32_t j = 0; j < table->count; ++j)
        link_entry(table, j, table->index[j < i ? j : j + 1].hash);
    return 1;
}
