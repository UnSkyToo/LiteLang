"""Run the original VO clients, relocating all candidate output under E."""
from pathlib import Path
from argparse import Namespace
import sys
import json
import shutil

ROOT=Path(__file__).resolve().parents[3]
sys.path.insert(0,str(ROOT/'tools/v07/vo'))
sys.dont_write_bytecode=True
import run
import cases
import history

E=ROOT/'target/v07/E'
out=E/'vo'
work=out/f"{len(list(out.glob('*')))+1:04d}"
work.mkdir(parents=True)
run.OUT=work
shutil.copyfile(__file__,work/'vo.py')
build=E/'build'/sys.argv[1]
exe=Path(json.loads((build/'stdout').read_bytes())['output'])
shutil.copyfile(exe,work/'lite.exe')
shutil.copyfile(ROOT/'target/v07/G/fast/01/install/native.exe',work/'native.exe')
shutil.copytree(build/'src',work/'selfhost/src')
shutil.copyfile(build/'lite.toml',work/'selfhost/lite.toml')
args=Namespace(mode='candidate',baseline=ROOT/'target/v07/VO/baseline/r-dtvnrer7',bin=work,source=work,
               timeout=180,toolchain=E/'kit/0001/C0/toolchain')
r=run.Run(args)
r.prepare()
for name in ('local','public','rebind'):
    r.case(name,getattr(cases,name))
r.case('legacy',history.history)
r.finish()
print(r.log['cases'][:3],flush=True)
print(r.log['legacy'].get('differences',{}))
sys.exit(int(r.log['state']!='passed'))
