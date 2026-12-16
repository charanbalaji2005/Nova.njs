import json
def score(i):
    s = (i % 100) * 0.5
    return int(s) if s.is_integer() else s  # match JS/Go number formatting
rs = [{"id": i, "name": f"user{i}", "score": score(i), "tags": ["a", "b"]} for i in range(100000)]
print(len(json.dumps(rs, separators=(",", ":"))))
