/* Independent Win32/MSVC counterpart. No Lite runtime or process bindings. */
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stdint.h>
#include <stdio.h>
#include <wchar.h>

static void emit(DWORD stream, const void *data, DWORD size) {
    DWORD n;
    if (!WriteFile(GetStdHandle(stream), data, size, &n, NULL) || n != size) ExitProcess(90);
}

static int echo(int argc, wchar_t **argv) {
    for (int i = 2; i < argc; ++i) {
        char data[256], length[24];
        int n = WideCharToMultiByte(CP_UTF8, WC_ERR_INVALID_CHARS, argv[i], -1,
                                    data, sizeof(data), NULL, NULL);
        if (!n) return 91;
        int used = sprintf_s(length, sizeof(length), "%d ", n-1);
        emit(STD_OUTPUT_HANDLE, length, (DWORD)used);
        data[n-1] = '\n';
        emit(STD_OUTPUT_HANDLE, data, (DWORD)n);
    }
    for (int i = 0; i < 4096; ++i) {
        emit(STD_OUTPUT_HANDLE, "0123456789abcdef\n", 17);
        emit(STD_ERROR_HANDLE, "fedcba9876543210\n", 17);
    }
    return 7;
}

static int duplex(void) {
    unsigned char data[4096];
    for (unsigned i = 0; i < sizeof(data); ++i) data[i] = (unsigned char)i;
    /* Fill both pipes before accepting any of the 1 MiB input. */
    for (int i = 0; i < 64; ++i) {
        emit(STD_ERROR_HANDLE, data, sizeof(data));
        emit(STD_OUTPUT_HANDLE, data, sizeof(data));
    }
    DWORD n, total = 0;
    while (ReadFile(GetStdHandle(STD_INPUT_HANDLE), data, sizeof(data), &n, NULL) && n) {
        for (DWORD i = 0; i < n; ++i)
            if (data[i] != (unsigned char)(255 - ((total+i) & 255))) return 92;
        total += n;
        emit(STD_OUTPUT_HANDLE, data, n);
    }
    return total == 1048576 ? 0 : 93;
}

static int context(int argc, wchar_t **argv) {
    wchar_t cwd[32768], value[100];
    if (argc != 6 || !GetCurrentDirectoryW(32768, cwd) || wcscmp(cwd, argv[2])) return 94;
    if (GetEnvironmentVariableW(L"A21_PARENT", value, 100) ||
        GetLastError() != ERROR_ENVVAR_NOT_FOUND) return 95;
    SetLastError(ERROR_SUCCESS);
    if (GetEnvironmentVariableW(L"A21_EMPTY", value, 100) || GetLastError()) return 96;
    if (!GetEnvironmentVariableW(L"A21_中", value, 100) || wcscmp(value, L"=😀 工具")) return 97;
    /* The parent's inheritable event must not be present here. */
    HANDLE ready = OpenEventW(EVENT_MODIFY_STATE, FALSE, argv[3]);
    HANDLE closed = OpenEventW(SYNCHRONIZE, FALSE, argv[4]);
    if (!ready || !closed || !SetEvent(ready) || WaitForSingleObject(closed, 5000) != WAIT_OBJECT_0)
        return 106;
    CloseHandle(ready);
    CloseHandle(closed);
    if (OpenEventW(SYNCHRONIZE, FALSE, argv[5]) || GetLastError() != ERROR_FILE_NOT_FOUND) return 98;
    return 0;
}

static int descendant(wchar_t **argv, int inherit) {
    wchar_t line[64];
    wcscpy_s(line, 64, !wcscmp(argv[1], L"late") ? L"worker finish" : L"worker hold");
    STARTUPINFOW si = {0};
    si.cb = sizeof(si);
    if (inherit) {
        si.dwFlags = STARTF_USESTDHANDLES;
        si.hStdInput = GetStdHandle(STD_INPUT_HANDLE);
        si.hStdOutput = GetStdHandle(STD_OUTPUT_HANDLE);
        si.hStdError = GetStdHandle(STD_ERROR_HANDLE);
    }
    PROCESS_INFORMATION pi;
    if (!CreateProcessW(argv[0], line, NULL, NULL, inherit, CREATE_NO_WINDOW, NULL, NULL, &si, &pi))
        return 99;
    emit(STD_OUTPUT_HANDLE, &pi.dwProcessId, sizeof(pi.dwProcessId));
    CloseHandle(pi.hThread);
    CloseHandle(pi.hProcess);
    return 13;
}

int wmain(int argc, wchar_t **argv) {
    if (argc < 2) return 100;
    if (!wcscmp(argv[1], L"echo")) return echo(argc, argv);
    if (!wcscmp(argv[1], L"duplex")) return duplex();
    if (!wcscmp(argv[1], L"context")) return context(argc, argv);
    if (!wcscmp(argv[1], L"wide")) ExitProcess(0xf1234567u);
    if (!wcscmp(argv[1], L"hold")) { Sleep(30000); return 101; }
    if (!wcscmp(argv[1], L"tree") || !wcscmp(argv[1], L"late")) return descendant(argv, TRUE);
    if (!wcscmp(argv[1], L"detached")) return descendant(argv, FALSE);
    if (!wcscmp(argv[1], L"finish")) {
        Sleep(100);
        emit(STD_ERROR_HANDLE, "late", 4);
        return 14;
    }
    if (!wcscmp(argv[1], L"flood")) {
        char bytes[4096] = {0};
        for (;;) {
            for (int i = 0; i < 64; ++i) emit(STD_OUTPUT_HANDLE, bytes, sizeof(bytes));
            Sleep(1);
        }
    }
    if (!wcscmp(argv[1], L"inherit")) {
        wchar_t value[32];
        return GetEnvironmentVariableW(L"A21_PARENT", value, 32) &&
               !wcscmp(value, L"private-a21-marker") ? 0 : 102;
    }
    if (!wcscmp(argv[1], L"empty")) {
        wchar_t value[32];
        return !GetEnvironmentVariableW(L"A21_PARENT", value, 32) &&
               GetLastError() == ERROR_ENVVAR_NOT_FOUND ? 0 : 103;
    }
    if (!wcscmp(argv[1], L"eof")) {
        DWORD n;
        char byte;
        return !ReadFile(GetStdHandle(STD_INPUT_HANDLE), &byte, 1, &n, NULL) &&
               GetLastError() == ERROR_BROKEN_PIPE ? 0 : 104;
    }
    return 105;
}
