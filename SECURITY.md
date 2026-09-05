# Reporting a security concern

Follow the private reporting path in
[GOVERNANCE.md](GOVERNANCE.md#releases-and-publication): contact the owner through the
private channel by which repository access was granted. Do not put sensitive
vulnerability details in a public issue.

Include the affected commit or toolchain, platform, observed behavior, expected security
boundary, and the smallest evidence needed to explain the concern. Remove credentials,
private source, and personal data. The owner handles security reports separately from
design proposals and roadmap priority.

[STATUS.md](STATUS.md) identifies the current implementation and its limits. The
[authority design](docs/design/authority.md) distinguishes compiler reports, launch grants,
and the planned runtime and package boundaries; a report is not an operating-system
sandbox.

The public-preview reporting route, supported versions, disclosure process, response
owner, and acknowledgement expectation must be recorded before
[Gate 2](docs/launch/readiness.md#contributor-and-community-readiness). This document does
not establish those public support commitments.
