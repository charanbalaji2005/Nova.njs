#!/usr/bin/env python3
"""Reproducible cross-language benchmark harness for NovaJS.

Builds every implementation once (recording compile time), runs each N times
(after one warm-up run), records wall-clock statistics and peak RSS, checks
that all implementations of a benchmark print the same checksum, and writes
results/results.{csv,json}, results/RESULTS.md and results/chart.png.

Nothing here is estimated: every number in the output files is measured.
"""
import json, os, platform, statistics, subprocess, sys, time, shutil, datetime

ROOT = os.path.dirname(os.path.abspath(__file__))
NOVA = os.environ.get("NOVA", os.path.join(ROOT, "..", "target", "release", "nova"))
BIN = os.path.join(ROOT, "bin")
RES = os.path.join(ROOT, "results")
RUNS = int(os.environ.get("RUNS", "5"))
SLOW_RUNS = int(os.environ.get("SLOW_RUNS", "3"))
ONLY = set(sys.argv[1:])

LANGS = {
    "nova":   {"ext": ".njs", "build": lambda s, o: [NOVA, "build", "--release", "--native-cpu", s, "-o", o]},
    "nova-wrap": {"ext": ".njs", "dir": "nova", "build": lambda s, o: [NOVA, "build", "--release", "--native-cpu", "--overflow=wrap", s, "-o", o]},
    "c":      {"ext": ".c",   "build": lambda s, o: ["gcc", "-O2", "-march=native", s, "-o", o]},
    "rust":   {"ext": ".rs",  "build": lambda s, o: ["rustc", "-C", "opt-level=3", "-C", "target-cpu=native", s, "-o", o]},
    "go":     {"ext": ".go",  "build": lambda s, o: ["go", "build", "-o", o, s]},
    "node":   {"ext": ".js",  "dir": "js", "run": lambda s: ["node", s]},
    "bun":    {"ext": ".js",  "dir": "js", "run": lambda s: ["bun", s]},
    "python": {"ext": ".py",  "run": lambda s: ["python3", s]},
}
BENCHES = ["hello", "fib", "sum_loop", "sieve", "sort", "hashmap", "strings", "matmul_naive", "json", "channels", "tensor_matmul"]
PY_NAME = {"json": "json_bench"}
DESC = {
    "hello": "cold start: print one line",
    "fib": "recursive fib(32): call overhead",
    "sum_loop": "50M-iteration integer loop",
    "sieve": "sieve of Eratosthenes to 2e7 (array writes)",
    "sort": "sort 2M pseudo-random int64",
    "hashmap": "1M increments + 1M lookups in an int map",
    "strings": "build/join/upper/split 300k strings",
    "matmul_naive": "256^3 triple-loop float64 matmul (codegen)",
    "json": "serialise 100k records to JSON",
    "channels": "1M ints through a 1024-slot channel",
    "tensor_matmul": "1024^3 float64 matmul: nova accelerate vs numpy/BLAS vs naive C",
}

def which(cmd):
    return shutil.which(cmd) is not None

def run_once(cmd):
    t = time.perf_counter()
    p = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, env={**os.environ, "NOVA_NO_PROFILE_SAVE": "1"})
    out, err = p.communicate()
    _, status, ru = os.wait4(p.pid, 0) if False else (None, p.returncode, None)
    dt = (time.perf_counter() - t) * 1000.0
    return dt, p.returncode, out.decode().strip(), err.decode()

def run_with_rss(cmd):
    # use /usr/bin/time-free approach: os.wait4 gives per-child rusage
    t = time.perf_counter()
    p = subprocess.Popen(cmd, stdout=subprocess.PIPE, stderr=subprocess.PIPE, env={**os.environ, "NOVA_NO_PROFILE_SAVE": "1"})
    out = p.stdout.read(); err = p.stderr.read()
    _, status, ru = os.wait4(p.pid, 0)
    dt = (time.perf_counter() - t) * 1000.0
    code = os.waitstatus_to_exitcode(status)
    return dt, code, out.decode().strip(), err.decode(), ru.ru_maxrss / 1024.0

def pct(v, p):
    s = sorted(v)
    return s[min(len(s) - 1, int(round(p * (len(s) - 1))))]

def main():
    os.makedirs(BIN, exist_ok=True); os.makedirs(RES, exist_ok=True)
    rows = []
    for b in BENCHES:
        if ONLY and b not in ONLY:
            continue
        for lang, cfg in LANGS.items():
            d = cfg.get("dir", lang)
            name = PY_NAME.get(b, b) if lang == "python" else b
            src = os.path.join(ROOT, d, name + cfg["ext"])
            if not os.path.exists(src):
                continue
            tool = (cfg["run"](src)[0] if "run" in cfg else cfg["build"](src, "x")[0])
            if not (os.path.exists(tool) or which(tool)):
                continue
            compile_ms = None
            if "build" in cfg:
                exe = os.path.join(BIN, f"{lang}_{b}")
                t = time.perf_counter()
                r = subprocess.run(cfg["build"](src, exe), capture_output=True, env={**os.environ, "NOVA_BUILD_CACHE": os.path.join(BIN, ".novacache"), "GOCACHE": os.path.join(BIN, ".gocache")})
                compile_ms = (time.perf_counter() - t) * 1000.0
                if r.returncode != 0:
                    print(f"  BUILD FAILED {lang}/{b}: {r.stderr.decode()[:400]}")
                    continue
                cmd = [exe]
            else:
                cmd = cfg["run"](src)
            runs = SLOW_RUNS if lang == "python" else RUNS
            run_with_rss(cmd)  # warm-up (page cache, JIT caches)
            times, rss, out = [], [], None
            ok = True
            for _ in range(runs):
                dt, code, o, e, m = run_with_rss(cmd)
                if code != 0:
                    print(f"  RUN FAILED {lang}/{b}: {e[:300]}"); ok = False; break
                times.append(dt); rss.append(m); out = o
            if not ok:
                continue
            row = {
                "benchmark": b, "language": lang, "runs": runs,
                "median_ms": statistics.median(times), "mean_ms": statistics.mean(times),
                "stdev_ms": statistics.stdev(times) if len(times) > 1 else 0.0,
                "variance_ms2": statistics.variance(times) if len(times) > 1 else 0.0,
                "p95_ms": pct(times, 0.95), "p99_ms": pct(times, 0.99), "min_ms": min(times),
                "peak_rss_mib": max(rss), "compile_ms": compile_ms,
                "binary_kib": (os.path.getsize(cmd[0]) / 1024.0) if "build" in cfg else None,
                "output": out,
            }
            rows.append(row)
            print(f"{b:<14}{lang:<8}{row['median_ms']:>10.1f} ms  (p95 {row['p95_ms']:.1f}, rss {row['peak_rss_mib']:.0f} MiB){'' if compile_ms is None else f'  build {compile_ms:.0f} ms'}  -> {out[:40]}")
    # checksum validation
    for b in {r["benchmark"] for r in rows}:
        outs = {r["language"]: r["output"] for r in rows if r["benchmark"] == b}
        ref = outs.get("c") or outs.get("go") or outs.get("nova")
        for r in rows:
            if r["benchmark"] == b:
                r["output_matches"] = (r["output"] == ref) or b == "tensor_matmul" and r["output"].lower() == ref.lower()
    meta = {
        "date": datetime.datetime.now().isoformat(timespec="seconds"),
        "machine": platform.platform(), "python": platform.python_version(),
        "cpu": next((l.split(":")[1].strip() for l in open("/proc/cpuinfo") if l.startswith("model name")), "?"),
        "cores": os.cpu_count(), "runs": RUNS, "slow_runs_python": SLOW_RUNS,
        "versions": {k: v for k, v in {
            "nova": subprocess.run([NOVA, "version"], capture_output=True, text=True).stdout.split("\n")[0],
            "gcc": subprocess.run(["gcc", "--version"], capture_output=True, text=True).stdout.split("\n")[0] if which("gcc") else None,
            "rustc": subprocess.run(["rustc", "--version"], capture_output=True, text=True).stdout.strip() if which("rustc") else None,
            "go": subprocess.run(["go", "version"], capture_output=True, text=True).stdout.strip() if which("go") else None,
            "node": subprocess.run(["node", "--version"], capture_output=True, text=True).stdout.strip() if which("node") else None,
            "bun": subprocess.run(["bun", "--version"], capture_output=True, text=True).stdout.strip() if which("bun") else None,
            "python": platform.python_version(),
        }.items()},
    }
    tag = "results" if not ONLY else "results-partial"
    with open(os.path.join(RES, f"{tag}.json"), "w") as f:
        json.dump({"meta": meta, "rows": rows}, f, indent=2)
    keys = ["benchmark", "language", "runs", "median_ms", "mean_ms", "stdev_ms", "variance_ms2", "p95_ms", "p99_ms", "min_ms", "peak_rss_mib", "compile_ms", "binary_kib", "output_matches"]
    with open(os.path.join(RES, f"{tag}.csv"), "w") as f:
        f.write(",".join(keys) + "\n")
        for r in rows:
            f.write(",".join("" if r.get(k) is None else (f"{r[k]:.4f}" if isinstance(r[k], float) else str(r[k])) for k in keys) + "\n")
    # markdown table
    langs = [l for l in LANGS if any(r["language"] == l for r in rows)]
    md = [f"# Benchmark results\n\nMeasured {meta['date']} on {meta['cpu']} ({meta['cores']} logical cores), {meta['machine']}.",
          f"Median wall-clock time in ms over {RUNS} runs ({SLOW_RUNS} for Python) after one warm-up run; includes process start-up.",
          "`✗` marks an output that does not match the reference checksum. Empty cell: no implementation.\n",
          "| benchmark | what it measures | " + " | ".join(langs) + " |", "|---|---|" + "---|" * len(langs)]
    for b in BENCHES:
        cells = []
        for l in langs:
            r = next((r for r in rows if r["benchmark"] == b and r["language"] == l), None)
            cells.append("" if r is None else f"{r['median_ms']:.1f}{'' if r.get('output_matches', True) else ' ✗'}")
        if any(cells):
            md.append(f"| {b} | {DESC[b]} | " + " | ".join(cells) + " |")
    md.append("\nCompile times (ms) and binary sizes (KiB) for compiled languages:\n")
    md.append("| benchmark | " + " | ".join(f"{l} build ms / KiB" for l in ["nova", "c", "rust", "go"] if l in langs) + " |")
    md.append("|---|" + "---|" * len([l for l in ["nova", "c", "rust", "go"] if l in langs]))
    for b in BENCHES:
        cells = []
        for l in ["nova", "c", "rust", "go"]:
            if l not in langs:
                continue
            r = next((r for r in rows if r["benchmark"] == b and r["language"] == l), None)
            cells.append("" if r is None or r["compile_ms"] is None else f"{r['compile_ms']:.0f} / {r['binary_kib']:.0f}")
        if any(cells):
            md.append(f"| {b} | " + " | ".join(cells) + " |")
    md.append("\nVersions: " + ", ".join(f"{k}: {v}" for k, v in meta["versions"].items() if v))
    with open(os.path.join(RES, "RESULTS.md" if not ONLY else "RESULTS-partial.md"), "w") as f:
        f.write("\n".join(md) + "\n")
    try:
        import matplotlib; matplotlib.use("Agg"); import matplotlib.pyplot as plt
        bs = [b for b in BENCHES if b != "hello" and any(r["benchmark"] == b for r in rows)]
        fig, ax = plt.subplots(figsize=(12, 5))
        w = 0.8 / max(1, len(langs))
        for i, l in enumerate(langs):
            ys = []
            for b in bs:
                r = next((r for r in rows if r["benchmark"] == b and r["language"] == l), None)
                ys.append(r["median_ms"] if r else 0)
            ax.bar([x + i * w for x in range(len(bs))], ys, w, label=l)
        ax.set_yscale("log"); ax.set_ylabel("median wall time (ms, log scale)")
        ax.set_xticks([x + 0.4 - w / 2 for x in range(len(bs))]); ax.set_xticklabels(bs, rotation=20)
        ax.legend(ncols=len(langs)); ax.set_title("NovaJS vs other languages (measured; lower is better)")
        fig.tight_layout(); fig.savefig(os.path.join(RES, "chart.png" if not ONLY else "chart-partial.png"), dpi=110)
    except Exception as e:
        print("chart skipped:", e)
    print(f"\nwrote {RES}/{tag}.json, .csv and markdown")

if __name__ == "__main__":
    main()
