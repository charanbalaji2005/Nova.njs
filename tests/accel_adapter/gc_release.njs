// test: skip (needs NOVA_GPUX_LIB; run by scripts/accel_adapter_test.sh)
// device buffers are released when their tensors are collected
let g = device.gpux(0)
let total = 0.0
for i in 0..300 {
    let t = tensor.ones(1000).to(g)
    total = total + (t * 2.0).sum()
    if i % 100 == 99 {
        runtime.gc.collect()
    }
}
runtime.gc.collect()
println(total)
