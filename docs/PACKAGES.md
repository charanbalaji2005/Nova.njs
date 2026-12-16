# NovaPM

```toml
# nova.toml
[package]
name = "app"
version = "0.1.0"
entry = "src/main.njs"      # for libraries: the file `import "name"` loads (default src/lib.njs)

[dependencies]
textkit = "^0.1"                                     # registry
localmath = { path = "../localmath" }                # path
gitlib = { git = "https://example.com/gitlib.git", tag = "v1.0.0" }   # or rev / branch

[registry]
default = "http://localhost:7878"
```

| Command | |
|---|---|
| `nova add name[@req] [--path P \| --git URL --tag/--rev/--branch] [--registry URL]` | add and install (manifest and lock are restored if resolution fails) |
| `nova remove name` | remove and prune |
| `nova install [--locked] [--offline]` | install exactly what `nova.lock` says (re-resolving only what changed) |
| `nova update [name...]` | newest versions allowed by the requirements |
| `nova lock`, `nova tree` | write the lock without installing; print the graph |
| `nova search text` | registry search |
| `nova vendor` | copy dependencies to `vendor/` (used when `nova_modules/` is absent) |
| `nova package [--list]` | reproducible `target/package/<name>-<version>.tar.gz` + sha256 |
| `nova publish [--dry-run]` | upload (only registry dependencies allowed) |
| `nova login --registry URL [--token T]` | verify and store the token in `~/.nova/credentials.toml` (0600) |
| `nova audit` | registry advisories, modified git checkouts, declared scripts; exit 1 on problems |
| `nova registry serve [--dir D] [--port N]`, `nova registry add-user NAME` | self-hosted registry |

`import "textkit"` loads the package's entry file from `nova_modules/textkit`
(searched upwards from the importing file, then `vendor/`).

## Security model

* Archives are checked against the sha256 in the registry index **and** in
  `nova.lock` before extraction; a mismatch aborts the install.
* Extraction (client and server) refuses absolute paths, `..`, symlinks, hard
  links, devices, more than 20 000 entries or 256 MiB unpacked; it extracts to
  a temporary directory and renames only on success.
* `[scripts]` in a manifest are **never executed**; install and audit say so.
* Versions are immutable; only the first publisher of a name may publish or
  yank it. Tokens are random 256-bit values; the registry stores only their
  sha256.
* Git is run with hooks disabled and without credential prompts.

## Limitations

* Packages are compiled into the importer's namespace (no per-package
  namespaces); name clashes are reported as duplicate definitions.
* One version per package name; the resolver iterates to a fixpoint choosing
  the highest version satisfying all requirements, without backtracking.
* The registry server speaks plain HTTP: put a TLS proxy in front of it.
* There is no public registry; the registry is self-hosted.
