for i := 0; i < 10; i++ {
    if i == 2 {
        continue
    }
    if i == 5 {
        break
    }
    print("c-style", i)
}
let n = 3
while n > 0 {
    print("while", n)
    n--
}
for {
    n++
    if n >= 2 {
        break
    }
}
print("n", n)
for i in 2..5 {
    print("range", i)
}
for i, v in ["a", "b"] {
    print(i, v)
}
for ch in "héllo" {
    print(ch)
}
let grade = (score: int): string => {
    if score >= 90 {
        return "A"
    } else if score >= 80 {
        return "B"
    } else {
        return "C"
    }
}
print(grade(95), grade(85), grade(10))
let k = 0
for i in 0..3 {
    for j in 0..3 {
        if j > i {
            break
        }
        k += 1
    }
}
print("k", k)
