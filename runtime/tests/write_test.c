/* Every assertion is an external observation. No private writer layout. */
#include "../write.h"

#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

static const int32_t create_new = WRITE_NEW, replace = WRITE_REPLACE;
static LiteWriteError failure;

static LitePath path(const wchar_t *name) {
    LiteString *s = lite_platform_string(name);
    LitePath result = {0};
    int32_t error;
    assert(s && lite_fs_parse(&result, &error, &s));
    lite_release(s);
    return result;
}

static LitePath join(LitePath dir, const wchar_t *name) {
    LiteString *s = lite_platform_string(name);
    LitePath result = {0};
    int32_t error;
    assert(s && lite_fs_join(&result, &error, &dir, &s));
    lite_release(s);
    return result;
}

static wchar_t *wide(LitePath p) {
    LiteFsError error;
    wchar_t *name = lite_fs_native_path(&p, &error);
    assert(name);
    return name;
}

static void expect(LitePath file, const void *data, DWORD size) {
    wchar_t *name = wide(file);
    HANDLE h = CreateFileW(name, GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING, 0, NULL);
    lite_free(name);
    assert(h != INVALID_HANDLE_VALUE);
    unsigned char bytes[64];
    DWORD got = 0;
    assert(size < sizeof(bytes) && ReadFile(h, bytes, sizeof(bytes), &got, NULL));
    assert(got == size && !memcmp(data, bytes, size));
    assert(CloseHandle(h));
}

static void put(LitePath file, const char *value) {
    LiteResource writer;
    assert(lite_fs_begin_write(&writer, &failure, &file, &replace));
    assert(lite_fs_write_bytes(&failure, &writer, &(LiteListView){value, strlen(value)}));
    assert(lite_fs_commit(&failure, &writer) && !writer.handle);
}

static void hash_is(LiteString *s, const char *hex) {
    assert(s->len == 64 && !memcmp(s->data, hex, 64));
    lite_release(s);
}

static void bytes_and_hash(void) {
    LitePath file = path(L"数据 😀.bin");
    LiteResource w;
    LiteFsError error;
    LiteString *hash;
    const unsigned char raw[] = {0xef, 0xbb, 0xbf, 'A', '\r', '\n', 0, 0xff};
    LiteString *s = lite_owned(&(LiteView){raw, 7});
    assert(lite_fs_text_digest(&hash, &error, &s));
    hash_is(hash, "3fea390fcc80cb0897f616ae3d9c7b688fd48d35e44677ab7528015f5abf179d");
    assert(lite_fs_begin_write(&w, &failure, &file, &create_new));
    assert(lite_fs_write_utf8(&failure, &w, &s));
    lite_release(s);
    assert(lite_fs_write_bytes(&failure, &w, &(LiteListView){NULL, 0}));
    assert(lite_fs_write_bytes(&failure, &w, &(LiteListView){raw+7, 1}));
    assert(GetFileAttributesW(L"数据 😀.bin") == INVALID_FILE_ATTRIBUTES);
    assert(lite_fs_commit(&failure, &w) && !w.handle);
    expect(file, raw, 8);
    assert(lite_fs_file_digest(&hash, &error, &file));
    hash_is(hash, "6567b85f9569986fa5605c772a10b2061b3d7214648a6cd7d1fc6f110501b9d9");

    LiteList *list = NULL;
    int32_t counts[] = {0, 3, 8, 100, INT32_MAX};
    for (size_t i = 0; i < _countof(counts); ++i) {
        assert(lite_fs_read_prefix(&list, &error, &file, &counts[i]));
        LiteListView view;
        lite_list_view(&view, list);
        assert(view.count == (counts[i] < 8 ? (uint64_t)counts[i] : 8));
        if (view.count) assert(!memcmp(view.data, raw, view.count));
        lite_list_release(list);
    }
    list = NULL;
    int32_t limit = -1;
    assert(!lite_fs_read_prefix(&list, &error, &file, &limit) && !list && error.tag == FS_INVALID_LIMIT);
    limit = 7;
    assert(!lite_fs_read_bytes(&list, &error, &file, &limit) && !list && error.tag == FS_TOO_LARGE);
    limit = 8;
    s = NULL;
    assert(!lite_fs_read_utf8(&s, &error, &file, &limit) && !s && error.tag == FS_INVALID_UTF8);
    assert(error.value == 7 && error.end == 8 && error.input_length == 8);

    unsigned char *many = lite_alloc(200001);
    memset(many, 'X', 200001);
    assert(lite_fs_begin_write(&w, &failure, &file, &replace));
    assert(lite_fs_write_bytes(&failure, &w, &(LiteListView){many, 200001}));
    lite_free(many);
    expect(file, raw, 8);
    assert(lite_fs_commit(&failure, &w));
    assert(lite_fs_file_digest(&hash, &error, &file));
    hash_is(hash, "a0d72bf0b16c9250772038b758775b2ac1c196425c99405bbc2ec4ea558e4523");
    put(file, "");
    assert(lite_fs_file_digest(&hash, &error, &file));
    hash_is(hash, "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
    assert(DeleteFileW(L"数据 😀.bin"));
    lite_release(file.text);
}

static LiteString *generation(LitePath file) {
    LiteFsError error;
    LiteString *s;
    assert(lite_fs_generation(&s, &error, &file));
    return s;
}

static void test_lock_in_child(void) {
    wchar_t exe[32768], args[] = L"write_test.exe contend";
    assert(GetModuleFileNameW(NULL, exe, _countof(exe)));
    STARTUPINFOW si = {sizeof(si)};
    PROCESS_INFORMATION pi;
    assert(CreateProcessW(exe, args, NULL, NULL, FALSE, 0, NULL, NULL, &si, &pi));
    assert(WaitForSingleObject(pi.hProcess, 15000) == WAIT_OBJECT_0);
    DWORD code;
    assert(GetExitCodeProcess(pi.hProcess, &code) && code == 42);
    assert(CloseHandle(pi.hThread) && CloseHandle(pi.hProcess));
}

static void publish_files(void) {
    LitePath file = path(L"current.json"), alias = path(L"./sub/../CURRENT.json");
    LitePath other = path(L"other"), missing = path(L"missing/manifest");
    LiteResource first, second, guard, contender = {0};
    LiteString *old = generation(missing);
    assert(!old->len);
    lite_release(old);
    assert(!lite_fs_begin_write(&contender, &failure, &missing, &replace) && !contender.handle);
    old = generation(file);
    assert(!old->len);
    lite_release(old);
    assert(lite_fs_lock(&guard, &failure, &file));
    assert(!lite_fs_lock(&contender, &failure, &alias) && !contender.handle);
    assert(failure.stage == WRITE_LOCK && failure.code == ERROR_LOCK_VIOLATION);
    assert(lite_fs_lock(&contender, &failure, &other));
    lite_fs_drop_lock(&contender);
    assert(!contender.handle);
    assert(lite_fs_begin_write(&first, &failure, &file, &create_new));
    assert(lite_fs_begin_write(&second, &failure, &alias, &create_new));
    assert(lite_fs_write_bytes(&failure, &first, &(LiteListView){"one", 3}));
    assert(lite_fs_write_bytes(&failure, &second, &(LiteListView){"two", 3}));
    assert(lite_fs_commit(&failure, &first));
    assert(!lite_fs_commit(&failure, &second) && !second.handle);
    assert(failure.stage == WRITE_PUBLISH && failure.state == WRITE_NOT_PUBLISHED);
    expect(file, "one", 3);
    test_lock_in_child();
    assert(lite_fs_unlock(&failure, &guard) && !guard.handle);

    old = generation(file);
    LiteString *again = generation(alias);
    assert(old->len && lite_equal(old, again));
    lite_release(again);
    assert(lite_fs_lock(&guard, &failure, &alias));
    assert(lite_fs_begin_write(&first, &failure, &file, &replace));
    assert(lite_fs_write_bytes(&failure, &first, &(LiteListView){"incomplete", 10}));
    assert(lite_fs_abort(&failure, &first) && !first.handle);
    assert(!lite_fs_commit(&failure, &first));
    assert(lite_fs_begin_write(&first, &failure, &file, &replace));
    lite_fs_drop_writer(&first);
    lite_fs_drop_writer(&first);
    expect(file, "one", 3);

    HANDLE busy = CreateFileW(L"current.json", GENERIC_READ, FILE_SHARE_READ, NULL, OPEN_EXISTING, 0, NULL);
    assert(busy != INVALID_HANDLE_VALUE);
    assert(lite_fs_begin_write(&first, &failure, &file, &replace));
    assert(!lite_fs_commit(&failure, &first) && failure.state == WRITE_NOT_PUBLISHED);
    assert(CloseHandle(busy));
    expect(file, "one", 3);
    again = generation(file);
    assert(lite_equal(old, again));
    lite_release(again);
    put(file, "one");
    assert(lite_fs_unlock(&failure, &guard));
    assert(lite_fs_lock(&guard, &failure, &file));
    again = generation(file);
    assert(!lite_equal(old, again)); /* An older caller must decline to publish. */
    lite_release(old);
    lite_release(again);
    lite_fs_drop_lock(&guard);
    assert(CreateHardLinkW(L"alias", L"current.json", NULL));
    assert(!lite_fs_lock(&guard, &failure, &file));
    assert(lite_fs_begin_write(&first, &failure, &file, &replace));
    assert(!lite_fs_commit(&failure, &first) && failure.code == ERROR_TOO_MANY_LINKS);
    expect(file, "one", 3);
    assert(DeleteFileW(L"alias") && DeleteFileW(L"current.json"));
    lite_release(other.text);
    lite_release(alias.text);
    lite_release(file.text);
    lite_release(missing.text);
}

static LitePath make_temp(LiteResource *slot) {
    LitePath here = path(L"."), result;
    LiteString *prefix = lite_platform_string(L"临时 😀-");
    assert(lite_fs_create_temp_dir_in(slot, &failure, &here, &prefix));
    lite_fs_temp_path(&result, slot);
    lite_release(here.text);
    lite_release(prefix);
    return result;
}

static void temp_success(void) {
    LiteResource work, second;
    LitePath dir = make_temp(&work), other = make_temp(&second), kept;
    wchar_t *name = wide(dir), *second_name = wide(other);
    assert(!lite_equal(dir.text, other.text));
    LitePath nested = join(dir, L"nested"), deep = join(nested, L"deep");
    LitePath file = join(deep, L"result"), marker = join(dir, L"marker");
    LitePath cwd = path(L"result");
    put(cwd, "untouched");
    assert(lite_fs_ensure_directory(&failure, &deep));
    assert(lite_fs_ensure_directory(&failure, &deep));
    put(file, "result");
    expect(cwd, "untouched", 9);
    expect(file, "result", 6);
    assert(DeleteFileW(L"result"));
    lite_release(cwd.text);
    put(marker, "other");
    assert(!lite_fs_ensure_directory(&failure, &marker));
    assert(lite_fs_close_temp_dir(&failure, &work) && !work.handle);
    lite_fs_drop_temp_dir(&work);
    assert(GetFileAttributesW(name) == INVALID_FILE_ATTRIBUTES);
    assert(lite_fs_keep_temp_dir(&kept, &failure, &second) && !second.handle);
    assert(lite_equal(kept.text, other.text));
    lite_fs_drop_temp_dir(&second);
    assert(RemoveDirectoryW(second_name));
    lite_free(name);
    lite_free(second_name);
    lite_release(kept.text);
    lite_release(other.text);
    lite_release(dir.text);
    lite_release(nested.text);
    lite_release(deep.text);
    lite_release(file.text);
    lite_release(marker.text);
    dir = make_temp(&work);
    name = wide(dir);
    lite_fs_drop_temp_dir(&work);
    assert(!work.handle && GetFileAttributesW(name) == INVALID_FILE_ATTRIBUTES);
    lite_free(name);
    lite_release(dir.text);
}

static void long_path(void) {
    LiteResource work;
    LitePath dir = make_temp(&work);
    for (int i = 0; i < 8; ++i) {
        LitePath next = join(dir, L"长目录-012345678901234567890123456789");
        lite_release(dir.text);
        dir = next;
    }
    assert(lite_fs_ensure_directory(&failure, &dir));
    LitePath file = join(dir, L"manifest");
    put(file, "before");
    put(file, "after");
    expect(file, "after", 5);
    assert(lite_fs_close_temp_dir(&failure, &work));
    lite_release(dir.text);
    lite_release(file.text);
}

/* Simulate an external replacement while retaining the original handle. */
static void swapped(void) {
    LiteResource work;
    LitePath dir = make_temp(&work), marker = join(dir, L"foreign");
    wchar_t *name = wide(dir), *foreign = wide(marker);
    assert(MoveFileW(name, L"original"));
    assert(CreateDirectoryW(name, NULL));
    put(marker, "foreign");
    assert(!lite_fs_close_temp_dir(&failure, &work) && !work.handle);
    assert(failure.stage == WRITE_PATH && failure.code == ERROR_FILE_INVALID);
    expect(marker, "foreign", 7);
    assert(DeleteFileW(foreign) && RemoveDirectoryW(name) && RemoveDirectoryW(L"original"));
    lite_free(foreign);
    lite_free(name);
    lite_release(marker.text);
    lite_release(dir.text);
}

static DWORD WINAPI finish_read(LPVOID reader) {
    Sleep(50);
    return CloseHandle(reader) ? 0 : GetLastError();
}

static void transient_reader(void) {
    LiteResource work;
    LitePath dir = make_temp(&work), file = join(dir, L"finishing.exe");
    wchar_t *name = wide(dir), *entry = wide(file);
    put(file, "recently linked");
    HANDLE reader = CreateFileW(entry, GENERIC_READ, FILE_SHARE_READ,
                                NULL, OPEN_EXISTING, 0, NULL);
    assert(reader != INVALID_HANDLE_VALUE);
    HANDLE task = CreateThread(NULL, 0, finish_read, reader, 0, NULL);
    assert(task != NULL);
    assert(lite_fs_close_temp_dir(&failure, &work));
    assert(WaitForSingleObject(task, 5000) == WAIT_OBJECT_0);
    DWORD code;
    assert(GetExitCodeThread(task, &code) && code == 0 && CloseHandle(task));
    assert(!work.handle && GetFileAttributesW(name) == INVALID_FILE_ATTRIBUTES);
    lite_free(entry);
    lite_free(name);
    lite_release(file.text);
    lite_release(dir.text);
}

enum { BUSY, HARD_LINK, JUNCTION };

static void unsafe_child(int kind) {
    LiteResource work;
    LitePath dir = make_temp(&work), file = join(dir, L"entry"), marker = join(dir, L"marker");
    wchar_t *name = wide(dir), *entry = wide(file), *saved = wide(marker);
    put(marker, "keep");
    HANDLE busy = NULL;
    if (kind == BUSY) {
        put(file, "busy");
        busy = CreateFileW(entry, GENERIC_WRITE, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                           NULL, OPEN_EXISTING, 0, NULL);
        assert(busy != INVALID_HANDLE_VALUE);
    } else if (kind == HARD_LINK) {
        assert(CreateHardLinkW(entry, L"external\\sentinel", NULL));
    } else {
        assert(MoveFileW(L"junction", entry));
        LitePath child = join(file, L"sentinel");
        LiteResource slot = {0};
        assert(!lite_fs_begin_write(&slot, &failure, &child, &replace) && !slot.handle);
        assert(!lite_fs_lock(&slot, &failure, &child) && !slot.handle);
        assert(!lite_fs_ensure_directory(&failure, &file));
        lite_release(child.text);
    }
    LitePath manifest = path(L"manifest");
    put(manifest, "published");
    LiteString *published = generation(manifest);
    assert(!lite_fs_close_temp_dir(&failure, &work) && !work.handle);
    assert(failure.stage == WRITE_CLEANUP);
    expect(manifest, "published", 9);
    LiteString *after = generation(manifest);
    assert(lite_equal(after, published));
    lite_release(after);
    lite_release(published);
    lite_release(manifest.text);
    assert(DeleteFileW(L"manifest"));
    expect(marker, "keep", 4);
    if (busy) assert(CloseHandle(busy));
    if (kind == JUNCTION) assert(MoveFileW(entry, L"junction"));
    else assert(DeleteFileW(entry));
    assert(DeleteFileW(saved) && RemoveDirectoryW(name));
    lite_free(name);
    lite_free(entry);
    lite_free(saved);
    lite_release(marker.text);
    lite_release(file.text);
    lite_release(dir.text);
}

static DWORD handles(void) {
    DWORD count;
    assert(GetProcessHandleCount(GetCurrentProcess(), &count));
    return count;
}

int main(int argc, char **argv) {
    SetErrorMode(SEM_NOGPFAULTERRORBOX | SEM_FAILCRITICALERRORS);
    if (argc == 2 && !strcmp(argv[1], "contend")) {
        LitePath file = path(L"CURRENT.JSON");
        LiteResource guard = {0};
        int ok = !lite_fs_lock(&guard, &failure, &file) && failure.code == ERROR_LOCK_VIOLATION;
        lite_release(file.text);
        return ok ? 42 : 1;
    }
    assert(argc == 1);
    LitePath here = path(L".");
    LiteResource slot = {0};
    LiteString *prefix = lite_platform_string(L"..\\escape");
    assert(!lite_fs_create_temp_dir_in(&slot, &failure, &here, &prefix) && !slot.handle);
    lite_release(prefix);
    lite_release(here.text);

    bytes_and_hash();
    publish_files();
    temp_success();
    long_path();
    swapped();
    transient_reader();
    unsafe_child(BUSY);
    unsafe_child(HARD_LINK);
    unsafe_child(JUNCTION);
    DWORD before = handles();
    for (int i = 0; i < 8; ++i) {
        temp_success();
        unsafe_child(BUSY);
        LitePath file = path(L"lock");
        assert(lite_fs_lock(&slot, &failure, &file));
        lite_fs_drop_lock(&slot);
        assert(lite_fs_begin_write(&slot, &failure, &file, &create_new));
        lite_fs_drop_writer(&slot);
        lite_release(file.text);
    }
    DWORD after = handles();
    assert(before == after);
    printf("bytes hashes generation race locks temp replacement busy hardlink junction handles=%lu/%lu\n",
           before, after);
#ifdef LITE_TEST
    lite_report();
#endif
    return 0;
}
