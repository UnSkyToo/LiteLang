/* Relink the generated program with the same runtime and a forced collision.
 * Only replace the hash callback. Keep emitted equality and lifetime operations.
 * Use with non-view keys, since view lookups compute a separate string hash. */
#define lite_table_new original_table_new
#include "table.c"
#undef lite_table_new

static uint64_t constant_hash(const void *key) {
    (void)key;
    return 7;
}

LiteTable *lite_table_new(const LiteTableLayout *layout) {
    LiteTableLayout forced = *layout;
    forced.hash = constant_hash;
    return original_table_new(&forced);
}
