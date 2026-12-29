"""Win64 build observer. Only debugs the process tree created by run().

Use per-thread hardware execution breakpoints, never edit instructions. At the
return site of each NT open, resolve the actual successful handle, including
relative opens and redirects. Keep image loads separately (the loader can map
images before user code runs). This observes ordinary Win32/x64 builds, not
hostile code issuing direct syscalls or a machine-wide security boundary.
"""

import ctypes as c
from ctypes import wintypes as w
import json
from pathlib import Path
import subprocess
import time

kernel = c.WinDLL("kernel32", use_last_error=True)
nt = c.WinDLL("ntdll")
PTR = c.c_void_p
U64 = c.c_uint64
DWORD = w.DWORD
if c.sizeof(PTR) != 8:
    raise OSError("A32 requires x64 Python")


def api(name, *types, result=w.BOOL):
    fn = getattr(kernel, name)
    fn.argtypes, fn.restype = types, result
    return fn


wait = api("WaitForDebugEvent", PTR, DWORD)
resume = api("ContinueDebugEvent", DWORD, DWORD, DWORD)
get_context = api("GetThreadContext", PTR, PTR)
set_context = api("SetThreadContext", PTR, PTR)
read_mem = api("ReadProcessMemory", PTR, PTR, PTR, c.c_size_t, PTR)
duplicate = api("DuplicateHandle", PTR, PTR, PTR, PTR, DWORD, w.BOOL, DWORD)
final_path = api("GetFinalPathNameByHandleW", PTR, PTR, DWORD, DWORD, result=DWORD)
file_info = api("GetFileInformationByHandleEx", PTR, DWORD, PTR, DWORD)
close = api("CloseHandle", PTR)
job_create = api("CreateJobObjectW", PTR, PTR, result=PTR)
job_add = api("AssignProcessToJobObject", PTR, PTR)
job_kill = api("TerminateJobObject", PTR, DWORD)
process_open = api("OpenProcess", DWORD, w.BOOL, DWORD, result=PTR)
get_type = api("GetFileType", PTR, result=DWORD)
wow64 = api("IsWow64Process", PTR, PTR)
query = nt.NtQueryInformationProcess
query.argtypes = (PTR, DWORD, PTR, DWORD, PTR)
query.restype = w.LONG
ENTRY = tuple(c.cast(getattr(nt, name), PTR).value for name in ("NtCreateFile", "NtOpenFile"))


def check(ok):
    if not ok:
        raise c.WinError(c.get_last_error())
    return ok


def path_of(handle):
    if get_type(handle) != 1:  # FILE_TYPE_DISK
        return None
    buf = c.create_unicode_buffer(32768)
    n = check(final_path(handle, buf, len(buf), 0))
    if n >= len(buf):
        raise OSError("truncated handle path")
    return buf.value.removeprefix("\\\\?\\")


def resolved(process, value):
    handle = PTR()
    check(duplicate(process, value, -1, c.byref(handle), 0, False, 2))
    try:
        path = path_of(handle)
        # FILE_ID_INFO survives the staging-file rename on fs.Commit.
        info = c.create_string_buffer(24)
        ident = info.raw.hex() if path and file_info(handle, 18, info, len(info)) else None
        return path, ident
    finally:
        close(handle)


def read(process, address, size=8):
    data = c.create_string_buffer(size)
    check(read_mem(process, address, data, size, None))
    return int.from_bytes(data.raw, "little")


def command(process):
    # ProcessCommandLineInformation returns a native UNICODE_STRING.
    buf = c.create_string_buffer(65552)
    status = query(process, 60, buf, len(buf), None)
    if status:
        raise OSError(f"command line unavailable: NTSTATUS {status:#x}")
    return c.wstring_at(PTR.from_buffer(buf, 8).value, w.WORD.from_buffer(buf).value // 2)


def parent_pid(process):
    info = (U64 * 6)()
    if query(process, 0, info, c.sizeof(info), None):
        raise OSError("cannot determine process parent")
    return info[5]


def arguments(raw):
    parse = c.WinDLL("shell32").CommandLineToArgvW
    parse.restype, parse.argtypes = c.POINTER(w.LPWSTR), [w.LPCWSTR, PTR]
    count = c.c_int()
    ptr = check(parse(raw, c.byref(count)))
    try:
        return ptr[:count.value]
    finally:
        api("LocalFree", PTR, result=PTR)(ptr)


class Context:
    # Offsets from the AMD64 CONTEXT in winnt.h. Select control, integer
    # and debug registers. CONTEXT requires 16-byte alignment.
    def __init__(self, thread):
        self.storage = c.create_string_buffer(1232 + 15)
        self.ptr = (c.addressof(self.storage) + 15) & ~15
        self.thread = thread
        DWORD.from_address(self.ptr + 48).value = 0x100013
        check(get_context(thread, self.ptr))
        self.reg = (U64 * 32).from_address(self.ptr)

    def arm(self, ret=0):
        self.reg[9:13] = [*ENTRY, ret, 0]  # Dr0..3
        self.reg[13] = 0  # Dr6
        self.reg[14] = 0x15 if ret else 0x5  # Dr7: local execute breakpoints
        DWORD.from_address(self.ptr + 68).value |= 0x10000  # resume flag
        check(set_context(self.thread, self.ptr))


class Observer:
    def __init__(self, log, allowed, policy):
        self.log = log
        self.policy = policy
        self.allowed = {Path(x).resolve() for x in allowed}
        self.processes = {}
        self.threads = {}
        self.initial = set()
        self.pending = {}
        self.records = []

    def record(self, pid, kind, **fields):
        row = dict(pid=pid, kind=kind, **fields)
        self.log.write(json.dumps(row) + "\n")
        self.records.append(row)
        if self.policy:
            self.policy(row)

    def event(self, data):
        # DEBUG_EVENT union starts at offset 16 on Win64.
        kind, pid, tid = (DWORD * 3).from_buffer(data)
        info = (U64 * 12).from_buffer(data, 16)
        if kind in (3, 6):  # CREATE_PROCESS, LOAD_DLL
            try:
                path = path_of(info[0]) if info[0] else None
            finally:
                if info[0]:
                    close(info[0])
            if kind == 6:
                self.record(pid, "image", path=path)
                return
            proc = check(process_open(0x1010 | 0x40, False, pid))
            self.processes[pid] = proc
            raw = command(proc)
            self.record(pid, "start", path=path, command=raw, argv=arguments(raw), parent=parent_pid(proc))
            if not path or Path(path).resolve() not in self.allowed:
                raise ValueError(f"unexpected process: {path}")
            wow = w.BOOL()
            check(wow64(proc, c.byref(wow)))
            if wow.value:
                raise OSError(f"non-x64 image: {path}")
            self.initial.add(pid)
        if kind in (2, 3):  # CREATE_THREAD, CREATE_PROCESS
            self.threads[tid] = thread = info[2] if kind == 3 else info[0]
            Context(thread).arm()
        elif kind in (4, 5):  # EXIT_THREAD, EXIT_PROCESS
            self.threads.pop(tid)
            if self.pending.pop(tid, None):
                raise OSError("unfinished file operation")
            if kind == 5:
                self.record(pid, "exit", code=info[0] & 0xffffffff)
                close(self.processes.pop(pid))
        elif kind == 1:  # EXCEPTION
            code = info[0] & 0xffffffff
            if code == 0x80000003 and pid in self.initial:
                self.initial.remove(pid)
            elif code == 0x80000004:
                self.step(pid, tid)
            else:
                self.record(pid, "exception", code=code)
                return 0x80010001  # DBG_EXCEPTION_NOT_HANDLED

    def step(self, pid, tid):
        ctx = Context(self.threads[tid])
        regs = ctx.reg
        proc = self.processes[pid]
        rip, rsp, rcx, rdx, rax = regs[31], regs[19], regs[16], regs[17], regs[15]
        if rip in ENTRY and tid not in self.pending:
            ret = read(proc, rsp)
            disposition = read(proc, rsp + 64, 4) if rip == ENTRY[0] else 1
            self.pending[tid] = ret, rcx, rdx & 0xffffffff, disposition
            ctx.arm(ret)
        elif tid in self.pending and rip == self.pending[tid][0]:
            _, dest, access, disposition = self.pending.pop(tid)
            if rax & 0x80000000 == 0:
                path, file_id = resolved(proc, read(proc, dest))
                if path:
                    self.record(pid, "open", path=path, file_id=file_id,
                                access=access, disposition=disposition)
            ctx.arm()
        else:
            raise OSError("unexpected debugger single step")


def run(argv, cwd, env, folder, allowed, timeout=300, policy=None):
    """Launch directly, journal the whole tree, and stop on observation gaps."""
    folder.mkdir()
    argv = list(map(str, argv))
    with (folder / "stdout").open("xb") as out, (folder / "stderr").open("xb") as err, \
            (folder / "events.jsonl").open("x", encoding="ascii", newline="\n") as log:
        observer = Observer(log, allowed, policy)
        job = check(job_create(None, None))
        child = None
        data = c.create_string_buffer(256)
        deadline = time.monotonic() + timeout
        try:
            child = subprocess.Popen(argv, cwd=cwd, env=env, stdin=subprocess.DEVNULL,
                                     stdout=out, stderr=err, creationflags=1)  # DEBUG_PROCESS
            # CREATE_PROCESS is pending, so the child has not run user code.
            handle = check(process_open(0x101, False, child.pid))
            try:
                check(job_add(job, handle))
            finally:
                close(handle)
            while True:
                if time.monotonic() > deadline:
                    raise TimeoutError(f"debugged build exceeded {timeout}s")
                if not wait(data, 500):
                    if c.get_last_error() == 121:
                        continue
                    check(False)
                _, pid, tid = (DWORD * 3).from_buffer(data)
                status = observer.event(data)
                check(resume(pid, tid, status or 0x10002))
                if not observer.processes:
                    break
            return child.wait(timeout=10), observer.records
        except BaseException:
            if child:
                job_kill(job, 2)
                child.kill()
                # Continue pending events so no suspended child survives or
                # contaminates the next trace on this debugger thread.
                if 'pid' in locals():
                    resume(pid, tid, 0x10002)
                while wait(data, 500):
                    kind, pid, tid = (DWORD * 3).from_buffer(data)
                    if kind in (3, 6):
                        close(PTR.from_buffer(data, 16))
                    resume(pid, tid, 0x10002)
                child.wait(timeout=10)
            raise
        finally:
            for handle in observer.processes.values():
                close(handle)
            close(job)
