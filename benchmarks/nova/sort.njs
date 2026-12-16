let n = 2000000
let xs: int[] = []
let x = 12345
for i in 0..n {
    x = (x * 1103515245 + 12345) % 2147483648
    xs.push(x)
}
xs.sort()
print(xs[0] + xs[n / 2] + xs[n - 1])
