# Hardening Evidence Context

Analysis ID: `hardening_final`

Source root: `C:\Users\isaac\Documents\wizards-ink`

The working tree is dirty and has no immutable scan identity. The evidence collection is:

| Evidence | Title | Label | Path | SHA-256 |
| --- | --- | --- | --- | --- |
| E001 | Confined reload follows replaced path | finding | `../security-scan-2026-09-04.md` | `1013aa09e78203cc179d16274127ed1e2d5b7c35011f03277c93c2ec709e3be2` |
| E002 | Windows namespace lookup precedes rejection | finding | `../security-scan-2026-09-04.md` | `1013aa09e78203cc179d16274127ed1e2d5b7c35011f03277c93c2ec709e3be2` |
| E003 | Repository threat model | threat model | `../security-threat-model-2026-09-04.md` | `8175f05a4e32c7d7fb1b3a2f54292d91bb4cd044c1422c3119579c241de099fd` |

The source locations were reopened during design analysis. The scan report is pre-seal local
evidence because the workbench produced no scan ID. The collection digest is SHA-256 over
the raw bytes of the scan report followed by the threat model:
`88130238d14e96adba9b85bb5b61b498a4f3c4e1440dee9566f8e3b22ce1caf2`.
