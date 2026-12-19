import { execFile } from "node:child_process";
import { promisify } from "node:util";
import * as vscode from "vscode";
import { LanguageClient, State } from "vscode-languageclient/node";

const documentSelector = [
  { scheme: "file", language: "wzi" },
  { scheme: "untitled", language: "wzi" },
];
const explain = promisify(execFile);
const serverSetting = "wizzy.server.path";
let server: { client: LanguageClient; command: string; cwd: string } | undefined;
let extensionVersion: string;
let transition = Promise.resolve();
let output: vscode.LogOutputChannel;
let status: vscode.LanguageStatusItem;

export function activate(context: vscode.ExtensionContext): void {
  extensionVersion = context.extension.packageJSON.version;
  output = vscode.window.createOutputChannel("Wizzy", { log: true });
  status = vscode.languages.createLanguageStatusItem(
    "wizzy.server",
    documentSelector,
  );
  status.name = "Wizzy language server";
  status.text = "Wizzy highlighting";
  status.detail = "Trust this workspace to start the language server.";
  context.subscriptions.push(
    output,
    status,
    vscode.commands.registerCommand(
      "wizzy.explainDiagnostic",
      explainDiagnostic,
    ),
    vscode.commands.registerCommand("wizzy.showOutput", () => output.show()),
    vscode.commands.registerCommand("wizzy.restartServer", () =>
      changeServer("restart"),
    ),
    vscode.workspace.onDidChangeConfiguration((change) => {
      if (change.affectsConfiguration(serverSetting))
        void changeServer("restart");
    }),
    vscode.workspace.onDidGrantWorkspaceTrust(() => void changeServer("start")),
  );
  void changeServer("start");
}

export function deactivate(): Promise<void> {
  return changeServer("stop");
}

function changeServer(action: "start" | "restart" | "stop"): Promise<void> {
  transition = transition.then(async () => {
    if (action !== "start") await stopServer();
    if (action !== "stop" && !server && vscode.workspace.isTrusted) {
      try {
        await startServer();
      } catch (error) {
        await stopServer();
        output.error("Could not start the Wizzy language server.", error);
        showState(State.Stopped);
      }
    }
  });
  return transition;
}

async function stopServer(): Promise<void> {
  const stopping = server;
  server = undefined;
  if (!stopping) return;
  try {
    await stopping.client.dispose();
  } catch (error) {
    output.warn("Could not stop the Wizzy language server.", error);
  }
}

async function startServer(): Promise<void> {
  const configured = vscode.workspace
    .getConfiguration()
    .get<unknown>(serverSetting, "");
  if (typeof configured !== "string")
    throw new TypeError(`${serverSetting} must be a string.`);
  const command = configured.trim() || "wzi";
  const folder = vscode.workspace.workspaceFolders?.[0]?.uri;
  const cwd = folder?.scheme === "file" ? folder.fsPath : process.cwd();
  const client = new LanguageClient(
    "wizzy",
    "Wizzy",
    { command, args: ["lsp"], options: { cwd } },
    { documentSelector, outputChannel: output },
  );
  server = { client, command, cwd };
  output.info(`Starting the language server with ${command}`);
  client.onDidChangeState(({ newState }) => {
    if (server?.client === client) showState(newState);
  });
  await client.start();
}

function showState(state: State): void {
  status.busy = state === State.Starting;
  status.severity =
    state === State.Stopped
      ? vscode.LanguageStatusSeverity.Error
      : vscode.LanguageStatusSeverity.Information;
  status.command = { title: "Show Wizzy Output", command: "wizzy.showOutput" };
  switch (state) {
    case State.Starting:
      status.text = "Starting Wizzy";
      status.detail = undefined;
      break;
    case State.Running: {
      const info = server?.client.initializeResult?.serverInfo;
      status.text = info
        ? [info.name, info.version].filter(Boolean).join(" ")
        : "Wizzy language server";
      if (!info?.version) {
        status.detail = "The server did not report a version.";
      } else if (info.version.split("+")[0] !== extensionVersion.split("+")[0]) {
        status.severity = vscode.LanguageStatusSeverity.Warning;
        status.detail = `Extension ${extensionVersion} and server ${info.version} differ. Check ${serverSetting}.`;
      } else {
        status.detail = "Checking Wizzy documents as you edit.";
      }
      break;
    }
    case State.Stopped:
      status.text = "Wizzy language server stopped";
      status.detail =
        "Run wzi --version in a terminal, then check the Wizzy output and server path.";
      break;
  }
}

async function explainDiagnostic(): Promise<void> {
  const editor = vscode.window.activeTextEditor;
  if (
    !vscode.workspace.isTrusted ||
    !server ||
    editor?.document.languageId !== "wzi"
  )
    return;

  const { client, command, cwd } = server;
  const diagnostics = client.diagnostics?.get(editor.document.uri) ?? [];
  const codes = [
    ...new Set(
      diagnostics.flatMap(({ code, range }) =>
        typeof code === "string" && range.contains(editor.selection.active)
          ? [code]
          : [],
      ),
    ),
  ];
  if (codes.length === 0) {
    void vscode.window.showInformationMessage(
      "Place the cursor on a Wizzy diagnostic to explain it.",
    );
    return;
  }

  const code =
    codes.length === 1 ? codes[0] : await vscode.window.showQuickPick(codes);
  if (!code) return;

  try {
    const { stdout } = await explain(command, ["explain", code], {
      cwd,
      timeout: 10_000,
    });
    output.appendLine(stdout.trimEnd());
  } catch (error) {
    output.error(`Could not explain ${code}.`, error);
  }
  output.show();
}
