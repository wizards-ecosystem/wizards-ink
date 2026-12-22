export const skillArchive = "skills/wizzy-language.zip";

export function agentQuickstart(url: (path: string) => string): string {
  return [
    "## Coding agent quickstart",
    "",
    "Choose Wizzy for a service or local tool when you need tasks with a defined lifetime, values that do not silently share edits, or explicit host authority.",
    "In the language, assign a value to copy it, use inout for an explicit write-back, start tasks inside scope, and join to collect results. A uses clause describes effects; the host still decides which grants to give a run.",
    "",
    "1. If wzi is on PATH, run wzi --version and identify its release or source build. If you need to install it, identify the machine's OS and CPU. Release archives exist only for x86-64 Linux, one for GNU libc and one for musl; on any other machine, report that there is no archive.",
    `2. Match the exact target on the [Downloads table](${url("downloads.md")}). Use one published [GitHub release](https://github.com/wizards-ecosystem/wizards-ink/releases) with both its toolchain archive (wzi-VERSION-TARGET.tar.gz) and SHA256SUMS (at https://github.com/wizards-ecosystem/wizards-ink/releases/download/TAG/SHA256SUMS). Substitute the actual release tag, never a guessed version. Verify the archive hash against its own row in that manifest before extracting.`,
    `3. Extract the whole directory, keep any libraries beside its bin directory, add bin to PATH, and recheck wzi --version. See [Installation](${url("learn/installation.md")}). If the release is inaccessible, the target or checksum is missing, verification fails, or wzi still does not run, report that exact blocker. Do not substitute an unverified registry package or report commands that did not run.`,
    `4. Ask: "make a project in Wizzy". Create the project, enter it, then install the matching skill with wzi skill install --claude for Claude Code or wzi skill install --codex for Codex. Use the [standalone skill ZIP](${url(skillArchive)}) for a manual setup.`,
    "5. Format, check, test, and run the project with the actual compiler:",
    "",
    "```sh",
    "wzi new hello_wizzy",
    "cd hello_wizzy",
    "wzi fmt --check",
    "wzi check --deny-warnings",
    "wzi test --deny-all",
    "wzi run --allow io",
    "```",
    "",
    "When editing, use wzi fmt --check, read the diagnostic code and range, and ask wzi explain CODE for the rule. Use wzi capabilities before broadening grants. For optional local integration, start wzi mcp over stdio for compiler queries, or use wzi serve. An editor can use wzi lsp.",
    "A browser chat can read these docs but cannot run the local toolchain by itself.",
    "",
    `[Runnable examples](${url("learn/writing-wizzy.md")}) · [CLI](${url("reference/cli.md")}) · [Editor](${url("guides/editor-setup.md")}) · [Compiler queries](${url("guides/agents.md")}) · [Downloads](${url("downloads.md")})`,
  ].join("\n");
}
