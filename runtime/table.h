#ifndef LITE_TABLE_H
#define LITE_TABLE_H
#include "lite.h"

/* A dense, insertion-ordered array of entries with a separate hash index.
 * A dictionary entry has KeyValuePair layout, key at offset 0. A set entry
 * contains only a key. The callback ABI uses pointers to element slots.
 * Incoming slots are borrowed; storage takes copies only on insertion/update.
 * The caller drops all its temporaries. A non-null out parameter on a hit
 * receives an owned copy of the old value (moved out on update/removal). */
typedef struct LiteTable LiteTable;
typedef uint64_t (*LiteHash)(const void *slot);
typedef int32_t (*LiteEqual)(const void *a, const void *b);
typedef struct {
    uint64_t stride, key_size, value_offset, value_size;
    LiteHash hash;
    LiteEqual equal;
    LiteElementOp retain_key, release_key, retain_value, release_value;
} LiteTableLayout;
/* Set: value_size and value_offset zero. Use minimum 1 for empty record slots.
 * Hash a byte string exactly like its view. */
uint64_t lite_hash_string(const LiteString *s);
LiteTable *lite_table_new(const LiteTableLayout *layout);
void lite_table_retain(LiteTable *table);
void lite_table_release(LiteTable *table);
LiteTable *lite_table_copy(const LiteTable *table);
int32_t lite_table_count(const LiteTable *table);
int32_t lite_table_capacity(const LiteTable *table);
void lite_table_reserve(LiteTable *table, int32_t capacity, const LiteSite *site);
void lite_table_clear(LiteTable *table);
void *lite_table_entry(const LiteTable *table, int32_t index);
int32_t lite_table_find(const LiteTable *table, const void *key, void *out, int32_t required, const LiteSite *site);
int32_t lite_table_find_view(const LiteTable *table, const LiteView *key, void *out);
/* Return 1 on insertion and 0 on hit. Mode 0 preserve existing, 1 duplicate
 * is a fault, 2 upsert, 3 existing keys only. */
int32_t lite_table_put(LiteTable *table, const void *key, const void *value, void *out, int32_t mode, const LiteSite *site);
int32_t lite_table_put_view(LiteTable *table, const LiteView *key, const void *value, void *out);
int32_t lite_table_remove(LiteTable *table, const void *key, void *out);
#endif
