c = {}
for i in range(1000000):
    k = (i * 7919) % 100003
    c[k] = c.get(k, 0) + 1
hits = 0
for i in range(1000000):
    v = c.get(i)
    if v is not None:
        hits += v
print(len(c), hits)
