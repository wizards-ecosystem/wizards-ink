export const runnableExamples = [
  { name: "intro", treeWalk: true },
  { name: "authority", treeWalk: true },
  { name: "concurrency", treeWalk: false },
  { name: "resources", treeWalk: true },
  { name: "query_target", treeWalk: true },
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
