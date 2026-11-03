export const runnableExamples = [
  { name: "intro" },
  { name: "authority" },
  { name: "concurrency" },
  { name: "resources" },
  { name: "query_target" },
];

export const diagnosticExamples = [
  {
    name: "typed_hole",
    path: "diagnostics/typed_hole.wzi",
    artifact: "expected/typed_hole.json",
  },
];

export const authorityArtifacts = {
  capabilities: "expected/authority.capabilities.txt",
  denied: "expected/authority.denied.txt",
};
