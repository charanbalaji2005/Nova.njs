# gdb pretty-printers for NovaJS values (loaded by `nova debug` and the DAP adapter).
import gdb


def _name(t):
    return t.name or ""


class StringPrinter:
    def __init__(self, v):
        self.v = v

    def to_string(self):
        if int(self.v) == 0:
            return '""'
        try:
            s = self.v.dereference()
            n = int(s["len"])
        except gdb.MemoryError:
            return "<uninitialized>"
        if n < 0 or n > (1 << 32):
            return "<uninitialized>"
        if n == 0:
            return '""'
        data = s["data"].string(encoding="utf-8", errors="replace", length=min(n, 4096))
        return '"' + data.replace("\\", "\\\\").replace('"', '\\"') + ('..."' if n > 4096 else '"')


class ArrayPrinter:
    def __init__(self, v):
        self.v = v

    def _len(self):
        if int(self.v) == 0:
            return 0
        try:
            n = int(self.v.dereference()["len"])
        except gdb.MemoryError:
            return -1
        return n if 0 <= n <= (1 << 32) else -1

    def to_string(self):
        n = self._len()
        if n < 0:
            return "<uninitialized>"
        return "array of %d" % n

    def children(self):
        n = min(self._len(), 1000)
        if n <= 0:
            return
        a = self.v.dereference()
        data = a["data"]
        for i in range(n):
            yield "[%d]" % i, (data + i).dereference()

    def display_hint(self):
        return "array"


class OptionalPrinter:
    def __init__(self, v):
        self.v = v

    def to_string(self):
        if int(self.v["present"]) == 0:
            return "nil"
        return self.v["value"]


def lookup(v):
    t = v.type
    n = _name(t)
    if n == "string":
        return StringPrinter(v.cast(t.strip_typedefs()))
    if n.endswith("[]"):
        return ArrayPrinter(v.cast(t.strip_typedefs()))
    if n.endswith("?") and t.strip_typedefs().code == gdb.TYPE_CODE_STRUCT:
        return OptionalPrinter(v)
    return None


gdb.pretty_printers.append(lookup)
# stop when a NovaJS program panics
gdb.execute("set breakpoint pending on", to_string=True)
