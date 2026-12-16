# NovaJS for VS Code

Syntax highlighting for `.njs` files plus diagnostics (type errors, lint
warnings) and document formatting from the `nova lsp` language server.

Install for development:

```sh
cd vscode-extension
npm install            # fetches vscode-languageclient
# then in VS Code: "Developer: Install Extension from Location..." and pick this folder
```

Set `novajs.serverPath` if `nova` is not on your `PATH`. Status: experimental,
not published to the marketplace.
