import hashlib,json,os,re,subprocess,sys,time
from pathlib import Path
root=Path.cwd(); evidence=root/"target/core-oracle"/sys.argv[1]; evidence.mkdir(parents=True,exist_ok=False)
paths=["crates/wizc/tests/core_oracle.rs","crates/wizc/tests/core_reference/mod.rs","crates/wizc/tests/fixtures/embedded/templates/core_oracle/program-01.wzi","docs/formal/core-index.md"]
def digest(path): return hashlib.sha256(path.read_bytes()).hexdigest()
record={"baseCommit":subprocess.check_output(["git","rev-parse","HEAD"],text=True).strip(),"toolchain":subprocess.check_output(["rustc","-Vv"],text=True),"sourceHashes":{path:digest(root/path) for path in paths},"commands":[]}
assert subprocess.check_output(["git","diff","--","crates/wizc/src"])==b""
for label,command in [("fmt",["cargo","fmt","--all"]),("clippy",["cargo","clippy","--all-targets","--locked","--","-D","warnings"]),("tests",["cargo","test","--locked"])]:
 print("Running "+" ".join(command),flush=True); started=time.monotonic()
 with (evidence/(label+".log")).open("wb") as output:
  result=subprocess.run(command,stdout=output,stderr=subprocess.STDOUT,env=dict(os.environ,WIZZY_CORE_ORACLE_CAPTURE=str(evidence/"observations.json")))
 raw=(evidence/(label+".log")).read_bytes()
 entry={"argv":command,"exitCode":result.returncode,"seconds":time.monotonic()-started,"logSha256":hashlib.sha256(raw).hexdigest(),"logBytes":len(raw)}
 if label=="tests":
  summaries=re.findall(r"test result: \w+\. (\d+) passed; (\d+) failed; (\d+) ignored",raw.decode("utf-8"))
  entry["totals"]=dict(zip(("passed","failed","ignored"),(sum(int(row[i]) for row in summaries) for i in range(3))))
 record["commands"].append(entry)
 (evidence/"validation.json").write_text(json.dumps(record,indent=2)+"\n",encoding="utf-8",newline="\n")
 print(f"{label}: exit {result.returncode}",flush=True)
 if result.returncode:
  print(raw.decode("utf-8")[-6500:]);raise SystemExit(result.returncode)
assert record["sourceHashes"]=={path:digest(root/path) for path in paths}
assert subprocess.check_output(["git","diff","--","crates/wizc/src"])==b""
record["sourceStable"]=True
for path in paths:
 destination=evidence/"source"/path;destination.parent.mkdir(parents=True,exist_ok=True);destination.write_bytes((root/path).read_bytes())
record["observationsSha256"]=digest(evidence/"observations.json")
(evidence/"validation.json").write_text(json.dumps(record,indent=2)+"\n",encoding="utf-8",newline="\n")
print(json.dumps(record["commands"][-1]["totals"]),flush=True)
