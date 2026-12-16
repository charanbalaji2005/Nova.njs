// Starts `nova lsp` (diagnostics, formatting) and registers `nova dap` as the
// debug adapter for "novajs" launch configurations.
const vscode = require("vscode");
const { LanguageClient } = require("vscode-languageclient/node");

let client;

function novaPath() {
  return vscode.workspace.getConfiguration("novajs").get("serverPath") || "nova";
}

function activate(context) {
  const serverOptions = { command: novaPath(), args: ["lsp"] };
  const clientOptions = { documentSelector: [{ scheme: "file", language: "novajs" }] };
  client = new LanguageClient("novajs", "NovaJS Language Server", serverOptions, clientOptions);
  client.start();
  context.subscriptions.push({ dispose: () => client && client.stop() });

  context.subscriptions.push(
    vscode.debug.registerDebugAdapterDescriptorFactory("novajs", {
      createDebugAdapterDescriptor() {
        return new vscode.DebugAdapterExecutable(novaPath(), ["dap"]);
      },
    })
  );
}

function deactivate() {
  return client ? client.stop() : undefined;
}

module.exports = { activate, deactivate };
