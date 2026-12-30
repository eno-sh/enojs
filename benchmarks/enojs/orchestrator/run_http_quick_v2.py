#!/usr/bin/env python3
import argparse, gzip, json, math, os, pathlib, random, select, subprocess, threading, time

BASE=pathlib.Path("/var/tmp/enojs-benchmark-pack-20261229")
SCRATCH=BASE/"scratch"; FIXTURES=SCRATCH/"fixtures"; DEPS=BASE/"deps"
RUN=BASE/"runs/quick-http-v2-20261229"
SEED=20261229
RUNTIMES=("enojs","node","bun","deno")
MANIFEST_SHA="8f948aa9724bf0d32ade8ba44f9b0aac80bb2c9ddddd593df2e941bc84ed7bb3"

def runtime_argv(name):
    r=SCRATCH/"runtimes"; server=str(DEPS/"server.mjs")
    if name=="enojs": return [str(SCRATCH/"eno-source/target/release/eno"),server]
    if name=="node": return [str(r/"node/bin/node"),server]
    if name=="bun": return [str(r/"bun/bun"),server]
    return [str(r/"deno/deno"),"run","--no-prompt","--allow-read="+str(BASE),
            "--allow-net=127.0.0.1","--allow-env=CASE,TRACK,PORT,PRODUCTS_FILE",server]

def proc_rss(pid):
    try:
        pages=int(pathlib.Path(f"/proc/{pid}/statm").read_text().split()[1])
        return pages*os.sysconf("SC_PAGE_SIZE")/(1024*1024)
    except Exception:return None

def proc_cpu(pid):
    try:
        raw=pathlib.Path(f"/proc/{pid}/stat").read_text()
        fields=raw[raw.rfind(")")+2:].split()
        return (int(fields[11])+int(fields[12]))/os.sysconf("SC_CLK_TCK")
    except Exception:return None

def run_client(case,concurrency,seconds,port):
    argv=[str(SCRATCH/"bin/http_load"),"--case",case,"--concurrency",str(concurrency),
          "--duration",str(seconds),"--url",f"http://127.0.0.1:{port}"]
    return subprocess.run(argv,capture_output=True,text=True,timeout=seconds+60),argv

def open_server(runtime,case,track,port):
    env=os.environ.copy()
    eno=SCRATCH/"eno-source"
    env["LD_LIBRARY_PATH"]=str(eno/"target/release")+":"+str(eno/"target/libjs-build/lib")+":"+env.get("LD_LIBRARY_PATH","")
    env.update({"CASE":case,"TRACK":track,"PORT":str(port),
                "PRODUCTS_FILE":str(FIXTURES/"products.json"),"NO_COLOR":"1","TZ":"UTC"})
    argv=runtime_argv(runtime)
    p=subprocess.Popen(argv,cwd=DEPS,env=env,stdout=subprocess.PIPE,stderr=subprocess.PIPE,
                       text=True,bufsize=1)
    marker=""
    deadline=time.monotonic()+35
    while time.monotonic()<deadline and p.poll() is None:
        if select.select([p.stdout],[],[],.2)[0]:
            marker=p.stdout.readline().strip()
            if marker:break
    if not marker.startswith("READY "):
        try:p.terminate();p.wait(timeout=3)
        except Exception:p.kill();p.wait()
        out=p.stdout.read() if p.stdout else ""
        err=p.stderr.read() if p.stderr else ""
        raise RuntimeError("server readiness failed; marker="+marker+" stdout="+out[-1000:]+" stderr="+err[-1500:])
    return p,marker,argv

def median(xs):
    return sorted(xs)[len(xs)//2] if len(xs)%2 else (sorted(xs)[len(xs)//2-1]+sorted(xs)[len(xs)//2])/2

def bootstrap_ci(xs,seed):
    rng=random.Random(seed);n=len(xs);vals=[]
    for _ in range(10000):
        vals.append(median([rng.choice(xs) for _ in range(n)]))
    vals.sort()
    return vals[249],vals[9749]

def save_json(path,obj):
    path.write_text(json.dumps(obj,indent=2,sort_keys=True)+"\n")

def main():
    ap=argparse.ArgumentParser()
    ap.add_argument("--trials",type=int,default=5)
    ap.add_argument("--warmup",type=int,default=10)
    ap.add_argument("--measure",type=int,default=20)
    ap.add_argument("--resume",action="store_true")
    ap.add_argument("--concurrency",default="1")
    args=ap.parse_args()
    concs=[int(x) for x in args.concurrency.split(",")]
    cases=[("S01","native"),("S01","portable"),("S02","native"),("S02","portable"),("APP01","portable")]
    blocks=[]
    for case,track in cases:
        for c in concs if case!="APP01" else concs[:1]:
            blocks.append((case,track,c))
    RUN.mkdir(parents=True,exist_ok=True);(RUN/"raw").mkdir(exist_ok=True)
    rng=random.Random(SEED);tasks=[];schedule=[]
    for case,track,c in blocks:
        for trial in range(1,args.trials+1):
            order=list(RUNTIMES);rng.shuffle(order)
            schedule.append({"case_id":case,"track":track,"variant":f"c{c}",
                             "trial":trial,"runtime_order":order})
            for runtime in order:tasks.append((case,track,c,trial,runtime))
    save_json(RUN/"schedule.json",{"seed":SEED,"tasks":schedule,
             "warmup_seconds":args.warmup,"measurement_seconds":args.measure})
    completed={}
    if args.resume:
        for m in (RUN/"raw").rglob("metadata.json"):
            try:
                x=json.loads(m.read_text());completed[(x["case_id"],x["track"],x["variant"],x["trial"],x["runtime"])]=x
            except Exception:pass
    for index,(case,track,c,trial,runtime) in enumerate(tasks,1):
        key=(case,track,f"c{c}",trial,runtime)
        if key in completed:continue
        outdir=RUN/"raw"/case/track/f"c{c}"/runtime/f"trial-{trial:02d}"
        outdir.mkdir(parents=True,exist_ok=True)
        port=32000
        started=time.perf_counter()
        server=None
        stop=None
        monitor=None
        try:
            server,ready,server_argv=open_server(runtime,case,track,port)
            rss_samples=[]
            stop=threading.Event()
            server_pid=server.pid
            def watch(pid=server_pid, stop_event=stop):
                while not stop_event.wait(.1):
                    v=proc_rss(pid)
                    if v is not None:rss_samples.append(v)
            monitor=threading.Thread(target=watch,daemon=True);monitor.start()
            warm, warm_argv=run_client(case,c,args.warmup,port)
            warm_data=json.loads(warm.stdout) if warm.stdout else {}
            with gzip.open(outdir/"warmup-driver.json.gz","wt") as f:f.write(warm.stdout)
            (outdir/"warmup-stderr.txt").write_text(warm.stderr)
            cpu0=proc_cpu(server.pid)
            measure,measure_argv=run_client(case,c,args.measure,port)
            cpu1=proc_cpu(server.pid)
            with gzip.open(outdir/"measurement-driver.json.gz","wt") as f:f.write(measure.stdout)
            (outdir/"measurement-stderr.txt").write_text(measure.stderr)
            data=json.loads(measure.stdout) if measure.stdout else {}
            good=(warm.returncode==0 and warm_data.get("valid") is True and
                  measure.returncode==0 and data.get("valid") is True and
                  data.get("failed_operations")==0 and data.get("valid_operations",0)>0)
            status="PASS" if good else ("FAILED_CORRECTNESS" if measure.returncode==0 else "FAILED_RUNTIME")
            metadata={"case_id":case,"track":track,"variant":f"c{c}","runtime":runtime,
                      "trial":trial,"status":status,"exit_code":measure.returncode,
                      "warmup_exit_code":warm.returncode,"ready_marker":ready,
                      "runtime_argv":server_argv,"warmup_argv":warm_argv,"measure_argv":measure_argv,
                      "warmup_summary":{k:warm_data.get(k) for k in ("operations","valid_operations","failed_operations","valid","client_cpu_percent_of_4_cores")},
                      "elapsed_seconds":data.get("elapsed_seconds"),
                      "valid_operations":data.get("valid_operations"),"failed_operations":data.get("failed_operations"),
                      "primary_value":data.get("primary_value"),
                      "p50_ms":data.get("p50_ms"),"p90_ms":data.get("p90_ms"),
                      "p95_ms":data.get("p95_ms"),"p99_ms":data.get("p99_ms"),"max_ms":data.get("max_ms"),
                      "error_percent":data.get("error_percent"),
                      "client_cpu_seconds":data.get("client_cpu_seconds"),
                      "client_cpu_percent_of_4_cores":data.get("client_cpu_percent_of_4_cores"),
                      "server_cpu_seconds_measurement":(cpu1-cpu0) if cpu0 is not None and cpu1 is not None else None,
                      "server_sampled_peak_rss_mib":max(rss_samples) if rss_samples else None,
                      "client_errors":data.get("errors",[])[:20],
                      "raw_latency_samples":"measurement-driver.json.gz",
                      "process_wall_seconds":time.perf_counter()-started,
                      "raw_path":str(outdir.relative_to(RUN))}
        except Exception as e:
            metadata={"case_id":case,"track":track,"variant":f"c{c}","runtime":runtime,"trial":trial,
                      "status":"FAILED_HARNESS","reason":repr(e),"raw_path":str(outdir.relative_to(RUN))}
            (outdir/"harness-error.txt").write_text(repr(e)+"\n")
        finally:
            if stop is not None:stop.set()
            if monitor is not None:monitor.join(timeout=1)
            if server is not None:
                try:server.terminate();server.wait(timeout=5)
                except Exception:
                    try:server.kill();server.wait(timeout=5)
                    except Exception:pass
                if server.stdout:server.stdout.close()
                if server.stderr:server.stderr.close()
            save_json(outdir/"metadata.json",metadata)
        completed[key]=metadata
        with (RUN/"commands.jsonl").open("a") as f:f.write(json.dumps(metadata,sort_keys=True)+"\n")
        save_json(RUN/"progress.json",{"finished_samples":len(completed),"planned_samples":len(tasks),
                                      "last_key":[case,track,f"c{c}",trial,runtime]})
        print(f"[{index}/{len(tasks)}] {case}/{track}/c{c} {runtime} trial {trial}: {metadata['status']}",flush=True)
    (RUN/"results.partial.json").write_text(json.dumps({"run_id":"quick-http-v2-20261229",
        "manifest_sha256":MANIFEST_SHA,"lock_sha256":"PENDING_LOCK_SHA256","records_seen":len(completed),
        "progress":json.loads((RUN/"progress.json").read_text())},indent=2)+"\n")
    print(json.dumps(json.loads((RUN/"progress.json").read_text()),sort_keys=True))

if __name__=="__main__":main()
