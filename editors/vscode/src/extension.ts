import * as vscode from "vscode";
import { LanguageClient } from "vscode-languageclient/node";

let client: LanguageClient | undefined;

export function activate(context: vscode.ExtensionContext): void {
  context.subscriptions.push(
    vscode.commands.registerCommand("wizzy.restartServer", restart),
    vscode.workspace.onDidChangeConfiguration((change) => {
      if (change.affectsConfiguration("wizzy.server.path")) void restart();
    }),
    vscode.workspace.onDidGrantWorkspaceTrust(() => void start()),
  );
  void start();
}

export function deactivate(): Promise<void> | undefined {
  return client?.stop();
}

function serverPath(): string {
  const configured = vscode.workspace
    .getConfiguration("wizzy")
    .get<string>("server.path", "")
    .trim();
  return configured || "wzi";
}

async function start(): Promise<void> {
  if (client || !vscode.workspace.isTrusted) return;
  const starting = new LanguageClient(
    "wizzy",
    "Wizzy",
    { command: serverPath(), args: ["lsp"] },
    { documentSelector: [{ scheme: "file", language: "wzi" }] },
  );
  client = starting;
  try {
    await starting.start();
  } catch {
    if (client === starting) client = undefined;
  }
}

async function restart(): Promise<void> {
  const running = client;
  client = undefined;
  await running?.stop();
  await start();
}
