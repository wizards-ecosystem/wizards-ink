import hashlib, json, pathlib, re, subprocess, time
root = pathlib.Path.cwd()
evidence = root/'target/probe-owner'
evidence.mkdir(parents=True,exist_ok=True)
def sources():
 paths = [p for p in (root/'crates').rglob('*') if p.is_file() and p.suffix in {'.rs','.wzi','.toml'}]
 paths += [root/'Cargo.toml',root/'Cargo.lock']
 return {p.relative_to(root).as_posix():hashlib.sha256(p.read_bytes()).hexdigest() for p in sorted(paths)}
before=sources()
(evidence/'inputs-before.json').write_text(json.dumps(before,indent=2)+'\n',encoding='utf-8',newline='\n')
checks=[]
for name,command in [('fmt',['cargo','fmt','--all']),('clippy',['cargo','clippy','--all-targets','--locked','--','-D','warnings']),('test',['cargo','test','--locked'])]:
 started=time.monotonic()
 with (evidence/f'{name}.log').open('wb') as log:
  result=subprocess.run(command,stdout=log,stderr=subprocess.STDOUT)
 check={'name':name,'command':command,'exitCode':result.returncode,'seconds':time.monotonic()-started,'logSha256':hashlib.sha256((evidence/f'{name}.log').read_bytes()).hexdigest()}
 checks.append(check)
 print(json.dumps(check),flush=True)
 if result.returncode:
  print((evidence/f'{name}.log').read_text(encoding='utf-8')[-9000:],flush=True)
  break
record={'base':subprocess.check_output(['git','rev-parse','HEAD'],text=True).strip(),'checks':checks,'sourcesStable':before==sources()}
if checks[-1]['name']=='test' and checks[-1]['exitCode']==0:
 summaries=re.findall(r'test result: ok\. (\d+) passed; (\d+) failed; (\d+) ignored;', (evidence/'test.log').read_text(encoding='utf-8'))
 record['tests']={'groups':len(summaries),'passed':sum(int(x[0]) for x in summaries),'failed':sum(int(x[1]) for x in summaries),'ignored':sum(int(x[2]) for x in summaries)}
(evidence/'gate.json').write_text(json.dumps(record,indent=2)+'\n',encoding='utf-8',newline='\n')
print(json.dumps(record),flush=True)
raise SystemExit(checks[-1]['exitCode'])
