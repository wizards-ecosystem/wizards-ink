#!/usr/bin/env node

import { readFile, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
export const reference = "docs/wizzy.md";
const output = path.join(
  root,
  "skills",
  "wizzy-language",
  "references",
  "language.md",
);
const blob = "https://github.com/wizards-ecosystem/wizards-ink/blob/main/";
const fences = { wzi: "wzi", stdout: "text", toml: "toml" };
const link = String.raw`\[([^\]]+)\]\(([^)\s#:]+\.(wzi|stdout|toml))(?:#([\w,-]+))?\)`;
const block = new RegExp(`^${link}$`);
const include = new RegExp(link, "g");
const runner = /^\/\/ (run|check|check-fail|fix|(rules|file|directories|stdin|to): .*)$/;
const annotation = /\s*\/\/(~\^*\s+(ERROR|WARNING)\s+[\w-]+.*| #[\w-]+)$/;

function itemSpan(lines, name, inline) {
  const head = new RegExp(
    `^(pub )?(opaque )?(fn|struct|enum|resource|interface|conform|effect) ${name}\\b`,
  );
  const spans = [];
  for (let start = 0; start < lines.length; start += 1) {
    if (!head.test(lines[start])) continue;
    let end = start;
    if (!inline && !lines[start].endsWith("}")) {
      while (end < lines.length - 1 && lines[end] !== "}") end += 1;
    }
    let first = start;
    while (!inline && first > 0 && /^\/\/\/? /.test(lines[first - 1])) first -= 1;
    spans.push(...(spans.length ? [""] : []), ...lines.slice(first, end + 1));
  }
  return spans;
}

function select(lines, name, codes, inline) {
  const marked = lines.flatMap((line, at) =>
    !line.endsWith(`// #${name}`) ? [] : line.trim().startsWith("//") ? [lines[at - 1]] : [line],
  );
  if (marked.length) return marked;
  const diagnostic = new RegExp(`//~(\\^*)\\s+(ERROR|WARNING)\\s+${name}(?![\\w-])`);
  const at = lines.findIndex((line) => diagnostic.test(line));
  if (at !== -1) {
    codes.push(name);
    return [lines[at - lines[at].match(diagnostic)[1].length]];
  }
  const item = itemSpan(lines, name, inline);
  if (item.length) return item;
  throw new Error(`no line marked, refused or declared as ${name}`);
}

function dedent(lines) {
  const indents = lines
    .filter((line) => line.trim())
    .map((line) => line.match(/^ */)[0].length);
  const cut = Math.min(...indents);
  return lines.map((line) => line.slice(cut));
}

async function sample(from, target, fragment, inline = false) {
  const file = path.posix.normalize(
    path.posix.join(path.posix.dirname(from), target),
  );
  const text = await readFile(path.join(root, ...file.split("/")), "utf8");
  let lines = text.replace(/\r\n/g, "\n").replace(/\n$/, "").split("\n");
  while (runner.test(lines[0])) lines.shift();
  const codes = [];
  if (fragment) {
    lines = fragment
      .split(",")
      .flatMap((name, index) => [
        ...(index ? [""] : []),
        ...select(lines, name, codes, inline),
      ]);
  }
  lines = lines
    .filter((line) => !/^\s*\/\/(~| #[\w-]+$)/.test(line))
    .map((line) => line.replace(annotation, ""));
  return { file, lines: dedent(lines), codes };
}

export async function expandIncludes(markdown, from) {
  const expanded = [];
  for (const line of markdown.replace(/\r\n/g, "\n").split("\n")) {
    const whole = line.match(block);
    if (whole) {
      const { file, lines } = await sample(from, whole[2], whole[4]);
      expanded.push(
        `\`\`\`${fences[whole[3]]} title="${file}"`,
        ...lines,
        "```",
      );
      continue;
    }
    if (!line.startsWith("|")) {
      expanded.push(line);
      continue;
    }
    let row = "";
    let last = 0;
    for (const match of line.matchAll(include)) {
      const { lines, codes } = await sample(from, match[2], match[4], true);
      for (const code of codes) {
        if (!line.includes(`[${code}]`))
          throw new Error(`${from}: a row quoting ${code} names another diagnostic`);
      }
      row += line.slice(last, match.index);
      row += lines.map((part) => `\`${part.trim().replaceAll("|", "\\|")}\``).join("<br>");
      last = match.index + match[0].length;
    }
    expanded.push(row + line.slice(last));
  }
  return expanded.join("\n");
}

export async function generatedReference() {
  const page = await expandIncludes(
    await readFile(path.join(root, reference), "utf8"),
    reference,
  );
  const linked = page.replace(
    /\]\((?![a-z][a-z+.-]*:|#)([^)\s]+)\)/g,
    (_, target) =>
      `](${blob}${path.posix.normalize(path.posix.join(path.posix.dirname(reference), target))})`,
  );
  const body = linked.trim();
  const head = [
    `<!-- Generated from ${reference} by scripts/generate_agent_reference.mjs; do not edit. -->`,
    "",
    "This copy tracks the repository head; `wzi --version` names its toolchain.",
    "",
  ];
  const sections = [];
  let fenced = false;
  body.split("\n").forEach((line, at) => {
    if (line.startsWith("```")) fenced = !fenced;
    else if (!fenced && line.startsWith("## ")) sections.push([line.slice(3), at]);
  });
  const start = head.length + sections.length + 4;
  const index = [
    "Sections, by the line of this file each starts on:",
    "",
    ...sections.map(([title, at]) => `- ${start + at}: ${title}`),
    "",
  ];
  return [...head, ...index, body, ""].join("\n");
}

const isMain =
  process.argv[1] &&
  import.meta.url === pathToFileURL(path.resolve(process.argv[1])).href;
if (isMain) {
  const command = process.argv[2] ?? "--write";
  const expected = await generatedReference();
  if (command === "--stdout") {
    process.stdout.write(expected);
  } else if (command === "--check") {
    const actual = await readFile(output, "utf8").catch(() => "");
    if (actual.replace(/\r\n/g, "\n") !== expected) {
      throw new Error("skills/wizzy-language/references/language.md is out of date");
    }
  } else if (command === "--write") {
    await writeFile(output, expected, "utf8");
  } else {
    throw new Error(`unknown option: ${command}`);
  }
}
