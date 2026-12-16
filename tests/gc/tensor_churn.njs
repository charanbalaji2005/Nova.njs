// 200 tensors of 1M floats (1.6 GB in total) created and dropped:
// tensor data is external memory and must be reclaimed by finalisers
let acc = 0.0
for i in 0..200 {
    let t = tensor.full(1.0, 1000000)
    acc += t.sum()
}
print(acc)
print("heap bounded:", runtime.memory.heapBytes() < 64 * 1024 * 1024)
