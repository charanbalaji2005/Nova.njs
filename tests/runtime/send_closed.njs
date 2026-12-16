// exit: 2
let c = chan<int>(1)
c.close()
c.send(1)
