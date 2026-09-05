# Accepted guest-depth contract: retained proposal and authority

This packet retains the exact five-file proposal prepared on 2026-09-05 against the
scoped inputs at `7ae3565d3df32b781980f3793d98694a20127b96`, plus the separately recorded
owner acceptance. The proposal's original **proposal only** wording is historical and
unchanged. The owner subsequently answered **Accept the proposed contract**; that answer
authorizes ADR-0137 and subsequent implementation, not a held gate or publication.

`proposal/acceptance.json.gz` is the fourteen-case future acceptance plan.
`owner-acceptance.json` records the owner's decision. Neither is a test execution.
The original 33-file input map is a scoped static read, not a complete compiler gate.
Its target paths and line references describe that original state; this archive does not
claim to reconstruct those compiler inputs or the earlier G-024 target packet.

The five original files are gzip-compressed with both stored and decoded identities in
`inventory.json`. Run `py -B verify.py` here to check the exact file set, hashes, original
packet joins, and acceptance binding. No compiler, guest, network, or publication action
is performed. The verifier establishes retained-byte integrity, not independent evidence
that the planned behavior is implemented. ADR-0137, the spec, and Core are normative;
this dated record does not override them.
