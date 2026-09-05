from pathlib import Path
import subprocess,json,hashlib,os,sys,datetime,time
root=Path.cwd(); evidence=root/'target/g023-bytecode-validator'; evidence.mkdir(parents=True,exist_ok=True)
def digest(data): return hashlib.sha256(data).hexdigest()
def inputs():
 paths=set(subprocess.check_output(['git','ls-files','-z']).decode().split('\0'))-{''}
 paths.update(['crates/wizc/src/vm/verify.rs','crates/wizc/src/vm/verify/tests.rs'])
 return {name:digest((root/name).read_bytes()) for name in sorted(paths) if (root/name).is_file()}
label=sys.argv[1]; commands=json.loads(Path(sys.argv[2]).read_bytes()); env=os.environ.copy(); env['CARGO_TARGET_DIR']=str(root/'target')
before=inputs(); (evidence/f'{label}-inputs-before.json').write_text(json.dumps(before,indent=2)+'\n',encoding='utf-8')
record={'head':subprocess.check_output(['git','rev-parse','HEAD']).decode().strip(),'startedUtc':datetime.datetime.now(datetime.UTC).isoformat(),'cwd':str(root),'cargoTargetDir':env['CARGO_TARGET_DIR'],'commands':[],'tools':{}}
for cmd in [['rustc','-Vv'],['cargo','--version']]:
 p=subprocess.run(cmd,capture_output=True,env=env); record['tools'][' '.join(cmd)]={'exit':p.returncode,'stdout':p.stdout.decode('utf-8','replace'),'stderr':p.stderr.decode('utf-8','replace')}
for n,command in enumerate(commands):
 log=evidence/f'{label}-{n}.log'; started=time.monotonic()
 with log.open('wb') as stream: result=subprocess.run(command,stdout=stream,stderr=subprocess.STDOUT,env=env)
 entry={'argv':command,'exit':result.returncode,'seconds':time.monotonic()-started,'log':log.name,'logSha256':digest(log.read_bytes())};record['commands'].append(entry)
 print(json.dumps(entry),flush=True)
 if result.returncode: break
after=inputs(); (evidence/f'{label}-inputs-after.json').write_text(json.dumps(after,indent=2)+'\n',encoding='utf-8'); record['inputsStable']=before==after;record['inputCount']=len(before);record['finishedUtc']=datetime.datetime.now(datetime.UTC).isoformat()
(evidence/f'{label}.json').write_text(json.dumps(record,indent=2)+'\n',encoding='utf-8')
print(json.dumps({'inputsStable':record['inputsStable'],'summary':str(evidence/f'{label}.json')}),flush=True)
sys.exit(next((x['exit'] for x in record['commands'] if x['exit']),0))
