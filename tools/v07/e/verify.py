"""Run with an installed lite.exe or BUILD_NUMBER [FAULT_BUILD_NUMBER]."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import stat
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[3]
E = ROOT / 'target/v07/E'
TEST = E / 'test'
run = TEST / f"{len(list(TEST.glob('*'))) + 1:04d}"
run.mkdir(parents=True)
print(run, flush=True)
shutil.copyfile(__file__, run / "verify.py")
if Path(sys.argv[1]).is_file():
    exe = Path(sys.argv[1]).resolve(strict=True)
    kit = dict(Lib=os.environ["LIB"], Toolchain=str((exe.parent / "toolchain").resolve(strict=True)),
               Native=exe.with_name("native.exe").resolve(strict=True))
else:
    build = E / 'build' / sys.argv[1]
    exe = Path(json.loads((build/'stdout').read_bytes())['output'])
    kit = json.loads((E/'kit/0001/prep.json').read_bytes())
env = dict(SystemRoot=os.environ['SystemRoot'],TEMP=str(run),TMP=str(run),
           PATH=os.environ['SystemRoot']+'\\System32', LIB=kit['Lib'], LITE_TOOLCHAIN=kit['Toolchain'])
cases = {}


def case(label, folder, cmd, status=0, *, native=False, streams=None):
    where = run/'records'/label
    where.mkdir(parents=True)
    args = list(map(str,cmd))
    (where/'command.json').write_text(json.dumps([str(folder),args,status]))
    r = subprocess.run(args, cwd=folder, capture_output=True, timeout=90,
                       env=env if native else dict(SystemRoot=os.environ['SystemRoot']))
    (where/'stdout').write_bytes(r.stdout)
    (where/'stderr').write_bytes(r.stderr)
    (where/'exit').write_text(str(r.returncode))
    assert r.returncode == status, (label, r.returncode, r.stdout[-700:], r.stderr[:200])
    cases[label] = r.returncode
    if streams is not None:
        assert (r.stdout,r.stderr)==streams
        return
    assert not r.stderr and r.stdout.endswith(b'\n'), label
    return json.loads(r.stdout)


def rename(label, folder, args, status=0, program=exe):
    result = case(label,folder,[program,'rename',*args,'--json'],status)
    if status == 2:
        assert result['ok'] is False and result['diagnostics'][0]['code']=='E9001'
    return result


def execute(label, file, status):
    folder = run/label
    folder.mkdir()
    shutil.copyfile(file, folder/'main.lite')
    if 'Lock' in kit:
        shutil.copyfile(kit['Lock'], folder/'lite.toolchain.lock')
    else:
        case(label+'-lock',folder,[exe,'toolchain','lock','--linker','lld','--json'],native=True)
    report = case(label+'-build',folder,[kit['Native'],'build','main.lite','--profile','dev','--debug','none',
                  '--no-gc','--linker','lld','--locked','--no-cache','--reproducible','--json','--json-version','2'],native=True)
    case(label+'-run',folder,[report['output']],status,streams=(b'',b''))


def batch():
    root = run/'batch'
    root.mkdir()
    p = root/'batch.lite'
    original = (ROOT/'examples/batch.lite').read_bytes()
    p.write_bytes(original)
    args = [p.name,'--offset','518','--to','minimum']
    first = rename('preview',root,args)
    edits = first['changeset']['files'][0]['edits']
    assert [(x['start'],x['end'],x['replacement']) for x in edits] == [
        (518,523,'minimum'),(623,628,'minimum'),(642,647,'minimum')]
    assert not first['applied'] and p.read_bytes()==original
    second = rename('v2',root,args+['--json-version','2'])
    assert second['result']['changeset']['files']==first['changeset']['files']
    assert second['result']['changeset']['base_snapshot']==second['snapshot']
    assert first['changeset']['base_snapshot']==first['snapshot']
    assert first['snapshot']!=second['snapshot']
    assert second['result']['plan_id']!=first['plan_id']
    apply = args+['--apply','--plan-id',first['plan_id']]
    different = run/'another.exe'
    shutil.copyfile(exe,different)
    rename('foreign',root,apply,2,program=different)
    rename('version',root,apply+['--json-version','2'],2)
    rename('no-gc',root,apply+['--no-gc'],2)
    rename('bad-json',root,args+['--json-version','3'],2)
    rename('no-plan',root,args+['--apply'],2)
    rename('external',root,apply+['--patch','patch.json'],2)
    rename('page-apply',root,apply+['--max-bytes','4096'],2)
    rename('reserved',root,args[:-1]+['return'],1)
    rename('invalid',root,args[:-1]+['foo()'],2)
    rename('conflict',root,args[:-1]+['total'],1)
    old = p.stat()
    p.write_bytes(original.replace(b'>=',b'> '))
    os.utime(p,ns=(old.st_atime_ns,old.st_mtime_ns))
    stale=rename('stale',root,apply,2)
    assert stale['version']==1 and 'command' not in stale
    for suffix,version,plan in [('v1',1,first),('v2',2,second['result'])]:
        request = args+['--json-version',str(version),'--apply','--plan-id',plan['plan_id']]
        denied = rename('stale-'+suffix,root,request,2)
        legacy = rename('legacy-'+suffix,root,request,2,program=ROOT/'target/release/lite.exe')
        assert denied==legacy, (denied,legacy)
        if version==1:
            assert denied==stale
        else:
            assert denied['diagnostics'][0]['reason']=='stale_reference'
    assert p.read_bytes()==original.replace(b'>=',b'> ')
    p.write_bytes(original)
    (run/'alias.lite').hardlink_to(p)
    rename('hardlink',root,apply,2)
    assert p.read_bytes()==original
    safe = run/'independent'
    safe.mkdir()
    p = safe/'batch.lite'
    p.write_bytes(original)
    first = rename('new-preview',safe,args)
    patch = safe/'patch.json'
    patch.write_text(json.dumps(first['changeset']))
    case('impact',safe,[exe,'impact',p.name,'--patch',patch.name,'--json'])
    assert p.read_bytes()==original
    apply = args+['--apply','--plan-id',first['plan_id']]
    assert rename('apply',safe,apply)['applied']
    assert p.read_bytes()==original.replace(b'limit',b'minimum')
    rename('replay',safe,apply,2)
    execute('renamed',p,42)
    p.write_bytes(original.replace(b'>=',b'>'))
    execute('changed',p,22)
    p.write_bytes(original)
    execute('restored',p,42)


def multi():
    root = run/'multi'
    root.mkdir()
    files = {
        'lite.toml':'[project]\nname="demo"\nsource="src"\n[targets]\na="a"\nb="b"\n',
        'src/a/main.lite':'\ufeffimport common as m;\r\nint Main() { // m.Next\r\n return m.Next(41); }\r\n',
        'src/b/main.lite':'import common; int Main() { print($"Next {common.Next(1)}"); return 0; }',
        'src/common/lib.lite':'pub int Next(int value) { return value+1; }\npub int Offset() { return 0; }',
    }
    for name,text in files.items():
        (root/name).parent.mkdir(parents=True,exist_ok=True)
        (root/name).write_bytes(text.encode())
    select = ['--project','lite.toml']
    arg = ['--symbol','common.Next','--to','Advance']
    all_args = select+['--all-targets']+arg
    preview = rename('public',root,all_args)
    assert preview['affected_targets']==['a','b'] and preview['external_callers']=='unverified'
    assert len(preview['changeset']['files'])==3 and preview['apply_blocked']
    limited = select+['--target','a']+arg
    partial = rename('partial',root,limited)
    rename('partial-apply',root,limited+['--allow-public','--apply','--plan-id',partial['plan_id']],1)
    rename('collision',root,all_args[:-1]+['Offset'],1)
    apply = all_args+['--apply','--plan-id',preview['plan_id']]
    rename('missing-approval',root,apply,1)
    apply += ['--allow-public']
    lock = root/'src/common/lib.lite'
    lock.chmod(stat.S_IREAD)
    try:
        failure = rename('rollback',root,apply,2)
        assert failure['diagnostics'][0]['message'].count('restored') == 2, failure
    finally:
        lock.chmod(stat.S_IWRITE)
    assert all((root/k).read_bytes()==v.encode() for k,v in files.items())
    rename('stale-after-rollback',root,apply,2)
    clean = rename('again',root,all_args)
    assert rename('public-apply',root,all_args+['--apply','--allow-public','--plan-id',clean['plan_id']])['applied']
    for name,text in files.items():
        assert (root/name).read_bytes()==text.replace('Next(', 'Advance(').encode(),name
    assert not list(root.glob("lite-recovery-*"))


def declarations():
    root = run/'names'
    root.mkdir()
    p = root/'main.lite'
    code = 'int Add(int n) { return n + 1; }\nint Main() { var n = 40; n = Add(n); return Add(n); }'
    for i,(word,old,new) in enumerate([('n +','n','number'),('n = Add','n','item'),('Add(item)','Add','Increment')]):
        p.write_bytes(code.encode())
        args=[p.name,'--offset',str(code.index(word)),'--to',new]
        key = rename(f'name-{i}',root,args)['plan_id']
        rename(f'commit-{i}',root,args+['--apply','--plan-id',key])
        if i == 0:
            code=code.replace('int n)', 'int number)').replace('return n +','return number +')
        elif i == 1:
            code=code.replace('var n =','var item =').replace('; n =','; item =').replace('Add(n)','Add(item)')
        else:
            code=code.replace(old,new)
        assert p.read_bytes()==code.encode()
    other='type Item { int Code; } int Main() { let Item { Code: Code } = Item(42); return Code; }'
    p.write_bytes(other.encode())
    args=[p.name,'--offset',str(other.rindex('Code')),'--to','value']
    key=rename('field',root,args)['plan_id']
    rename('field-applied',root,args+['--apply','--plan-id',key])
    assert p.read_bytes()==other.replace('Code: Code','Code: value').replace('return Code','return value').encode()
    p.write_bytes(b'int Main() { return 42; }')
    rename('entry-point',root,[p.name,'--offset','4','--to','Start'],1)


def recovery():
    fault = Path(json.loads((E/'build'/sys.argv[2]/'stdout').read_bytes())['output'])
    args=['main.lite','--offset','16','--to','result','--json']
    original=b'int Main(){ let item = 42; return item; }'
    for label in ['cancel','rollback-failed']:
        root=run/label
        root.mkdir()
        p=root/'main.lite'
        p.write_bytes(original)
        preview=case(label+'-preview',root,[fault,'rename',*args])
        apply=['rename',*args,'--apply','--plan-id',preview['plan_id']]
        case(label+'-other-tool',root,[exe,*apply],2)
        cmd=[str(fault),*apply]
        (root/'cmd.json').write_text(json.dumps(cmd))
        with subprocess.Popen(cmd,cwd=root,stdin=subprocess.PIPE,stdout=subprocess.PIPE,
                              stderr=subprocess.PIPE,env={'SystemRoot':os.environ['SystemRoot']}) as child:
            assert child.stdout.readline()==b'ready\n'
            assert p.read_bytes()==original.replace(b'item',b'result')
            if label=='rollback-failed':
                p.write_bytes(b'// external edit')
            out,err=child.communicate(b'cancel',timeout=30)
        (root/'stdout').write_bytes(b'ready\n'+out)
        (root/'stderr').write_bytes(err)
        (root/'exit').write_text(str(child.returncode))
        assert child.returncode==2 and not err
        reason=json.loads(out)['diagnostics'][0]['message']
        assert 'cancelled' in reason
        if label=='cancel':
            assert 'restored' in reason and p.read_bytes()==original
            assert not list(root.glob('lite-recovery-*'))
        else:
            assert p.read_bytes()==b'// external edit'
            assert 'destination changed' in reason
            directory=Path(reason.split(' recovery=')[1])
            assert directory.parent==root
            record=json.loads((directory/'recovery.json').read_bytes())['files'][0]
            assert record['file']==p.name and record['backup']=='0.bak'
            recovered=(directory/'0.bak').read_bytes()
            assert original==recovered and record['original']==hashlib.sha256(recovered).hexdigest()
            # Recovery into a separate destination, never overwrite a concurrent edit.
            execute('recovered',directory/'0.bak',42)
        cases[label]=child.returncode


def paging():
    root = run/'page'
    root.mkdir()
    p = root/'main.lite'
    text = 'int Main(){ let item = 42;\n'+''.join(f'let v{i} = item;\n' for i in range(40))+'return item; }\n'
    p.write_bytes(text.encode())
    args = [p.name,'--offset','16','--to','value','--json-version','2','--max-bytes','2048']
    cursor = []
    hits = []
    while True:
        label = f'page-{len(hits)}'
        result = rename(label,root,args+cursor)
        assert (run/'records'/label/'stdout').stat().st_size<=2048
        assert 'plan_id' not in result['result'] and 'changeset' not in result['result']
        hits.extend(e['start'] for e in result['result']['edits'])
        next_token = result['page'].get('next_cursor')
        if not next_token:
            break
        cursor = ['--cursor',next_token]
    assert hits==[i for i in range(len(text)) if text.startswith('item',i)]
    p.write_bytes(text.replace('42','43').encode())
    denied=rename('stale-cursor',root,args+cursor,2)
    assert denied['diagnostics'][0]['reason']=='invalid_cursor'
    small=rename('too-small',root,args[:-1]+['32'],2)
    assert small['diagnostics'][0]['reason']=='budget_too_small' and small['required_bytes']>32


batch()
multi()
paging()
declarations()
if len(sys.argv)>2:
    recovery()
(run/'summary.json').write_text(json.dumps(dict(tool=hashlib.sha256(exe.read_bytes()).hexdigest(),cases=cases),indent=2))
print(len(cases),'passed')
