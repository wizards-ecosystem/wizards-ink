import datetime
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys


base = Path(__file__).resolve().parent
checkout = base.parents[1]
env = os.environ.copy()
env['CARGO_TARGET_DIR'] = str(base/'cargo-target')
env['CARGO_TERM_COLOR'] = 'never'
command = ['cargo', '+1.97.1', 'build', '-p', 'wizc', '--example', 'text_bench', '--locked']
started = datetime.datetime.now(datetime.timezone.utc).isoformat()
with (base/'build.stdout.log').open('wb') as stdout, (base/'build.stderr.log').open('wb') as stderr:
    result = subprocess.run(command,cwd=checkout,env=env,stdout=stdout,stderr=stderr)
binary = base/'cargo-target/debug/examples/text_bench.exe'
record = {'command':command,'cwd':str(checkout),'cargo_target_dir':env['CARGO_TARGET_DIR'],'profile':'dev','started_at_utc':started,'finished_at_utc':datetime.datetime.now(datetime.timezone.utc).isoformat(),'exit_code':result.returncode,'binary':str(binary),'binary_sha256':hashlib.sha256(binary.read_bytes()).hexdigest() if binary.exists() else None,'rustc':subprocess.check_output(['rustc','+1.97.1','-Vv'],cwd=checkout,text=True),'cargo':subprocess.check_output(['cargo','+1.97.1','--version'],cwd=checkout,text=True)}
(base/'build.json').write_text(json.dumps(record,indent=2)+'\n',encoding='utf-8')
print(json.dumps(record))
sys.exit(result.returncode)
