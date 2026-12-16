#!/usr/bin/env python3
"""Run the planner evaluation under three conditions and analyse it.

Conditions (each a separate process, fresh planner cache unless noted):
  model        cost model only (NOVA_PLANNER_NO_HISTORY=1)
  history-cold cost model + history learned during this run
  history-warm second run reusing the history persisted by history-cold
Policies compared per (operation, size), using times measured in the same run:
  oracle (best explicit backend), cpu-only, simd-only, parallel-only,
  static threshold, and the planner (auto, measured directly; includes
  planner overhead and, on its first call, calibration).
All numbers are measurements; nothing is estimated.
"""
import csv, io, math, os, shutil, subprocess, sys, tempfile, json, statistics

HERE = os.path.dirname(os.path.abspath(__file__))
NOVA = os.environ.get("NOVA", os.path.join(HERE, "..", "target", "release", "nova"))
OUT = os.path.join(HERE, "results")
os.makedirs(OUT, exist_ok=True)

def run(cache, extra_env):
    env = {**os.environ, "NOVA_CACHE_DIR": cache, "NOVA_EXPLAIN_ACCEL": "1", **extra_env}
    exe = os.path.join(cache, "eval")
    subprocess.run([NOVA, "build", "--release", "--native-cpu", os.path.join(HERE, "planner_eval.njs"), "-o", exe], check=True, capture_output=True, env=env)
    r = subprocess.run([exe], capture_output=True, text=True, env=env, check=True)
    rows = [l.split(",") for l in r.stdout.strip().splitlines()]
    return [(op, int(n), mode, int(ns)) for op, n, mode, ns in rows], r.stderr

def static_choice(op, n):
    # a conventional fixed rule: parallelise "big" work, else sequential
    if op == "matmul":
        return "parallel" if n >= 128 else "cpu"
    return "parallel" if n >= 100_000 else "cpu"

def analyse(name, rows):
    t = {(op, n, m): ns for op, n, m, ns in rows}
    keys = sorted({(op, n) for op, n, _, _ in rows})
    pol = {p: [] for p in ["planner", "cpu-only", "simd-only", "parallel-only", "static"]}
    detail = []
    for op, n in keys:
        best_mode = min(["cpu", "simd", "parallel"], key=lambda m: t[(op, n, m)])
        oracle = t[(op, n, best_mode)]
        r = {"planner": t[(op, n, "auto")], "cpu-only": t[(op, n, "cpu")], "simd-only": t[(op, n, "simd")],
             "parallel-only": t[(op, n, "parallel")], "static": t[(op, n, static_choice(op, n))]}
        for p, v in r.items():
            pol[p].append(v / oracle)
        detail.append({"op": op, "size": n, "oracle_backend": best_mode, "oracle_ns": oracle, **{f"{p}_ns": v for p, v in r.items()}})
    summary = {}
    for p, ratios in pol.items():
        summary[p] = {
            "geomean_vs_oracle": math.exp(sum(math.log(x) for x in ratios) / len(ratios)),
            "within_10pct": sum(1 for x in ratios if x <= 1.10) / len(ratios),
            "worst": max(ratios),
        }
    with open(os.path.join(OUT, f"eval_{name}.csv"), "w", newline="") as f:
        w = csv.DictWriter(f, fieldnames=list(detail[0].keys()))
        w.writeheader(); w.writerows(detail)
    return summary, detail

def breakeven(detail):
    out = {}
    for op in sorted({d["op"] for d in detail}):
        ds = sorted([d for d in detail if d["op"] == op], key=lambda d: d["size"])
        be = next((d["size"] for d in ds if d["parallel-only_ns"] < d["cpu-only_ns"]), None)
        out[op] = be
    return out

def main():
    results = {}
    tmp = tempfile.mkdtemp(prefix="nova-planner-")
    c1 = os.path.join(tmp, "model"); os.makedirs(c1)
    c2 = os.path.join(tmp, "hist"); os.makedirs(c2)
    print("running: model only"); rows, err1 = run(c1, {"NOVA_PLANNER_NO_HISTORY": "1"})
    results["model"] = analyse("model", rows)
    print("running: history (cold)"); rows, err2 = run(c2, {})
    results["history-cold"] = analyse("history_cold", rows)
    print("running: history (warm)"); rows, err3 = run(c2, {})
    results["history-warm"] = analyse("history_warm", rows)
    open(os.path.join(OUT, "planner_report_warm.txt"), "w").write(err3)
    cal = next((l for l in err1.splitlines() if l.startswith("calibration:")), "")
    hw = next((l for l in err1.splitlines() if l.startswith("hardware:")), "")
    lines = ["# Planner evaluation results", "", f"{hw}", f"{cal}", "",
             "Ratio = policy time / oracle time (oracle = fastest explicit backend measured for that operation and size, in the same run). Lower is better; 1.00 is optimal.", "",
             "| condition | policy | geomean ratio | within 10% of oracle | worst case |", "|---|---|---|---|---|"]
    for cond, (summ, _) in results.items():
        for p, s in summ.items():
            if cond != "model" and p != "planner":
                continue
            lines.append(f"| {cond} | {p} | {s['geomean_vs_oracle']:.2f} | {s['within_10pct']*100:.0f}% | {s['worst']:.2f} |")
    lines += ["", "Break-even size where `parallel` first beats `cpu` (from the warm run):", ""]
    for op, be in breakeven(results["history-warm"][1]).items():
        lines.append(f"- {op}: {be if be is not None else 'never in tested range'}")
    lines += ["", "Per-size measurements: `results/eval_*.csv`; planner decisions of the warm run: `results/planner_report_warm.txt`."]
    open(os.path.join(OUT, "RESULTS.md"), "w").write("\n".join(lines) + "\n")
    json.dump({k: v[0] for k, v in results.items()}, open(os.path.join(OUT, "summary.json"), "w"), indent=2)
    print("\n".join(lines))
    shutil.rmtree(tmp, ignore_errors=True)

if __name__ == "__main__":
    main()
