#ifndef LITE_DEBUG_H
#define LITE_DEBUG_H

#include "lite.h"

/* The source site has static storage in the program, independent of the PDB.
 * kind follows lite_panic (1 overflow, 2 division by zero). */
void lite_panic_site(const LiteSite *site, int32_t kind);
int32_t lite_byte_at_site(const LiteView *view, int32_t index, const LiteSite *site);
int32_t lite_char_at_site(const LiteView *view, int32_t index, const LiteSite *site);
void lite_view_range_site(LiteView *out, const LiteString *s, int32_t start, int32_t end,
                          const LiteSite *site);

#endif
