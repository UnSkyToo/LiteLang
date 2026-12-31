namespace LiteAudit08 {
using System;
using System.Collections.Generic;
using System.Diagnostics;
using System.IO;
using System.Linq;
using System.Security.Cryptography;
using System.Text.Json;
using System.Text.RegularExpressions;

public sealed class Rejected : Exception {
    public Rejected(string detail) : base(detail) {}
}

// Policy for an offline release build. Decisions use observed operations,
// never the driver's JSON. Nothing here constructs a stage or a tool lock.
public sealed class Audit {
    public static string SourceIdentity {get;set;}
    static readonly StringComparer CI=StringComparer.OrdinalIgnoreCase;
    static readonly string system=Environment.GetFolderPath(Environment.SpecialFolder.Windows);
    static readonly string console=Path.Combine(system,@"System32\conhost.exe");
    static readonly string packs=Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.ProgramFiles),"WindowsApps");
    static readonly string[] pipeline={"opt.exe","llc.exe","lld-link.exe"};
    static readonly uint write=0x500d0116; // generic write/all, delete, ACL, attributes, EA, data, append
    static readonly uint read=0x90000001;
    readonly HashSet<string> required=new HashSet<string>(CI);
    readonly HashSet<string> directories=new HashSet<string>(CI);
    readonly Dictionary<int,Child> live=new Dictionary<int,Child>();
    readonly Dictionary<string,Child> created=new Dictionary<string,Child>();
    readonly Dictionary<string,string> pins=new Dictionary<string,string>(CI);
    readonly List<string> roots=new List<string>();
    readonly string exe,bin;
    readonly Dictionary<string,string> platform=new Dictionary<string,string>(CI);
    readonly HashSet<string> inventoryOnly=new HashSet<string>(CI);
    string project,stageLock,companion,setup;
    string knowledgeRoot,indexFile;
    long companionSize;
    string stdinPath;
    readonly string[] argv;
    readonly int count,jobs,expected;
    Child driver,helper;
    TextWriter log;
    int workers,active,completed,verified;
    public int Peak {get;private set;}
    public int Events {get;private set;}
    public int? ExitCode {get;private set;}
    public int Starts {get;private set;}
    public string Command {get;private set;}
    public long Frequency {get {return Stopwatch.Frequency;}}

    sealed class Child {
        public Event start;
        public Child parent,producer;
        public string role;
        public int stage;
        public bool handoff,runtime,verified,lockRead,selfRead;
        public long remaining;
        public HashSet<string> outputs=new HashSet<string>(CI);
    }

    static void Require(bool ok,string reason) {
        if(!ok) throw new Rejected(reason);
    }
    static bool Under(string path,string root) {
        return CI.Equals(root,path) || path.StartsWith(root.TrimEnd('\\')+@"\",StringComparison.OrdinalIgnoreCase);
    }
    static string Absolute(string path) {
        Require(Path.IsPathFullyQualified(path) && path[1]==':' && path.IndexOf(':',2)<0,"Invalid local path "+path);
        string full=Path.TrimEndingDirectorySeparator(Path.GetFullPath(path));
        for(string p=full;p!=null;p=Path.GetDirectoryName(p)) {
            if((File.GetAttributes(p)&FileAttributes.ReparsePoint)!=0) throw new Rejected("Redirected input "+p);
        }
        return full;
    }
    static bool Cache(string path) {
        return path.Split('\\').Any(part=>Regex.IsMatch(part,@"(^|[-._])cache(s)?($|[-._])",RegexOptions.IgnoreCase));
    }
    static string Quote(string s) {
        Require(s.IndexOf('\0')<0,"NUL argument");
        return "\""+Regex.Replace(s,@"(\\*)(""|$)",m=>
            new string('\\',2*m.Groups[1].Length)+(m.Groups[2].Length==0 ? "" : "\\\""))+"\"";
    }
    void Ancestors(string path) {
        for(string p=path;p!=null;p=Path.GetDirectoryName(p)) directories.Add(p);
    }
    public Audit(string program,string[] args,string tools,int builds,int parallel,int exit) {
        exe=Absolute(program);
        argv=new[]{exe}.Concat(args).ToArray();
        Command=string.Join(" ",argv.Select(Quote));
        count=builds;
        jobs=parallel;
        expected=exit;
        if(!string.IsNullOrEmpty(tools)) bin=Absolute(Path.Combine(tools,"bin"));
        Require(count==0 || bin!=null,"Missing toolchain");
        Require(jobs==1 || (jobs==2 && count>=2),"Invalid job count");
    }
    // The controller supplies approved hashes. Derive the allowed *locations*
    // independently of that dictionary, including the first LIB search hit.
    public void Configure(string cwd,string libraries) {
        Require(!Cache(exe),"Cache access "+exe);
        string driver=Path.GetFileName(exe);
        Require(!new[]{"lite-legacy.exe","checker-reference.exe","rustc.exe","cargo.exe","python.exe"}
            .Contains(driver,CI),"Forbidden driver "+exe);
        if(count==0) {
            if(CI.Equals(driver,"lite.exe") && argv.Length==4 && argv[1]=="learn" &&
               (argv[2]=="--export" || argv[2]=="--index") && argv[3]=="--json") {
                knowledgeRoot=Path.GetDirectoryName(exe);
                if(argv[2]=="--index") {
                    indexFile=Path.Combine(knowledgeRoot,@"knowledge\manifest.json");
                    required.Add(indexFile);
                }
            }
            return;
        }
        Require((CI.Equals(driver,"native.exe") || CI.Equals(driver,"lite.exe")) &&
                argv.Length>2 && argv[1]=="build" && argv.Contains("--locked") &&
                argv.Contains("--no-cache"),"Expected locked uncached build");
        string home=Path.GetDirectoryName(exe);
        companion=Path.Combine(home,CI.Equals(driver,"native.exe") ? "lite.exe" : "native.exe");
        int index=Array.IndexOf(argv,"--project");
        Require(index<0 || index+1<argv.Length,"Missing project");
        string entry=Path.GetFullPath(argv[index<0 ? 2 : index+1],cwd);
        project=Path.GetDirectoryName(entry);
        Require(Under(project,cwd),"Foreign project "+project);
        stageLock=Path.Combine(project,"lite.toolchain.lock");
        required.Add(stageLock);
        required.Add(companion);
        required.Add(exe);
        required.Add(entry);

        string chain=Path.GetDirectoryName(bin);
        Require(CI.Equals(chain,Path.Combine(home,"toolchain")),"Foreign toolchain "+chain);
        foreach(var name in new[]{"opt","llc","lld-link","lite-jobs"})
            platform.Add(Path.Combine(bin,name+".exe"),name=="lld-link" ? "link" : name=="lite-jobs" ? "jobs" : name);
        foreach(var name in new[]{"rt","gc","rt_test","gc_test"})
            platform.Add(Path.Combine(chain,"lib","lite_"+name+".lib"),name);
        platform.Add(Path.Combine(bin,"llvm.txt"),null);
        platform.Add(Path.Combine(chain,"lib","runtime.txt"),null);
        setup=Path.Combine(Environment.GetFolderPath(Environment.SpecialFolder.CommonApplicationData),
                @"Microsoft\VisualStudio\Setup\x64\Microsoft.VisualStudio.Setup.Configuration.Native.dll");
        platform.Add(setup,null);
        // BOOT may supply the whole approved toolchain inventory. Licenses and
        // the historical launcher must never become compiler inputs.
        inventoryOnly.Add(Path.Combine(bin,"lite-legacy.exe"));
        foreach(var name in new[]{"LLVM","LLD","THIRD-PARTY"})
            inventoryOnly.Add(Path.Combine(chain,"licenses",name+".txt"));
        var dirs=libraries.Split(';',StringSplitOptions.RemoveEmptyEntries).Select(Absolute).ToArray();
        foreach(var name in new[]{"libcmt","libvcruntime","libucrt","oldnames","kernel32","bcrypt","ntdll","uuid"}) {
            var library=dirs.Select(dir=>Path.Combine(dir,name+".lib")).FirstOrDefault(File.Exists);
            Require(library!=null,"Missing platform library "+name);
            platform.Add(library,"lib."+name+".lib");
        }
    }
    // Called only after the approved files are held open and hashed. Do not
    // let lock contents introduce a path, digest or permission of their own.
    void VerifyBuild() {
        foreach(string path in required) Require(pins.ContainsKey(path),"Unapproved required input "+path);
        companionSize=new FileInfo(companion).Length;
        Require(companionSize>0 && !CI.Equals(pins[exe],pins[companion]),"Invalid compiler pair");
        var fields=new Dictionary<string,string>(StringComparer.Ordinal);
        Require(new FileInfo(stageLock).Length<=65536,"Oversized stage lock");
        foreach(var record in File.ReadLines(stageLock)) {
            int eq=record.IndexOf('=');
            Require(eq>0 && fields.TryAdd(record.Substring(0,eq),record.Substring(eq+1)),"Invalid stage lock");
        }
        void Match(string key,string value) {
            Require(fields.TryGetValue(key,out string actual) && CI.Equals(actual,value),"Stage lock mismatch "+key);
        }
        Match("format","2");
        Match("linker","lld");
        Match("native",pins[Path.Combine(Path.GetDirectoryName(exe),"native.exe")]);
        Match("lite",pins[Path.Combine(Path.GetDirectoryName(exe),"lite.exe")]);
        foreach(var pair in platform) {
            if(CI.Equals(pair.Key,setup)) continue;
            if(pair.Value=="jobs" && jobs==1 && !fields.ContainsKey("jobs")) continue;
            Require(pins.ContainsKey(pair.Key),"Missing platform pin "+pair.Key);
            if(pair.Value!=null) Match(pair.Value,pins[pair.Key]);
        }
    }
    public void Root(string directory) {
        string path=Absolute(directory);
        Require(Directory.Exists(path) && path.Length>3,"Invalid write root "+directory);
        roots.Add(path);
        Ancestors(path);
    }
    bool KnowledgeInput(string file) {
        string relative=Path.GetRelativePath(knowledgeRoot,file);
        string dir=Path.GetDirectoryName(relative);
        return CI.Equals(file,indexFile) || new[]{
            @"knowledge\bootstrap.md",@"docs\spec\README.md",@"docs\guide\README.md",
            @"docs\spec\rules.json",@"docs\examples\manifest.json",@"std\binary.lite",
            @"examples\docs\boundary.txt"
        }.Contains(relative,CI) || (CI.Equals(Path.GetExtension(file),".lite") &&
            (CI.Equals(dir,@"knowledge\examples") || CI.Equals(dir,@"examples\docs")));
    }
    public void Pin(string path,string digest,bool tool) {
        string file=Absolute(path);
        Require(!Cache(Path.GetDirectoryName(file)),"Cache access "+file);
        if(tool) {
            Require(platform.ContainsKey(file) || inventoryOnly.Contains(file),"Invalid platform input "+file);
        } else if(CI.Equals(file,exe)) {
            // The C0 legacy launcher is shipped for historical use only.
            Require(!CI.Equals(digest,"ff97b567c8500fb3214bd59583ab6c940498e7bc493a1472f153062b072a74f8"),
                    "Forbidden legacy driver "+file);
        } else if(knowledgeRoot!=null) {
            Require(KnowledgeInput(file),"Invalid knowledge input "+file);
        } else {
            string name=Path.GetFileName(file);
            bool source=file.EndsWith(".lite",StringComparison.OrdinalIgnoreCase) || CI.Equals(name,"lite.toml");
            Require((source && (count==0 || Under(file,project))) || CI.Equals(file,stageLock) ||
                    CI.Equals(file,companion),"Invalid build input "+file);
        }
        Require(Regex.IsMatch(digest,"^[a-fA-F0-9]{64}$") &&
            (!pins.TryGetValue(file,out var previous) || CI.Equals(previous,digest)),"Conflicting pin "+file);
        pins[file]=digest;
        Ancestors(Path.GetDirectoryName(file));
    }
    public void Need(string path) {
        string file=Absolute(path);
        Require(pins.ContainsKey(file),"Required read absent from approved inputs "+file);
        required.Add(file);
    }

    void Start(Event e) {
        Require(!live.ContainsKey(e.pid),"Duplicate start");
        live.TryGetValue(e.parent,out var parent);
        var child=new Child { start=e, parent=parent };
        live.Add(e.pid,child);
        Starts++;
        if(driver==null) {
            Require(e.parent==Environment.ProcessId && CI.Equals(e.path,exe) &&
                    e.argv.SequenceEqual(argv),"Wrong root program or command "+e.command);
            driver=child;
            child.role="driver";
            return;
        }
        Require(parent!=null,"Missing process parent "+e.command);
        if(CI.Equals(e.path,console)) {
            Require(parent.role!="console" && e.argv.Length==2 &&
                Regex.IsMatch(e.argv[1],"^0x[0-9a-fA-F]+$"),"Unexpected console "+e.command);
            child.role="console";
            return;
        }
        Require(count>0 && pins.ContainsKey(e.path),"Undeclared process "+e.path);
        if(jobs==2 && parent==driver) {
            Require(helper==null && CI.Equals(e.path,Path.Combine(bin,"lite-jobs.exe")) &&
                    e.argv.Length>=5 && e.argv[1]=="2" && e.argv[2]==count.ToString() &&
                    CI.Equals(e.argv[3],exe) && e.argv.Skip(5).SequenceEqual(argv.Skip(2)),"Wrong helper "+e.command);
            child.role="jobs";
            helper=child;
            return;
        }
        if(jobs==2 && parent==helper) {
            Require(CI.Equals(e.path,exe) && workers<count && active<jobs &&
                e.argv.Skip(1).SequenceEqual(new[]{"build","--internal-stage",workers.ToString()}
                    .Concat(helper.start.argv.Skip(4))),"Wrong worker "+e.command);
            child.role="worker";
            workers++;
            Peak=Math.Max(Peak,++active);
            return;
        }
        Require((jobs==1 ? parent==driver : parent.role=="worker") && completed<count &&
            parent.stage<3 && CI.Equals(e.path,Path.Combine(bin,pipeline[parent.stage])) &&
            !live.Values.Any(c=>c.parent==parent && c.role=="tool"),"Unexpected tool or order "+e.command);
        child.role="tool";
        child.stage=parent.stage;
        child.producer=parent.producer ?? parent;
        string[] args=e.argv.Skip(1).ToArray();
        if(child.stage==0)
            Require(args.SequenceEqual(new[]{"-S","-passes=verify,default<O2>,verify","program.ll","-o","verified.ll"}),"Wrong opt "+e.command);
        if(child.stage==1)
            Require(args.SequenceEqual(new[]{"-filetype=obj","-mtriple=x86_64-pc-windows-msvc","-mcpu=x86-64","-O=2","verified.ll","-o","program.obj"}),"Wrong llc "+e.command);
        if(child.stage==2)
            Require(args.Contains("/Brepro",CI) && args.Contains("program.obj") &&
                args.Contains("/OUT:program.exe",CI) && args.Contains("/MAP:program.map",CI),"Wrong link "+e.command);
    }

    void Finish(Event e,Child child) {
        live.Remove(e.pid);
        if(child==driver) ExitCode=(int)e.result;
        Require(e.result==(child==driver ? expected : 0),"Unexpected exit "+e.result+" in "+child.start.path);
        Require(child.remaining==0,"Incomplete companion read "+child.start.path);
        if(child.role=="tool") {
            Require(child.handoff,"Missing same-run input to "+child.start.path);
            if(child.stage==2) {
                Require(child.runtime && child.outputs.Contains("program.map"),"Missing runtime or linker map");
                completed++;
                child.parent.stage=jobs==1 ? 0 : 3;
                child.parent.producer=null;
            } else {
                child.parent.producer=child;
                child.parent.stage++;
            }
        }
        if(child.role=="worker") {
            Require(child.stage==3,"Incomplete worker");
            active--;
        }
    }

    // ReadLock hashes the running compiler, then its sibling. Allow one
    // read-only open and one file's worth of synchronous reads per check.
    // Revalidation before publication needs a fresh lock read.
    void CheckPair(Event e,Child child) {
        if(CI.Equals(e.path,companion)) {
            Require(child==driver || child.role=="worker","Companion forwarded to "+child.role);
            if(e.kind=="open") {
                Require(child.lockRead && child.selfRead && child.remaining==0,
                        "Companion outside lock verification "+e.path);
                child.lockRead=child.selfRead=false;
                child.remaining=companionSize;
            } else {
                Require(e.kind=="read" && child.remaining>0 && e.result>=0 && e.result<=child.remaining,
                        "Unexpected companion read "+e.path);
                child.remaining-=e.result;
            }
        } else if(child==driver || child.role=="worker") {
            Require(child.remaining==0,"Interrupted companion read "+e.path);
            if(CI.Equals(e.path,stageLock)) {
                child.lockRead=e.kind=="read" && e.result>0;
                child.selfRead=false;
            } else if(CI.Equals(e.path,exe)) {
                if(e.kind=="read" && e.result>0) child.selfRead=true;
            } else child.lockRead=child.selfRead=false;
        }
    }

    void Access(Event e,Child child) {
        string path=e.path;
        if(e.stdin || CI.Equals(path,stdinPath)) {
            // Only the original read-only kernel file object, never another
            // open of the same name or an inherited input of a tool.
            Require(child==driver && e.kind=="read" && e.stdin && CI.Equals(path,stdinPath),
                    "Unexpected stdin access "+path);
            return;
        }
        string name=Path.GetFileName(path);
        string ext=Path.GetExtension(path).ToLowerInvariant();
        bool writes=(e.access&write)!=0;
        bool reads=e.kind=="read" || (e.access&read)!=0;
        Require(knowledgeRoot==null || !writes,"Unexpected knowledge write "+path);
        if(CI.Equals(path,setup)) {
            Require(!writes && child.role=="tool" && child.stage==2 && pins.ContainsKey(path),
                    "Unexpected setup access "+path);
            return;
        }
        bool systemFile=(Under(path,Environment.SystemDirectory) &&
            new[]{".dll",".nls",".mui",".drv",".manifest",".tlb"}.Contains(ext)) ||
            (Under(path,Path.Combine(system,"apppatch")) && ext==".sdb") ||
            (Under(path,Path.Combine(system,@"Globalization\Sorting")) && ext==".nls");
        if(e.kind=="image") {
            Require(systemFile,"Unexpected image "+path);
            return;
        }
        if(e.directory) {
            Require(!Cache(path),"Cache access "+path);
            Require(roots.Any(root=>Under(path,root)) ||
                    (!writes && (directories.Contains(path) || Under(path,system) || Under(path,packs))),
                    "Unexpected directory "+path);
            return;
        }
        if(!writes && (systemFile || (child.role=="console" &&
                (CI.Equals(path,console) || CI.Equals(path,child.parent.start.path) ||
                (Under(path,packs) && CI.Equals(name,"conhost.exe.mui") &&
                    path.Substring(packs.Length+1).StartsWith("Microsoft.LanguageExperiencePack",StringComparison.Ordinal)))))) return;
        if(pins.ContainsKey(path)) {
            Require(!inventoryOnly.Contains(path),"Inventory-only input "+path);
            Require(!writes,"Write to pinned input "+path);
            if(count>0) CheckPair(e,child);
            if(platform.TryGetValue(path,out var key) && (key=="gc" || key=="rt_test" || key=="gc_test"))
                throw new Rejected("Unexpected runtime variant "+path);
            Require(child.role=="driver" || child.role=="worker" || (ext==".exe" || ext==".lib"),
                    "Compiler input forwarded to "+child.role+" "+path);
            if(e.kind=="read" && e.result>0 && (child==driver || child.role=="worker")) required.Remove(path);
            if(reads && child.role=="tool" && child.stage==2 &&
                CI.Equals(path,Path.GetFullPath(Path.Combine(bin,@"..\lib\lite_rt.lib")))) child.runtime=true;
            return;
        }
        Require(!Cache(path),"Cache access "+path);
        Require(roots.Any(root=>Under(path,root)) && path.IndexOf(':',2)<0,"Undeclared path "+path);
        if(e.kind=="open" && e.result==2) created[e.fileId]=child; // FILE_CREATED. Follow rename via FileId.
        Require(created.TryGetValue(e.fileId,out var creator),"Pre-existing or unobserved input "+path);
        // LLD renames one of several temporary files to program.exe. Require
        // this exact linker's file ID on the driver's subsequent validation.
        if(reads && creator.role=="tool" && creator.stage==2 && child==creator.parent &&
           CI.Equals(name,"program.exe") && !creator.verified) {
            creator.verified=true;
            verified++;
        }
        if(child.role=="tool") {
            if(writes) child.outputs.Add(name);
            if(reads && creator!=child) {
                string input=new[]{"program.ll","verified.ll","program.obj"}[child.stage];
                Require(creator==child.producer && CI.Equals(name,input),"Wrong tool handoff "+path);
                child.handoff=true;
            }
        }
    }
    void Record(Event e) {
        e.seq=++Events;
        log.WriteLine(JsonSerializer.Serialize(e));
        if(e.kind=="start") { Start(e); return; }
        Require(live.TryGetValue(e.pid,out var child),"No live owner");
        if(e.kind=="exit") Finish(e,child);
        else if(e.kind!="exception") Access(e,child);
    }
    public void Run(string cwd,string folder,string env,int timeout,string stdinSha256) {
        Require(pins.ContainsKey(exe),"Unpinned driver "+exe);
        Require(indexFile==null || pins.ContainsKey(indexFile),"Unapproved index "+indexFile);
        var streams=new List<FileStream>();
        using var file=new StreamWriter(File.Open(Path.Combine(folder,"events.jsonl"),FileMode.CreateNew,FileAccess.Write,FileShare.Read));
        file.NewLine="\n";
        log=file;
        try {
            // Keep approval bound to the bytes for the entire observation.
            using var sha=SHA256.Create();
            foreach(var item in pins) {
                var input=File.OpenRead(item.Key);
                streams.Add(input);
                Require(CI.Equals(Convert.ToHexString(sha.ComputeHash(input)),item.Value),"Digest mismatch "+item.Key);
            }
            if(count>0) VerifyBuild();
            stdinPath=Absolute(Path.Combine(folder,"stdin"));
            using var stdin=File.OpenRead(stdinPath);
            Require(CI.Equals(Convert.ToHexString(sha.ComputeHash(stdin)),stdinSha256),"Digest mismatch "+stdinPath);
            stdin.Position=0;
            new Trace(Record).Run(exe,Command,env,cwd,folder,timeout,stdin);
            Require(driver!=null && ExitCode.HasValue && live.Count==0 && completed==count && verified==count &&
                (jobs==1 || workers==count),"Incomplete process or build count "+completed+"/"+count);
            Require(required.Count==0,"Missing required reads "+string.Join(", ",required));
        } finally {
            foreach(var stream in streams) stream.Dispose();
        }
    }
}
}
