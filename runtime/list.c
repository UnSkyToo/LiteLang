#include "lite.h"

#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#ifdef LITE_TEST
void lite_test_note_list_copy(uint64_t count);
void lite_test_note_list_retain(void);
void lite_test_note_list_release(void);
#endif

/* Only the data buffer moves during growth. Freezing a builder transfers
 * this handle as-is. The emitter supplies a matched layout for every view. */
struct LiteList {
    uint64_t rc;
    uint64_t stride;
    int32_t count;
    int32_t capacity;
    unsigned char *data;
    LiteElementOp retain;
    LiteElementOp release;
};

static void fail(const char *message) {
    fprintf(stderr, "lite: %s\n", message);
    exit(EXIT_FAILURE);
}

static void bounds(const LiteSite *site, int32_t length, const char *format, ...) {
    va_list args;
    fprintf(stderr, "lite: %s:%d:%d: list ", site->file, site->line, site->column);
    va_start(args, format);
    vfprintf(stderr, format, args);
    va_end(args);
    fprintf(stderr, " length=%d\n", length);
    exit(EXIT_FAILURE);
}

LiteList *lite_list_new(uint64_t stride, uint64_t align, LiteElementOp retain, LiteElementOp release) {
    /* The x64 allocator already covers all supported element alignments. */
    if (!stride || !align || align > 8 || (align & (align - 1)) || stride % align)
        fail("invalid list element layout");
    LiteList *list = lite_alloc(sizeof(*list));
    *list = (LiteList){1, stride, 0, 0, NULL, retain, release};
    return list;
}

void lite_list_retain(LiteList *list) {
    if (!list) return;
    if (list->rc == UINT64_MAX) fail("list reference count overflow");
    ++list->rc;
#ifdef LITE_TEST
    lite_test_note_list_retain();
#endif
}

void lite_list_release(LiteList *list) {
    if (!list) return;
#ifdef LITE_TEST
    lite_test_note_list_release();
#endif
    if (--list->rc) return;
    lite_list_clear(list);
    lite_free(list->data);
    lite_free(list);
}

int32_t lite_list_count(const LiteList *list) { return list->count; }
int32_t lite_list_capacity(const LiteList *list) { return list->capacity; }

void lite_list_view(LiteListView *out, const LiteList *list) {
    out->data = list->data;
    out->count = (uint64_t)list->count;
}

int32_t lite_list_offset(int32_t length, int32_t from_end, const LiteSite *site) {
    if (from_end < 0 || from_end > length)
        bounds(site, length, "offset out of bounds: ^%d", from_end);
    return length - from_end;
}

static void check_index(int32_t length, int32_t i, const LiteSite *site) {
    if (i < 0 || i >= length)
        bounds(site, length, "index out of bounds: index=%d", i);
}

void *lite_list_at(const LiteListView *view, uint64_t stride, int32_t i, const LiteSite *site) {
    check_index((int32_t)view->count, i, site);
    return (unsigned char *)view->data + stride * i;
}

void lite_list_range(LiteListView *out, const LiteListView *view, uint64_t stride,
                     int32_t start, int32_t end, const LiteSite *site) {
    if (start < 0 || start > end || (uint64_t)end > view->count)
        bounds(site, (int32_t)view->count, "range out of bounds: start=%d end=%d", start, end);
    /* An empty list can have a NULL base. Even adding zero would be invalid. */
    out->data = start ? (const unsigned char *)view->data + stride * start : view->data;
    out->count = (uint64_t)(end - start);
}

static void grow(LiteList *list, int32_t total) {
    if (list->stride > SIZE_MAX / (uint64_t)total) fail("list storage size overflow");
    list->data = lite_resize(list->data, list->stride * total);
    list->capacity = total;
}

void lite_list_reserve(LiteList *list, int32_t total, const LiteSite *site) {
    if (total < 0) bounds(site, list->count, "negative capacity: capacity=%d", total);
    if (total > list->capacity) grow(list, total);
}

LiteList *lite_list_copy(const LiteListView *v, uint64_t stride, uint64_t align,
                         LiteElementOp retain, LiteElementOp release) {
    if (v->count > INT32_MAX) fail("list too long");
    LiteList *list = lite_list_new(stride, align, retain, release);
    if (!v->count) return list;
    grow(list, (int32_t)v->count);
    memcpy(list->data, v->data, stride * v->count);
    if (retain) {
        for (uint64_t i = 0; i < v->count; ++i) retain(list->data + stride * i);
    }
    list->count = (int32_t)v->count;
#ifdef LITE_TEST
    lite_test_note_list_copy(v->count);
#endif
    return list;
}

/* Add and Set consume an independently owned temporary, including when
 * its contents were read from this very list before the call. */
void lite_list_add(LiteList *list, void *owned_value) {
    if (list->count == list->capacity) {
        if (list->count == INT32_MAX) fail("list too long");
        int32_t total = list->capacity > INT32_MAX / 2 ? INT32_MAX : list->capacity * 2;
        grow(list, total ? total : 4);
    }
    memcpy(list->data + list->stride * list->count, owned_value, list->stride);
    ++list->count;
}

void lite_list_set(LiteList *list, int32_t i, void *owned_value, const LiteSite *site) {
    check_index(list->count, i, site);
    unsigned char *slot = list->data + list->stride * i;
    if (list->release) list->release(slot);
    memcpy(slot, owned_value, list->stride);
}

void lite_list_remove(LiteList *list, void *out, const LiteSite *site) {
    if (!list->count) bounds(site, 0, "RemoveLast on empty builder");
    --list->count;
    memcpy(out, list->data + list->stride * list->count, list->stride);
}

void lite_list_clear(LiteList *list) {
    if (list->release) {
        for (int32_t i = 0; i < list->count; ++i)
            list->release(list->data + list->stride * i);
    }
    list->count = 0;
}
