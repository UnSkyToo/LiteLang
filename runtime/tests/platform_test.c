#include "../platform.h"

#include <assert.h>
#include <stdlib.h>
#include <string.h>

static LiteString *text(const char *p) {
    return lite_owned(&(LiteView){(const unsigned char *)p, strlen(p)});
}

static int equals(const LiteString *s, const char *p) {
    return s->len == strlen(p) && !memcmp(s->data, p, s->len);
}

static LitePath parse(const char *p) {
    LiteString *input = text(p);
    LitePath result;
    int32_t error = -1;
    assert(lite_fs_parse(&result, &error, &input) && error == -1);
    lite_release(input);
    return result;
}

static void paths(void) {
    const char *invalid[] = {"", "C:", "C:file", "\\root", "//host", "bad*", "x:stream", "a/NUL.txt",
                             "\\\\?\\C:\\file", "\\\\.\\pipe\\p", "bad.", "bad ", "c:/cOn", "COM1"};
    const char *segments[] = {"", ".", "..", "/", "\\", "\\file", "a/b", "a\\b", "C:\\", "NUL", "x:y"};
    int32_t error;
    LitePath base = parse("C:/项目 甲/one//two/.."), out = {NULL};
    assert(equals(base.text, "C:\\项目 甲\\one"));
    for (size_t i = 0; i < _countof(invalid); ++i) {
        LiteString *s = text(invalid[i]);
        assert(!lite_fs_parse(&out, &error, &s) && error == PATH_INVALID && !out.text);
        lite_release(s);
    }
    for (size_t i = 0; i < _countof(segments); ++i) {
        LiteString *s = text(segments[i]);
        assert(!lite_fs_join(&out, &error, &base, &s) && error == PATH_SEGMENT && !out.text);
        lite_release(s);
    }
    LiteString *nul = lite_owned(&(LiteView){(const unsigned char *)"x\0y", 3});
    assert(!lite_fs_join(&out, &error, &base, &nul) && error == PATH_SEGMENT);
    assert(!lite_fs_parse(&out, &error, &nul) && error == PATH_INVALID);
    lite_release(nul);

    LitePath input = parse("./../subdir/../Main.lite");
    assert(!lite_fs_resolve(&out, &error, &input, &base) && error == PATH_BASE);
    assert(lite_fs_resolve(&out, &error, &base, &input));
    assert(equals(out.text, "C:\\项目 甲\\Main.lite"));
    LiteString *name = lite_fs_file_name(&out), *parent = lite_fs_parent(&out);
    lite_release(out.text);
    assert(equals(name, "Main.lite") && equals(parent, "C:\\项目 甲"));
    lite_release(name);
    lite_release(parent);
    lite_release(input.text);
    LitePath root = parse("//server/share");
    assert(equals(root.text, "\\\\server\\share\\"));
    assert(lite_fs_resolve(&out, &error, &base, &root));
    lite_release(root.text);
    name = lite_fs_file_name(&out);
    parent = lite_fs_parent(&out);
    assert(!name->len && !parent->len);
    lite_release(name);
    lite_release(parent);
    LitePath child;
    name = text("😀");
    assert(lite_fs_join(&child, &error, &out, &name));
    assert(equals(child.text, "\\\\server\\share\\😀"));
    parent = lite_fs_parent(&child);
    assert(lite_equal(parent, out.text));
    lite_release(parent);
    lite_release(name);
    lite_release(child.text);
    lite_release(out.text);
    lite_release(base.text);
}

static void write_fixture(const wchar_t *name, const void *bytes, DWORD length) {
    HANDLE file = CreateFileW(name, GENERIC_WRITE, 0, NULL, CREATE_ALWAYS, 0, NULL);
    assert(file != INVALID_HANDLE_VALUE);
    DWORD written;
    assert(WriteFile(file, bytes, length, &written, NULL) && written == length);
    assert(CloseHandle(file));
}

static void check_files(const LitePath *file, const LitePath *dir) {
    static const unsigned char bytes[] = "\xef\xbb\xbf" "中😀\r\n\0\x1a";
    int32_t length = sizeof(bytes)-1, limit = length - 1;
    LiteFsError error = {-1};
    LiteString *s = NULL, *again = NULL;
    LiteList *list = NULL;
    assert(!lite_fs_read_utf8(&s, &error, file, &limit) && error.tag == FS_TOO_LARGE);
    assert(!s && error.value == limit);
    assert(!lite_fs_read_bytes(&list, &error, file, &limit) && error.tag == FS_TOO_LARGE && !list);
    limit = -1;
    assert(!lite_fs_read_utf8(&s, &error, file, &limit) && error.tag == FS_INVALID_LIMIT);
    assert(!s && error.value == -1);
    limit = length;
    assert(!lite_fs_read_utf8(&s, &error, dir, &limit) && error.tag == FS_WRONG_KIND);
    assert(!lite_fs_read_dir(&list, &error, file) && error.tag == FS_WRONG_KIND);
    assert(lite_fs_read_utf8(&s, &error, file, &limit));
    assert(s->len == (size_t)length && !memcmp(s->data, bytes, length));
    assert(lite_fs_read_utf8(&again, &error, file, &limit));
    assert(s != again && lite_equal(s, again));
    lite_release(again);
    lite_release(s);
    assert(lite_fs_read_bytes(&list, &error, file, &limit));
    LiteListView v;
    lite_list_view(&v, list);
    assert(v.count == (size_t)length && !memcmp(v.data, bytes, length));
    lite_list_release(list);
}

static void files(void) {
    LitePath dir;
    LiteEnvError env;
    assert(lite_fs_cwd(&dir, &env));
    LitePath input = parse("甲 😀.lite"), file;
    int32_t path_error;
    assert(lite_fs_resolve(&file, &path_error, &dir, &input));
    lite_release(input.text);
    LiteFsError error;
    LiteString *s = NULL;
    LiteList *list = NULL;
    int32_t limit = 0;
    assert(!lite_fs_read_utf8(&s, &error, &file, &limit) && error.tag == FS_NOT_FOUND);
    assert(!s && error.value == ERROR_FILE_NOT_FOUND);
    assert(!lite_fs_read_dir(&list, &error, &file) && error.tag == FS_NOT_FOUND && !list);
    const wchar_t *name = L"甲 😀.lite";
    write_fixture(name, "", 0);
    assert(lite_fs_read_utf8(&s, &error, &file, &limit) && !s->len);
    lite_release(s);
    assert(lite_fs_read_bytes(&list, &error, &file, &limit) && !lite_list_count(list));
    lite_list_release(list);

    static const unsigned char bytes[] = "\xef\xbb\xbf" "中😀\r\n\0\x1a";
    write_fixture(name, bytes, 3);
    limit = 3;
    assert(lite_fs_read_utf8(&s, &error, &file, &limit) && s->len == 3 && !memcmp(s->data, bytes, 3));
    lite_release(s);
    write_fixture(name, bytes, sizeof(bytes)-1);
    check_files(&file, &dir);
    DWORD before, after;
    assert(GetProcessHandleCount(GetCurrentProcess(), &before));
    for (int i = 0; i < 64; ++i) check_files(&file, &dir);
    assert(GetProcessHandleCount(GetCurrentProcess(), &after) && after == before);

    HANDLE lock = CreateFileW(name, GENERIC_READ, 0, NULL, OPEN_EXISTING, 0, NULL);
    assert(lock != INVALID_HANDLE_VALUE);
    assert(!lite_fs_read_utf8(&s, &error, &file, &limit) && error.tag == FS_DENIED);
    assert(error.value == ERROR_SHARING_VIOLATION);
    assert(CloseHandle(lock));

    uint8_t reparse = 2;
    assert(lite_fs_is_reparse_point(&reparse, &error, &file) && !reparse);
    LitePath link = parse("alias"), folder = parse("folder"), junction = parse("junction");
    assert(CreateHardLinkW(L"alias", name, NULL));
    LiteString *alias, *other;
    assert(lite_fs_file_identity(&s, &error, &file));
    assert(lite_fs_file_identity(&alias, &error, &link) && lite_equal(s, alias));
    assert(lite_fs_file_identity(&other, &error, &folder) && !lite_equal(s, other));
    lite_release(s);
    lite_release(alias);
    lite_release(other);
    assert(lite_fs_is_reparse_point(&reparse, &error, &junction) && reparse == 1);
    assert(lite_fs_read_dir(&list, &error, &folder) && !lite_list_count(list));
    lite_list_release(list);
    assert(lite_fs_read_dir(&list, &error, &dir));
    LiteListView view;
    lite_list_view(&view, list);
    const LiteDirEntry *entries = view.data;
    assert(view.count == 4);
    int found = 0;
    for (size_t i = 0; i < view.count; ++i) {
        LiteString *entry = entries[i].name;
        int32_t kind = entries[i].kind;
        if (equals(entry, "甲 😀.lite") && kind == ENTRY_FILE) found |= 1;
        if (equals(entry, "folder") && kind == ENTRY_DIRECTORY) found |= 2;
        if (equals(entry, "junction") && kind == ENTRY_REPARSE) found |= 4;
        if (equals(entry, "alias") && kind == ENTRY_FILE) found |= 8;
    }
    assert(found == 15);
    lite_list_release(list);
    assert(DeleteFileW(L"alias"));
    lite_release(link.text);
    lite_release(folder.text);
    lite_release(junction.text);

    const char *invalid[] = {"a\xff" "b", "a\xf0\x90", "a\xe0\x80\x80", "a\xed\xa0\x80",
                             "a\xf4\x90\x80\x80", "a\xe1\x80X", "a\xc0\x80"};
    const int ends[] = {2, 3, 2, 2, 2, 3, 2};
    for (size_t i = 0; i < _countof(invalid); ++i) {
        limit = (int32_t)strlen(invalid[i]);
        write_fixture(name, invalid[i], limit);
        s = NULL;
        assert(!lite_fs_read_utf8(&s, &error, &file, &limit) && !s && error.tag == FS_INVALID_UTF8);
        assert(error.value == 1 && error.end == ends[i] && error.input_length == limit);
        assert(lite_fs_read_bytes(&list, &error, &file, &limit));
        lite_list_view(&view, list);
        assert(view.count == (size_t)limit && !memcmp(view.data, invalid[i], limit));
        lite_list_release(list);
    }
    static const char large[65537] = {0};
    write_fixture(name, large, sizeof(large));
    limit = sizeof(large);
    assert(lite_fs_read_utf8(&s, &error, &file, &limit) && s->len == sizeof(large));
    lite_release(s);
    assert(DeleteFileW(name));
    lite_release(file.text);
    lite_release(dir.text);
}

int wmain(int argc, wchar_t **argv) {
#ifdef LITE_TEST
    assert(!atexit(lite_report));
#endif
    if (argc == 2 && !wcscmp(argv[1], L"bad")) {
        wchar_t bad[] = {0xd800, 0};
        wchar_t *args[] = {L"test", L"private", bad};
        (void)lite_args(3, args);
        return 99;
    }
    LiteList *args = lite_args(1, argv);
    assert(!lite_list_count(args));
    lite_list_release(args);
    args = lite_args(argc, argv);
    const char *expected[] = {"", "two words", "a\"b", "a\\b\\", "--", "-flag", "中😀"};
    LiteListView view;
    lite_list_view(&view, args);
    assert(view.count == _countof(expected));
    for (size_t i = 0; i < view.count; ++i)
        assert(equals(((LiteString *const *)view.data)[i], expected[i]));
    lite_list_release(args);
    paths();
    files();
    return 0;
}
