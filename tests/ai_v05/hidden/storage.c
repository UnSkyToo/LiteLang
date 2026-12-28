/* Link this wrapper only with the test program's own list.c and core.obj.
 * The four explicit Count guards mark source, first, refill, second.
 * Keep the ordinary executable and compare its runtime counters too. */
#define lite_list_count original_count
#include "list.c"
#undef lite_list_count

static unsigned step;
static const void *buffers[4];
static uint64_t copies[4];

int32_t lite_list_count(const LiteList *list) {
    LiteListView view;
    lite_list_view(&view, list);
    if (step >= 4 || !view.data || view.count != 2 || list->stride != 1)
        fail("bad storage boundary");
    const char *expected = step < 2 ? "AB" : "CD";
    if (memcmp(view.data, expected, 2)) fail("bad message at boundary");
    buffers[step] = view.data;
    copies[step++] = lite_test_list_copies();
    if (step == 4)
        printf("{\"same_buffer\":%d,\"first_alias\":%d,\"second_alias\":%d,"
               "\"separate_messages\":%d,\"copies\":[%llu,%llu,%llu,%llu]}\n",
               buffers[0] == buffers[2], buffers[0] == buffers[1],
               buffers[2] == buffers[3], buffers[1] != buffers[3],
               copies[0], copies[1], copies[2], copies[3]);
    return original_count(list);
}
