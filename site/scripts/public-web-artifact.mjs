import assert from "node:assert/strict";

const releaseFile =
  /^(?:versions|(?:canonical-assets\/)?(?:inbox_notes|agent_notes|handoffs))\/|\.(?:exe|dll|so|dylib|zip|tar|gz|vsix|wzb|ipynb|pem|key)$/i;
const credential =
  /-----BEGIN (?:RSA |EC |OPENSSH |DSA )?PRIVATE KEY-----|(?:gh[pousr]_[a-z0-9]{36}|github_pat_[a-z0-9_]{50,}|AKIA[A-Z0-9]{16}|sk-[A-Za-z0-9]{45,})/i;
const handoff =
  /github\.com\/wizards-ecosystem\/wizards-ink\/(?:tree|blob)\/(?:(?:review|wip)(?:\/|%2f))?handoffs?(?:[/_-]|%2f)|(?:href|src)=["'][^"']*\/(?:inbox_notes|agent_notes|handoffs)\//i;

export function assertPublicWebArtifact(name, content) {
  assert.ok(
    name === "skills/wizzy-language.zip" || !releaseFile.test(name),
    `release output or private file: ${name}`,
  );
  assert.ok(!credential.test(content), `credential pattern: ${name}`);
  assert.ok(!handoff.test(content), `private handoff reference: ${name}`);
}
