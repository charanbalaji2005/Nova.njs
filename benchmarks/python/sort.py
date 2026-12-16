n = 2000000
a = []
x = 12345
for i in range(n):
    x = (x * 1103515245 + 12345) % 2147483648
    a.append(x)
a.sort()
print(a[0] + a[n // 2] + a[n - 1])
