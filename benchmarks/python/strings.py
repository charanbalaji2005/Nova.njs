p = [f"item-{i}" for i in range(300000)]
s = ",".join(p)
u = s.upper()
print(len(s), "true" if "ITEM-299999" in u else "false", len(s.split(",")))
