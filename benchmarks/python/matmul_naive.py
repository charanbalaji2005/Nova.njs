n = 256
a = [(i % 13) * 0.5 for i in range(n * n)]
b = [(i % 7) * 0.25 for i in range(n * n)]
c = [0.0] * (n * n)
for i in range(n):
    for k in range(n):
        aik = a[i * n + k]
        row = i * n
        kr = k * n
        for j in range(n):
            c[row + j] += aik * b[kr + j]
print(int(sum(c)))
