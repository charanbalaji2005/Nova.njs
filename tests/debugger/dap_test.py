#!/usr/bin/env python3
"""End-to-end test of `nova dap` (Debug Adapter Protocol over gdb).

Drives the adapter exactly like an editor would and checks breakpoints,
conditions, stack frames, variables (with array children), evaluate,
stepping, program output, exit, and stopping on a NovaJS panic.
"""
import json, os, subprocess, sys, threading, queue

HERE = os.path.dirname(os.path.abspath(__file__))
NOVA = os.environ.get("NOVA", os.path.join(HERE, "..", "..", "target", "release", "nova"))


class Client:
    def __init__(self):
        self.p = subprocess.Popen([NOVA, "dap"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
        self.seq = 0
        self.q = queue.Queue()
        threading.Thread(target=self.reader, daemon=True).start()
        self.events = []

    def reader(self):
        f = self.p.stdout
        while True:
            line = f.readline()
            if not line:
                return
            if line.startswith(b"Content-Length:"):
                n = int(line.split(b":")[1])
                f.readline()
                self.q.put(json.loads(f.read(n)))

    def req(self, cmd, args=None):
        self.seq += 1
        body = json.dumps({"seq": self.seq, "type": "request", "command": cmd, "arguments": args or {}}).encode()
        self.p.stdin.write(b"Content-Length: %d\r\n\r\n" % len(body) + body)
        self.p.stdin.flush()
        while True:
            m = self.q.get(timeout=60)
            if m["type"] == "event":
                self.events.append(m)
                continue
            if m.get("request_seq") == self.seq:
                return m

    def wait_event(self, name, timeout=60):
        for i, e in enumerate(self.events):
            if e["event"] == name:
                return self.events.pop(i)
        while True:
            m = self.q.get(timeout=timeout)
            if m["type"] == "event" and m["event"] == name:
                return m
            if m["type"] == "event":
                self.events.append(m)


def check(cond, msg):
    if not cond:
        print("FAIL:", msg)
        sys.exit(1)
    print("PASS:", msg)


def scenario_breakpoints():
    c = Client()
    r = c.req("initialize", {"adapterID": "novajs"})
    check(r["success"] and r["body"]["supportsConditionalBreakpoints"], "initialize advertises capabilities")
    r = c.req("launch", {"program": os.path.join(HERE, "demo.njs")})
    check(r["success"], "launch builds the program with debug info and starts gdb")
    c.wait_event("initialized")
    src = os.path.join(HERE, "demo.njs")
    r = c.req("setBreakpoints", {"source": {"path": src}, "breakpoints": [{"line": 11, "condition": "v == 20"}]})
    check(r["body"]["breakpoints"][0]["verified"], "conditional breakpoint at demo.njs:11 is verified")
    c.req("setExceptionBreakpoints", {"filters": ["panic"]})
    c.req("configurationDone")
    ev = c.wait_event("stopped")
    check(ev["body"]["reason"] == "breakpoint", "stopped at the breakpoint")
    tid = ev["body"]["threadId"]
    th = c.req("threads")
    check(any(t["id"] == tid for t in th["body"]["threads"]), "threads lists the stopped thread")
    st = c.req("stackTrace", {"threadId": tid})["body"]["stackFrames"]
    check(st[0]["name"] == "total" and st[0]["line"] == 11, "top frame is total() at line 11")
    check(any(f["name"] == "main" and f.get("line") == 18 for f in st), "caller frame is the top-level code at line 18")
    sc = c.req("scopes", {"frameId": st[0]["id"]})["body"]["scopes"]
    vs = c.req("variables", {"variablesReference": sc[0]["variablesReference"]})["body"]["variables"]
    vals = {v["name"]: v for v in vs}
    check(vals["sum"]["value"] == "10" and vals["v"]["value"] == "20", "locals: sum = 10, v = 20 (condition respected)")
    check(vals["xs"]["variablesReference"] > 0, "array variable is expandable")
    kids = c.req("variables", {"variablesReference": vals["xs"]["variablesReference"]})["body"]["variables"]
    check([k["value"] for k in kids] == ["10", "20", "30"], "array children are 10, 20, 30")
    ev = c.req("evaluate", {"expression": "sum + v", "frameId": st[0]["id"]})
    check(ev["body"]["result"] == "30", "evaluate `sum + v` = 30")
    c.req("next", {"threadId": tid})
    ev = c.wait_event("stopped")
    st = c.req("stackTrace", {"threadId": tid})["body"]["stackFrames"]
    check(ev["body"]["reason"] == "step" and st[0]["name"] == "total", "step stays in total()")
    c.req("setBreakpoints", {"source": {"path": src}, "breakpoints": []})
    c.req("continue", {"threadId": tid})
    ex = c.wait_event("exited")
    check(ex["body"]["exitCode"] == 0, "program exits with code 0")
    out = "".join(e["body"]["output"] for e in c.events if e["event"] == "output")
    check('nova Point{x: 4.5, y: 6} 60' in out, "program output is forwarded")
    c.req("disconnect")


def scenario_panic():
    c = Client()
    c.req("initialize", {"adapterID": "novajs"})
    c.req("launch", {"program": os.path.join(HERE, "panics.njs")})
    c.wait_event("initialized")
    c.req("setExceptionBreakpoints", {"filters": ["panic"]})
    c.req("configurationDone")
    ev = c.wait_event("stopped")
    check(ev["body"]["reason"] == "exception", "stops on the out-of-bounds panic")
    st = c.req("stackTrace", {"threadId": ev["body"]["threadId"]})["body"]["stackFrames"]
    njs = [f for f in st if "source" in f]
    check(njs[0]["name"] == "check" and njs[0]["line"] == 4, "first NovaJS frame is check() at line 4")
    c.req("disconnect")


scenario_breakpoints()
scenario_panic()
print("all DAP checks passed")
