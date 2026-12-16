// Errors are values; optionals make absence explicit.
struct Config { port: int, host: string }

func parsePort(s: string): (int, error) {
    let n, err = s.toInt()
    if err != nil {
        return 0, error(`invalid port "${s}"`)
    }
    if n < 1 || n > 65535 {
        return 0, error(`port ${n} out of range`)
    }
    return n, nil
}

func loadConfig(text: string): (Config, error) {
    let parts = text.split(":")
    if len(parts) != 2 {
        return Config { port: 0, host: "" }, error("expected host:port")
    }
    let port, err = parsePort(parts[1])
    if err != nil {
        return Config { port: 0, host: "" }, err
    }
    return Config { port: port, host: parts[0] }, nil
}

for input in ["localhost:8080", "example.com:99999", "nonsense"] {
    let cfg, err = loadConfig(input)
    if err != nil {
        print("error:", err)
        continue
    }
    print("ok:", cfg)
}

let nickname: string? = nil
print("hello,", nickname ?? "stranger")
