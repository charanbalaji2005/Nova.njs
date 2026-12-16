import threading, queue
q = queue.Queue(1024)
n = 1000000
def prod():
    for i in range(n):
        q.put(i)
    q.put(None)
threading.Thread(target=prod).start()
s = 0
while True:
    v = q.get()
    if v is None:
        break
    s += v
print(s)
