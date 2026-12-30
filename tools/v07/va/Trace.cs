// External Win64 observer. Like tools/v06_bootstrap/wintrace.py this owns
// only a DEBUG_PROCESS tree. No code patching or machine-wide trace session.
using System;
using System.Collections.Generic;
using System.ComponentModel;
using System.Diagnostics;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using static System.Runtime.InteropServices.Marshal;

namespace LiteAudit {
public sealed class Event {
    public int seq {get;set;}
    public long ticks {get;set;}
    public int pid {get;set;}
    public int tid {get;set;}
    public string kind {get;set;}
    public string path {get;set;}
    public int parent {get;set;}
    public string command {get;set;}
    public string[] argv {get;set;}
    public string fileId {get;set;}
    public uint access {get;set;}
    public int disposition {get;set;}
    public long result {get;set;}
    public bool directory {get;set;}
    public bool stdin {get;set;}
}

internal sealed class Trace {
    const string K = "kernel32.dll";
    [DllImport(K, SetLastError=true, CharSet=CharSet.Unicode)]
    static extern bool CreateProcessW(string file, StringBuilder args, IntPtr pa, IntPtr ta,
        bool inherit, int flags, string env, string cwd, ref Startup si, out ProcessInfo pi);
    [StructLayout(LayoutKind.Sequential)]
    struct Startup {
        public int size;
        public IntPtr reserved, desktop, title;
        public int x,y,cx,cy,cols,rows,fill,flags;
        public short show, unused;
        public IntPtr bytes,input,output,error,attributes;
    }
    [StructLayout(LayoutKind.Sequential)]
    struct ProcessInfo { public IntPtr process, thread; public int pid, tid; }
    [DllImport(K, SetLastError=true)] static extern bool InitializeProcThreadAttributeList(IntPtr list,int count,int flags,ref IntPtr size);
    [DllImport(K, SetLastError=true)] static extern bool UpdateProcThreadAttribute(IntPtr list,int flags,IntPtr key,IntPtr value,IntPtr size,IntPtr prev,IntPtr ret);
    [DllImport(K)] static extern void DeleteProcThreadAttributeList(IntPtr list);
    [DllImport(K, SetLastError=true)] static extern bool DuplicateHandle(IntPtr src,IntPtr h,IntPtr dest,out IntPtr dst,int access,bool inherit,int flags);
    [DllImport(K)] static extern bool CloseHandle(IntPtr h);
    [DllImport("kernelbase.dll")] static extern bool CompareObjectHandles(IntPtr first,IntPtr second);
    [DllImport(K, SetLastError=true)] static extern IntPtr CreateJobObjectW(IntPtr attr,IntPtr name);
    [DllImport(K, SetLastError=true)] static extern bool AssignProcessToJobObject(IntPtr job,IntPtr proc);
    [DllImport(K)] static extern bool TerminateJobObject(IntPtr job,int code);
    [DllImport(K)] static extern bool TerminateProcess(IntPtr proc,int code);
    [DllImport(K, SetLastError=true)] static extern bool WaitForDebugEvent(IntPtr data,int ms);
    [DllImport(K, SetLastError=true)] static extern bool ContinueDebugEvent(int pid,int tid,uint status);
    [DllImport(K, SetLastError=true)] static extern bool GetThreadContext(IntPtr thread,IntPtr ctx);
    [DllImport(K, SetLastError=true)] static extern bool SetThreadContext(IntPtr thread,IntPtr ctx);
    [DllImport(K, SetLastError=true)] static extern bool ReadProcessMemory(IntPtr proc,IntPtr address,out long data,int size,IntPtr read);
    [DllImport(K, SetLastError=true)] static extern bool IsWow64Process(IntPtr proc,out bool wow);
    [DllImport(K, SetLastError=true)] static extern int GetFileType(IntPtr handle);
    [DllImport(K, SetLastError=true, CharSet=CharSet.Unicode)]
    static extern int GetFinalPathNameByHandleW(IntPtr h,StringBuilder buf,int size,int flags);
    [DllImport(K, SetLastError=true)] static extern bool GetFileInformationByHandleEx(IntPtr h,int kind,byte[] buf,int size);
    [DllImport("ntdll.dll")] static extern int NtQueryInformationProcess(IntPtr proc,int kind,IntPtr buffer,int size,IntPtr returned);
    [DllImport("ntdll.dll")] static extern int NtQueryObject(IntPtr handle,int kind,IntPtr buffer,int size,IntPtr returned);
    [DllImport(K, CharSet=CharSet.Unicode)] static extern int QueryDosDeviceW(string name,StringBuilder path,int length);
    [DllImport("shell32.dll", SetLastError=true, CharSet=CharSet.Unicode)] static extern IntPtr CommandLineToArgvW(string cmd,out int count);
    [DllImport(K)] static extern IntPtr LocalFree(IntPtr ptr);

    static void Check(bool ok) { if (!ok) throw new Win32Exception(GetLastWin32Error()); }
    static IntPtr Duplicate(IntPtr process,IntPtr handle,bool inherit=false) {
        Check(DuplicateHandle(process,handle,(IntPtr)(-1),out var copy,0,inherit,2));
        return copy;
    }
    static ProcessInfo Launch(string exe,string command,string env,string cwd,FileStream[] streams) {
        // Explicit handle list prevents other inheritable host handles leaking into the tree.
        IntPtr size = IntPtr.Zero;
        InitializeProcThreadAttributeList(IntPtr.Zero,1,0,ref size);
        var handles = new IntPtr[3];
        var list = AllocHGlobal(size);
        var data = AllocHGlobal(24);
        bool ready = false;
        try {
            Check(InitializeProcThreadAttributeList(list,1,0,ref size));
            ready = true;
            for(int i=0;i<3;i++) {
                handles[i] = Duplicate((IntPtr)(-1),streams[i].SafeFileHandle.DangerousGetHandle(),true);
                WriteIntPtr(data,i*8,handles[i]);
            }
            Check(UpdateProcThreadAttribute(list,0,(IntPtr)0x20002,data,(IntPtr)24,IntPtr.Zero,IntPtr.Zero));
            var si = new Startup { size=SizeOf<Startup>(), flags=0x100, input=handles[0],
                                   output=handles[1], error=handles[2], attributes=list };
            // DEBUG_PROCESS | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW
            Check(CreateProcessW(exe,new StringBuilder(command),IntPtr.Zero,IntPtr.Zero,true,
                                 0x08080401,env,cwd,ref si,out var pi));
            return pi;
        } finally {
            if (ready) DeleteProcThreadAttributeList(list);
            foreach (var h in handles) if (h!=IntPtr.Zero) CloseHandle(h);
            FreeHGlobal(data);
            FreeHGlobal(list);
        }
    }

    static string ObjectName(IntPtr handle) {
        var data=AllocHGlobal(65552);
        try {
            if(NtQueryObject(handle,1,data,65552,IntPtr.Zero)!=0) throw new IOException("Missing NT name");
            return PtrToStringUni(ReadIntPtr(data,8),(ushort)ReadInt16(data)/2);
        } finally { FreeHGlobal(data); }
    }
    static void Identify(IntPtr handle,Event e,bool file) {
        try {
            Check(handle!=IntPtr.Zero);
            int type = GetFileType(handle);
            // FILE_TYPE_UNKNOWN with NO_ERROR is a valid non-disk device.
            Check(type!=0 || GetLastWin32Error()==0);
            if (type!=1 && file) return; // pipes and character devices
            var path = new StringBuilder(32768);
            int n = GetFinalPathNameByHandleW(handle,path,path.Capacity,0);
            if(n<=0 || n>=path.Capacity) {
                string name=ObjectName(handle);
                // A raw volume handle has no filesystem path. Only permit
                // metadata queries on the system drive, never data access.
                string drive=Path.GetPathRoot(Environment.SystemDirectory).TrimEnd('\\');
                var device=new StringBuilder(32768);
                if(file && e.access==0x100080 && e.disposition==1 &&
                    QueryDosDeviceW(drive,device,device.Capacity)>0 && device.ToString()==name) {
                    e.path=drive+@"\";
                    e.directory=true;
                    e.fileId=name;
                    return;
                }
                throw new IOException("Missing final handle path for "+name+" access "+e.access+" pid "+e.pid);
            }
            e.path = path.ToString();
            if (e.path.StartsWith(@"\\?\",StringComparison.Ordinal)) e.path = e.path.Substring(4);
            if (file) {
                var bytes = new byte[24];
                if(!GetFileInformationByHandleEx(handle,18,bytes,24))
                    throw new Win32Exception(GetLastWin32Error(),"Missing file ID for "+e.path);
                e.fileId = Convert.ToHexString(bytes);
                if(!GetFileInformationByHandleEx(handle,1,bytes,24))
                    throw new Win32Exception(GetLastWin32Error(),"Missing file type for "+e.path);
                e.directory = bytes[21]!=0;
            }
        } finally { CloseHandle(handle); }
    }
    static void Describe(IntPtr process,Event e) {
        Check(IsWow64Process(process,out bool wow));
        if(wow) throw new IOException("Non-x64 image: "+e.path);
        var data = AllocHGlobal(65552);
        try {
            if (NtQueryInformationProcess(process,0,data,48,IntPtr.Zero)!=0) throw new IOException("Missing parent");
            e.parent = ReadInt32(data,40);
            if (NtQueryInformationProcess(process,60,data,65552,IntPtr.Zero)!=0) throw new IOException("Missing command");
            e.command = PtrToStringUni(ReadIntPtr(data,8),(ushort)ReadInt16(data)/2);
            var args = CommandLineToArgvW(e.command,out int n);
            Check(args!=IntPtr.Zero);
            try {
                e.argv = new string[n];
                for(int i=0;i<n;i++) e.argv[i]=PtrToStringUni(ReadIntPtr(args,i*8));
            } finally { LocalFree(args); }
        } finally { FreeHGlobal(data); }
    }
    static long Read(IntPtr proc,long pointer,int length=8) {
        Check(ReadProcessMemory(proc,(IntPtr)pointer,out var value,length,IntPtr.Zero));
        return value;
    }

    readonly Dictionary<int,IntPtr> processes = new Dictionary<int,IntPtr>();
    readonly Dictionary<int,IntPtr> threads = new Dictionary<int,IntPtr>();
    readonly HashSet<int> initial = new HashSet<int>();
    readonly Dictionary<int,(long ret,long dest,long iosb,uint access,int disp,bool read)> pending =
        new Dictionary<int,(long,long,long,uint,int,bool)>();
    readonly Action<Event> record;
    IntPtr inheritedInput;
    readonly long create,open,read;
    IntPtr ctx;
    public Trace(Action<Event> sink) {
        record=sink;
        var nt=NativeLibrary.Load("ntdll.dll");
        try {
            create=NativeLibrary.GetExport(nt,"NtCreateFile").ToInt64();
            open=NativeLibrary.GetExport(nt,"NtOpenFile").ToInt64();
            read=NativeLibrary.GetExport(nt,"NtReadFile").ToInt64();
        } finally { NativeLibrary.Free(nt); }
    }

    // AMD64 CONTEXT offsets in winnt.h. Dr0..2 trap NT entry, Dr3 its return.
    void Context(IntPtr thread) {
        WriteInt32(ctx,48,0x100013);
        Check(GetThreadContext(thread,ctx));
    }
    void Arm(IntPtr thread,long ret=0) {
        WriteInt64(ctx,72,create);
        WriteInt64(ctx,80,open);
        WriteInt64(ctx,88,read);
        WriteInt64(ctx,96,ret);
        WriteInt64(ctx,104,0);
        WriteInt64(ctx,112,ret==0 ? 0x15 : 0x55);
        WriteInt32(ctx,68,ReadInt32(ctx,68)|0x10000);
        Check(SetThreadContext(thread,ctx));
    }
    void Step(Event e) {
        IntPtr proc=processes[e.pid], thread=threads[e.tid];
        Context(thread);
        long ip=ReadInt64(ctx,248), sp=ReadInt64(ctx,152);
        if(ip==create || ip==open || ip==read) {
            long ret=Read(proc,sp);
            long iosb=ip==read ? Read(proc,sp+40) : ReadInt64(ctx,192); // arg5 or R9
            int disposition=ip==create ? (int)Read(proc,sp+64,4) : 1;
            pending.Add(e.tid,(ret,ReadInt64(ctx,128),iosb,(uint)ReadInt32(ctx,136),disposition,ip==read));
            Arm(thread,ret);
            return;
        }
        if(!pending.Remove(e.tid,out var op) || ip!=op.ret)
            throw new IOException("Unmatched debug step");
        int status=ReadInt32(ctx,120);
        if(status>=0 && status!=0x103) {
            if(!op.read) { e.access=op.access; e.disposition=op.disp; }
            var handle=(IntPtr)(op.read ? op.dest : Read(proc,op.dest));
            var local=Duplicate(proc,handle);
            e.stdin=op.read && CompareObjectHandles(local,inheritedInput);
            Identify(local,e,true);
            if(e.path!=null) {
                e.kind=op.read ? "read" : "open";
                e.result=Read(proc,op.iosb+8); // IO_STATUS_BLOCK.Information (bytes or FILE_CREATED etc.)
                record(e);
            }
        } else if(status==0x103 && !op.read) throw new IOException("Pending file open");
        Arm(thread);
    }

    [DllImport(K, SetLastError=true)] static extern IntPtr OpenProcess(int access,bool inherit,int pid);
    uint Handle(IntPtr data) {
        var e=new Event { pid=ReadInt32(data,4),tid=ReadInt32(data,8),ticks=Stopwatch.GetTimestamp() };
        int code=ReadInt32(data);
        switch(code) {
            case 3: // CREATE_PROCESS_DEBUG_EVENT
                e.kind="start";
                Identify(ReadIntPtr(data,16),e,false);
                var proc=OpenProcess(0x1050,false,e.pid);
                Check(proc!=IntPtr.Zero);
                processes.Add(e.pid,proc);
                Describe(proc,e);
                record(e);
                initial.Add(e.pid);
                goto case 2;
            case 2:
                var thread=ReadIntPtr(data,code==3 ? 32 : 16);
                threads.Add(e.tid,thread);
                Context(thread);
                Arm(thread);
                break;
            case 4:
            case 5:
                if(!threads.Remove(e.tid) || pending.ContainsKey(e.tid))
                    throw new IOException("Missing thread or unfinished file operation");
                if(code==5) {
                    if(initial.Contains(e.pid)) throw new IOException("No initial breakpoint");
                    e.kind="exit";
                    e.result=ReadInt32(data,16);
                    record(e);
                    CloseHandle(processes[e.pid]);
                    processes.Remove(e.pid);
                }
                break;
            case 6:
                e.kind="image";
                Identify(ReadIntPtr(data,16),e,false);
                record(e);
                break;
            case 1:
                uint ex=(uint)ReadInt32(data,16);
                if(ex==0x80000003 && initial.Remove(e.pid)) break;
                if(ex==0x80000004) Step(e);
                else {
                    e.kind="exception";
                    e.result=ex;
                    record(e);
                    return 0x80010001; // DBG_EXCEPTION_NOT_HANDLED
                }
                break;
        }
        return 0x10002; // DBG_CONTINUE
    }
    public void Run(string exe,string command,string env,string cwd,string log,int seconds,FileStream input) {
        inheritedInput=input.SafeFileHandle.DangerousGetHandle();
        using var output=File.Open(Path.Combine(log,"stdout"),FileMode.CreateNew,FileAccess.Write,FileShare.Read);
        using var error=File.Open(Path.Combine(log,"stderr"),FileMode.CreateNew,FileAccess.Write,FileShare.Read);
        var job=CreateJobObjectW(IntPtr.Zero,IntPtr.Zero);
        Check(job!=IntPtr.Zero);
        var memory=AllocHGlobal(256+1232+16);
        var data=memory;
        ctx=(IntPtr)((memory.ToInt64()+271)&~15L);
        var pi=new ProcessInfo();
        bool active=false;
        var timer=Stopwatch.StartNew();
        try {
            pi=Launch(exe,command,env,cwd,new[]{input,output,error});
            Check(AssignProcessToJobObject(job,pi.process));
            do {
                if(timer.Elapsed.TotalSeconds>seconds) throw new TimeoutException("Audited process timed out");
                if(!WaitForDebugEvent(data,500)) {
                    Check(GetLastWin32Error()==121);
                    continue;
                }
                active=true;
                uint result=Handle(data);
                Check(ContinueDebugEvent(ReadInt32(data,4),ReadInt32(data,8),result));
                active=false;
                if(processes.Count==0) break;
            } while(true);
            if(threads.Count!=0 || pending.Count!=0 || initial.Count!=0)
                throw new IOException("Incomplete process tree");
        } catch {
            if(pi.process!=IntPtr.Zero) {
                TerminateJobObject(job,2);
                TerminateProcess(pi.process,2);
                if(active) ContinueDebugEvent(ReadInt32(data,4),ReadInt32(data,8),0x10002);
                while(WaitForDebugEvent(data,500)) {
                    int k=ReadInt32(data);
                    if(k==3 || k==6) CloseHandle(ReadIntPtr(data,16));
                    ContinueDebugEvent(ReadInt32(data,4),ReadInt32(data,8),0x10002);
                }
            }
            throw;
        } finally {
            foreach(var process in processes.Values) CloseHandle(process);
            if(pi.process!=IntPtr.Zero) { CloseHandle(pi.thread); CloseHandle(pi.process); }
            FreeHGlobal(memory);
            CloseHandle(job);
        }
    }
}
}
