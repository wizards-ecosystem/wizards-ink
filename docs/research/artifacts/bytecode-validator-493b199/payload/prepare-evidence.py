from pathlib import Path
import hashlib,json,subprocess,os
root=Path.cwd(); out=root/'target/g023-bytecode-validator'
owned=['crates/wizc/src/interp/mod.rs','crates/wizc/src/vm/compile.rs','crates/wizc/src/vm/mod.rs','crates/wizc/src/vm/verify.rs','crates/wizc/src/vm/verify/tests.rs']
h=lambda b:hashlib.sha256(b).hexdigest()
identity={}
for rel in owned:
 data=(root/rel).read_bytes(); dest=out/'source'/rel;dest.parent.mkdir(parents=True,exist_ok=True);dest.write_bytes(data)
 identity[rel]={'sha256':h(data),'lfSha256':h(data.replace(b'\r\n',b'\n')),'bytes':len(data)}
 baseline=subprocess.run(['git','show',f'HEAD:{rel}'],capture_output=True)
 if baseline.returncode==0:
  dest=out/'before'/rel;dest.parent.mkdir(parents=True,exist_ok=True);dest.write_bytes(baseline.stdout);identity[rel]['baseBlobSha256']=h(baseline.stdout)
env=os.environ.copy();env['GIT_INDEX_FILE']=str(out/'patch.index')
subprocess.run(['git','read-tree','HEAD'],env=env,check=True)
subprocess.run(['git','add','--',*owned],env=env,check=True)
patch=subprocess.check_output(['git','diff','--cached','--binary','HEAD','--',*owned],env=env)
(out/'reviewed.patch').write_bytes(patch)
(out/'source-identity.json').write_text(json.dumps({'base':subprocess.check_output(['git','rev-parse','HEAD']).decode().strip(),'files':identity,'patchSha256':h(patch)},indent=2)+'\n',encoding='utf-8')
audit=['crates/wizc/src/fmt/mod.rs','crates/wizc/src/lower.rs','crates/wizc/src/check/mod.rs','crates/wizc/src/interp/mod.rs','crates/wizc/src/vm/compile.rs','crates/wizc/src/vm/code.rs','crates/wizc/src/vm/memory.rs','crates/wizc/src/vm/exec.rs','crates/wizc/src/vm/compile/calls.rs','crates/wizc/src/native.rs','crates/wizc/src/native/preparation.rs','crates/wizc/src/artifact.rs','crates/wizrt/src/image.rs','crates/wizc/tests/vm.rs','crates/wizc/tests/differential.rs','docs/design/compiler-architecture.md','docs/design/memory.md','ROADMAP.md']
blobs={rel:h(subprocess.check_output(['git','show',f'HEAD:{rel}'])) for rel in audit}
(out/'baseline-audit-inputs.json').write_text(json.dumps(blobs,indent=2)+'\n',encoding='utf-8')
print(json.dumps({'patchSha256':h(patch),'ownedPaths':len(owned),'auditPaths':len(audit)}))
