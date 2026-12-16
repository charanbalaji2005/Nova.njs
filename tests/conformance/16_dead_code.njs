// a statement after return is dead code but must not break return analysis
func f(): int {
    return 1
    print("never")
}
print(f())
