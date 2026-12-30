"""Replay the unchanged v0.6.0 A26 race. Keep both failed and successful trials."""
import hashlib
import json
from pathlib import Path
import shutil
import sys
import traceback
import zipfile

ROOT=Path(__file__).resolve().parents[3]
E=ROOT/'target/v07/E'
out=E/'rollback'
run=out/f'{len(list(out.glob("*")))+1:04d}'
run.mkdir(parents=True)
print(run,flush=True)
shutil.copyfile(__file__,run/'rollback.py')
with zipfile.ZipFile(ROOT/'target/v07/G/baseline/0001/5593cf4.zip') as z:
    assert z.comment.decode()=='5593cf467698a181062b552895796ebcf121ed67'
    for name in z.namelist():
        if name.startswith('tests/v05_queries/'):
            z.extract(name,run)
sys.path.insert(0,str(run/'tests/v05_queries'))
sys.dont_write_bytecode=True
from harness import Trial,save
from changes import A26_rollback

results=[]
for key in sys.argv[1:]:
    label,count=key.rsplit(':',1)
    supplied = Path(label)
    current = supplied.is_file()
    if current:
        label = 'candidate'
    directory=run/label
    directory.mkdir()
    exe=directory/'lite.exe'
    if current:
        origin = supplied.resolve(strict=True)
    elif label=='fast02':
        origin=ROOT/'target/v07/G/fast/02/install/lite.exe'
    else:
        origin=Path(json.loads((E/'build'/label/'stdout').read_bytes())['output'])
    shutil.copyfile(origin,exe)
    h=hashlib.sha256(exe.read_bytes()).hexdigest()
    for n in range(int(count)):
        t=Trial(directory/f'{n+1:02d}',exe)
        row=dict(build=label,sha256=h,trial=n+1,ok=False)
        results.append(row)
        try:
            A26_rollback(t)
            row.update(ok=True)
        except Exception:
            t.reproducer()
            (t.root/'failure.txt').write_text(traceback.format_exc(),encoding='utf-8')
        save(t.root/'commands.json',t.log)
        data=json.loads((t.root/'002.stdout').read_bytes())
        app=t.work/'src/app'
        row.update(applied=data.get('applied'),rolled_back=sum(x['status']=='rolled_back' for x in data.get('files',[])),
                   correct=sum((app/f'a{i:02}.lite').read_bytes()==f'int F{i}() {{ return {i} }}\n'.encode() for i in range(40)),
                   external=(app/'extra.lite').is_file() and (app/'extra.lite').read_bytes()==b'int New() { return 1; }\n')
        print(label,n,row['ok'],row['applied'],row['rolled_back'],row['correct'],row['external'],flush=True)
        save(run/'summary.json',results)
sys.exit(int(not all(row['ok'] for row in results)))
