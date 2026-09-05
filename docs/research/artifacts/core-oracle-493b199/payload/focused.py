import hashlib,json,os,subprocess,sys,time
from pathlib import Path
root=Path.cwd(); evidence=root/"target/core-oracle"/sys.argv[1]; evidence.mkdir(parents=True,exist_ok=False)
paths=["crates/wizc/tests/core_oracle.rs","crates/wizc/tests/core_reference/mod.rs","crates/wizc/tests/fixtures/embedded/templates/core_oracle/program-01.wzi","docs/formal/core-index.md"]
def digest(path): return hashlib.sha256(path.read_bytes()).hexdigest()
hashes={path:digest(root/path) for path in paths}
for path in paths:
 destination=evidence/"source"/path; destination.parent.mkdir(parents=True,exist_ok=True); destination.write_bytes((root/path).read_bytes())
command=["cargo","test","-p","wizc","--test","core_oracle","--locked"]
started=time.monotonic()
with (evidence/"test.log").open("wb") as output:
 result=subprocess.run(command,stdout=output,stderr=subprocess.STDOUT,env=dict(os.environ,WIZZY_CORE_ORACLE_CAPTURE=str(evidence/"observations.json")))
record={"baseCommit":subprocess.check_output(["git","rev-parse","HEAD"],text=True).strip(),"sourceHashes":hashes,"sourceStable":hashes=={path:digest(root/path) for path in paths},"argv":command,"exitCode":result.returncode,"seconds":time.monotonic()-started,"logSha256":digest(evidence/"test.log")}
if (evidence/"observations.json").exists():record["observationsSha256"]=digest(evidence/"observations.json")
(evidence/"validation.json").write_text(json.dumps(record,indent=2)+"\n",encoding="utf-8",newline="\n")
print(json.dumps(record,indent=2),flush=True)
print((evidence/"test.log").read_text(encoding="utf-8")[-6000:])
raise SystemExit(result.returncode)
