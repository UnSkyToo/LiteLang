#include "platform.h"

#include <stdio.h>
#include <stdlib.h>

static void retain_arg(void *slot) { lite_retain(*(LiteString **)slot); }
static void release_arg(void *slot) { lite_release(*(LiteString **)slot); }

LiteList *lite_args(int32_t argc, wchar_t **argv) {
    LiteList *args = lite_list_new(sizeof(LiteString *), 8, retain_arg, release_arg);
    if (argc > 1) lite_list_reserve(args, argc - 1, NULL);
    for (int32_t i = 1; i < argc; ++i) {
        LiteString *s = lite_platform_string(argv[i]);
        if (!s) {
            lite_list_release(args);
            fprintf(stderr, "lite: invalid Unicode in argument %d\n", i);
            exit(2);
        }
        lite_list_add(args, &s);
    }
    return args;
}
