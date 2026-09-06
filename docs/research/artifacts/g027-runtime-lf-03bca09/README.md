# G-027 Git line-ending normalization

The predecessor archive `../g027-runtime-03bca09` retains the original tested source and its extended, CLI and site evidence. This companion retains the final LF source and subsequent required Rust gate. Neither archive rewrites the other's byte identities or execution scope.

Only `crates/wizc/src/native/continuation.rs` changes: 386 CRLF pairs become LF, with no bare CR or other byte change. The ordinary `mod continuation;` source is 14,547 bytes before and 14,161 bytes after. Rust normalizes CRLF before tokenization; raw source inclusion has a different contract. See the [Rust Reference](https://doc.rust-lang.org/reference/input-format.html#crlf-normalization). This record makes no new executable or reproducible-build claim from that language rule.

The old 1,608-input aggregate is `813ab9b4bb936e7324da5eaf35a3ac4f10163334865a501b17f887a154881d69`; the LF aggregate is `4a963e77487e07260925ef9abf6514c2641b718cba071bae3f9887d56ac1b5f1`. All other 1,607 source identities are unchanged. The LF file has Git blob ID `d798f94e15468810a3630c53d1eb4878be84c674`.

Attempt 07 passes formatting, all-target Clippy and the complete Rust suite: 1,595 passed, zero failed and three existing ignored tests across 74 summaries. Source maps remain stable through those commands. Earlier extended and site records keep their original source and binary provenance; their guest, corpus and package workloads were not repeated for this line-ending change.

The later runtime-record paragraph is retained as a separately dated explanation, outside the earlier test-time documentation snapshots. No language law, guest fixture, public setting or downstream project changed. Hosted qualification, remaining Foundation work and final folder retirement remain open.

The first bridge verifier incorrectly required global alphabetical map order; the compiler map contract preserves its original hashed order and requires unique paths. That archival check failed before any source or test claim was accepted. The complete initial candidate is retained under the `failed-candidate/` logical payload names, including its original inventory `5c946556d25de9d88a172b17715fa3b7e0eb50a4ddc01089e7451600097ca55e`. The corrected verifier preserves original ordering, validates uniqueness and recomputes the recorded aggregate. This was an archive-tool defect, not a Rust test failure.

Run `python -B verify.py` here, with the predecessor sibling archive present. Verification reads bytes, JSON and gzip only; it executes no captured helper or guest. `inventory.json` binds every stored file except itself.
