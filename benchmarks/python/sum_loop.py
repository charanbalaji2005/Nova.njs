s = 0
for i in range(50000000):
    m = i % 1000
    s += m * m % 7
print(s)
