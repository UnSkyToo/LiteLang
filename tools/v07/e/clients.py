"""Replay unchanged frozen Rust clients and V's maintenance checks inside E."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import zipfile

ROOT = Path(__file__).resolve().parents[3]
base = ROOT / "target/v07/E"
parent = base / "clients"
run = parent / f"{len(list(parent.glob('*'))) + 1:04d}"
run.mkdir(parents=True)
print(run, flush=True)
shutil.copyfile(__file__, run/"clients.py")
kit = json.loads((base/"kit/0001/prep.json").read_bytes())
folder = base/"build"/sys.argv[1]
exe = Path(json.loads((folder/"stdout").read_bytes())["output"])
shutil.copyfile(exe,run/"lite.exe")
frozen = run/"frozen"
archive = ROOT/"target/v07/G/baseline/0001/5593cf4.zip"
with zipfile.ZipFile(archive) as package:
    assert package.comment.decode()=="5593cf467698a181062b552895796ebcf121ed67"
    for name in package.namelist():
        if name.startswith(("tests/","examples/","src/",".cargo/","tools/","std/","runtime/","selfhost/")) or name in ("Cargo.lock","Cargo.toml"):
            package.extract(name,frozen)
env=dict(os.environ,CARGO_BUILD_JOBS="2",RUST_TEST_THREADS="1",
         CARGO_BIN_EXE_lite=str(run/"lite.exe"), CARGO_MANIFEST_DIR=str(frozen),
         LITE_TOOLCHAIN=kit["Toolchain"],TEMP=str(run),TMP=str(run))
vc=Path(kit["Lib"].split(";")[0]).parents[1]
env["LITE_LINK"]=str(vc/"bin/Hostx64/x64/link.exe")
env["PATH"]=str(Path(env["LITE_LINK"]).parent)+";"+env["PATH"]
env["LIB"]=kit["Lib"]
env["PYTHONDONTWRITEBYTECODE"]="1"
results={}


def record(name,cmd, directory=frozen, check=True):
    cmd=list(map(str,cmd))
    (run/(name+".argv")).write_text(json.dumps(cmd))
    p=subprocess.run(cmd,cwd=directory,env=env,capture_output=True,timeout=600)
    (run/(name+".stdout")).write_bytes(p.stdout)
    (run/(name+".stderr")).write_bytes(p.stderr)
    (run/(name+".exit")).write_text(str(p.returncode))
    results[name]=p.returncode
    print(name,p.returncode,flush=True)
    if check and p.returncode:
        print(p.stderr[-1000:])
        sys.exit(1)


# Relocate the evidence output root only. V's original fixture, commands and
# expected bytes remain in the imported verifier.
entry = ROOT/"tools/v07/v"
record("edits",[sys.executable,"-I","-B","-c",
       "import sys, pathlib; sys.path.insert(0,sys.argv.pop(1)); import evidence, run; "
       "evidence.OUT=pathlib.Path(sys.argv.pop(1)); sys.exit(run.main())",
       entry,run,"edits","--source",folder,"--bin",run,"--reference",ROOT/"target/release",
       "--toolchain",kit["Toolchain"]],ROOT,check=False)
record("lib",["cargo","build","--lib","--locked","--offline","--target-dir",run/"cargo"])
lib=run/"cargo/debug"
serde,=list(lib.rglob("libserde_json-*.rlib"))
deps=[arg for path in sorted({p.parent for p in lib.rglob("lib*.rlib")})
      for arg in ("-L","dependency="+str(path))]
for test,filters in [('v04_queries',[]),('v05_cli',['paged_rename','old_commands_keep_file_semantics'])]:
    binary = run/(test+".exe")
    record(test+"-compile",["rustc","--test","--edition=2024","-C","target-feature=+crt-static",
           "--extern","lite="+str(lib/"liblite.rlib"),"--extern","serde_json="+str(serde),
           *deps,frozen/"tests"/(test+".rs"),"-o",binary])
    record(test,[binary,"--test-threads=1","--include-ignored",*filters],check=False)
(run/"summary.json").write_text(json.dumps(dict(tool=hashlib.sha256(exe.read_bytes()).hexdigest(),exits=results),indent=2))
sys.exit(int(any(results.values())))
