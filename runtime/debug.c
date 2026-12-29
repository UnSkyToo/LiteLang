#include "debug.h"

#include <stdio.h>
#include <stdlib.h>

static void fault(const LiteSite *site, const char *message) {
    fprintf(stderr, "lite: %s:%d:%d: %s\n", site->file, site->line, site->column, message);
    exit(EXIT_FAILURE);
}

void lite_panic_site(const LiteSite *site, int32_t kind) {
    fault(site, kind == 2 ? "division by zero" : "integer overflow");
}

int32_t lite_byte_at_site(const LiteView *view, int32_t index, const LiteSite *site) {
    if (index < 0 || (uint64_t)index >= view->len)
        fault(site, "byte index out of bounds");
    return view->data[index];
}

int32_t lite_char_at_site(const LiteView *view, int32_t index, const LiteSite *site) {
    int32_t first = lite_byte_at_site(view, index, site);
    if (first < 0x80) return first;
    if (first < 0xc0) fault(site, "not a UTF-8 scalar boundary");
    /* Preserve the core decoder's handling of valid multi-byte scalars. */
    return lite_char_at(view, index, site->line, site->column);
}

void lite_view_range_site(LiteView *out, const LiteString *s, int32_t start, int32_t end,
                          const LiteSite *site) {
    if (start > end || !lite_boundary(s, start) || !lite_boundary(s, end))
        fault(site, "invalid UTF-8 byte range");
    out->data = s->data + start;
    out->len = (uint64_t)(end - start);
}
