"""Build the changes module in an isolated copy with the verified C0."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[3]
RUN = ROOT / 'target/v07/E/build'
work = RUN / f"{len(list(RUN.glob('*'))) + 1:04d}"
work.mkdir(parents=True)
print(work, flush=True)
prep = RUN.parent / 'kit/0001'
if not (prep / 'prep.json').exists():
    prep.mkdir(parents=True, exist_ok=True)
    p = subprocess.run(['pwsh', '-NoProfile', '-Command',
                        '& ./bootstrap/prepare.ps1 -Kit ./dist/lite-0.6.0-windows-x64.zip '
                        '-Destination ./target/v07/E/kit/0001/C0 -Std ./std | ConvertTo-Json'],
                       cwd=ROOT, check=True, stdout=subprocess.PIPE)
    (prep / 'prep.json').write_bytes(p.stdout)
kit = json.loads((prep / 'prep.json').read_bytes())
full = 'full' in sys.argv
if full:
    shutil.copytree(ROOT/'selfhost/src', work/'src')
    shutil.copyfile(ROOT/'selfhost/lite.toml',work/'lite.toml')
else:
    for name in ['syntax','semantics','workspace','json','inspect','changes']:
        shutil.copytree(ROOT/'selfhost/src'/name, work/'src'/name)
    (work/'src/test').mkdir()
    (work/'src/test/main.lite').write_text('import changes;\nint Main(List<string> args) { return changes.Run(args); }\n')
    (work/'lite.toml').write_bytes(b'[project]\nname="e"\nsource="src"\n[targets]\nchanges="test"\n')
if 'fault' in sys.argv:
    # Test-only rendezvous after one verified replacement. Neither this
    # branch nor any environment-controlled hook exists in the product.
    module = work/'src/changes/publish.lite'
    text = module.read_text(encoding='utf-8')
    point = 'if (verify != "") { error = item.Name + ": " + verify; }'
    assert text.count(point)==1
    module.write_text('import std.io;\n'+text.replace(point, point+'''
                    if (installed.Count == 1) {
                        match (io.WriteLine("ready")) { Ok => {} Err(_) => {} }
                        match (io.FlushStdout()) { Ok => {} Err(_) => {} }
                        match (io.ReadStdinUtf8()) {
                            Ok(token) => { if (token == "cancel") { error = "cancelled"; } }
                            Err(_) => { error = "cancelled"; }
                        }
                    }'''),encoding='utf-8')
shutil.copyfile(kit['Lock'],work/'lite.toolchain.lock')
env = dict(SystemRoot=os.environ['SystemRoot'],TEMP=str(work),TMP=str(work),
           PATH=os.environ['SystemRoot']+'\\System32', LIB=kit['Lib'], LITE_TOOLCHAIN=kit['Toolchain'])
args=['--project','lite.toml','--target','lite' if full else 'changes','--no-gc','--json','--json-version','2']
cmd = [str(ROOT/'target/release/lite.exe'),'check',*args] if 'check' in sys.argv else [
    kit['Native'],'build',*args,'--profile','dev','--linker','lld','--locked','--no-cache','--reproducible']
(work/'cmd.json').write_text(json.dumps(cmd))
p=subprocess.run(cmd,env=env,cwd=work,capture_output=True)
(work/'stdout').write_bytes(p.stdout)
(work/'stderr').write_bytes(p.stderr)
(work/'exit').write_text(str(p.returncode))
if p.returncode:
    print(p.stderr[:500])
    data=json.loads(p.stdout)
    print(data.get('message'))
    for d in data.get('diagnostics',[])[:20]:
        site = d.get('primary', {})
        f = work / site.get('file','')
        at = site.get('start', 0)
        line = f.read_bytes()[:at].count(b'\n') + 1 if f.is_file() else 0
        print(f.name,line,d.get('code'),d.get('message',''))
    sys.exit(p.returncode)
if 'check' not in sys.argv:
    print(json.loads(p.stdout)['output'])
