// exit: 2
// An explicit device request with no usable device must fail with the reason,
// never silently run elsewhere. (gpux is used because no adapter is configured
// by default on any machine; CUDA availability depends on the host.)
let a = tensor.ones(4, 4)
let r = accelerate(device: "gpux") { a @ a }
print(r)
