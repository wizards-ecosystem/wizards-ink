import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { mkdir, mkdtemp, readFile, readdir, rm } from "node:fs/promises";
import os from "node:os";
import path from "node:path";
import test from "node:test";
import { generatedReference } from "../../scripts/generate_agent_reference.mjs";
import { repoRoot } from "./route-manifest.mjs";

const skillRoot = path.join(repoRoot, "skills", "wizzy-language");

test("the portable skill has valid identity and no missing local references", async () => {
  const skill = await readFile(path.join(skillRoot, "SKILL.md"), "utf8");
  const frontmatter = skill.match(/^---\n([\s\S]*?)\n---\n/);
  assert.ok(frontmatter, "SKILL.md needs YAML frontmatter");
  assert.match(frontmatter[1], /^name: wizzy-language$/m);
  assert.match(frontmatter[1], /^description: \S.+$/m);
  assert.doesNotMatch(skill, /read `?(?:AGENTS|CLAUDE)\.md/i);
  const links = [...skill.matchAll(/\]\((references\/[^)]+)\)/g)].map(
    (match) => match[1],
  );
  assert.ok(links.length >= 3);
  for (const link of links) await readFile(path.join(skillRoot, link));
  const metadata = JSON.parse(
    await readFile(path.join(skillRoot, "references", "metadata.json"), "utf8"),
  );
  assert.equal(metadata.canonicalSite, "https://wizzylang.org");
});

test("the generated language reference has no drift", async () => {
  const actual = await readFile(
    path.join(skillRoot, "references", "language.md"),
    "utf8",
  );
  assert.equal(actual.replace(/\r\n/g, "\n"), await generatedReference());
});

test("the skill installs cleanly in Codex and Claude project layouts", async () => {
  const temporary = await mkdtemp(
    path.join(os.tmpdir(), "wizzy-skill-install-"),
  );
  try {
    for (const [agent, relative] of [
      ["codex", ".agents/skills/wizzy-language"],
      ["claude-code", ".claude/skills/wizzy-language"],
    ]) {
      const install = path.join(temporary, agent);
      await mkdir(install);
      const windowsNpx = path.join(
        path.dirname(process.execPath),
        "node_modules",
        "npm",
        "bin",
        "npx-cli.js",
      );
      const command = process.platform === "win32" ? process.execPath : "npx";
      const prefix = process.platform === "win32" ? [windowsNpx] : [];
      const result = spawnSync(
        command,
        [
          ...prefix,
          "--yes",
          "skills@1.5.23",
          "add",
          repoRoot,
          "--agent",
          agent,
          "--skill",
          "wizzy-language",
          "--yes",
        ],
        { cwd: install, encoding: "utf8", windowsHide: true },
      );
      assert.equal(
        result.status,
        0,
        `${result.error ?? ""}\n${result.stdout ?? ""}\n${result.stderr ?? ""}`,
      );
      const target = path.join(install, relative);
      assert.ok((await readdir(path.join(target, "references"))).length >= 4);
      assert.match(
        await readFile(path.join(target, "SKILL.md"), "utf8"),
        /^---/,
      );
    }
  } finally {
    await rm(temporary, { recursive: true, force: true });
  }
});
