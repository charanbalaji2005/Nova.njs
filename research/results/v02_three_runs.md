# Planner evaluation, NovaJS 0.2.0, three independent runs (2026-12-17)

Same 2-vCPU VM, `python3 research/analyze.py` three times. Geometric mean of policy/oracle time over 32 (op, size) points; lower is better.

| condition | policy | run 1 | run 2 | run 3 |
|---|---|---|---|---|
| model | planner | 1.09 | 1.17 | 1.19 |
| model | parallel-only | 1.29 | 1.21 | 1.23 |
| model | simd-only | 1.20 | 1.31 | 1.17 |
| model | static | 1.44 | 1.39 | 1.39 |
| history-cold | planner | 1.21 | 1.22 | 1.17 |
| history-warm | planner | 1.24 | 1.23 | 1.18 |

v0.1 (single run, earlier session, possibly different host): model planner 1.23, history-warm planner 1.11, parallel-only 1.22, static 1.37. The v0.1 observation that warm history improves the planner did not reproduce in 0.2.0.
