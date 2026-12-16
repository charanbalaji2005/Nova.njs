// 2M short-lived strings: the heap must stay small (would be ~100 MB without a collector)
let last = ""
for i in 0..2000000 {
    last = `item-${i}-${i * 2}`
}
print(last)
print("heap bounded:", runtime.memory.heapBytes() < 32 * 1024 * 1024)
print("collected:", runtime.memory.collections() > 0)
