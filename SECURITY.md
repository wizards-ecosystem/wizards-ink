# Reporting a security concern

Report a suspected vulnerability to the owner through the private channel by which
repository access was granted. **Do not put sensitive vulnerability details in a
public issue.** This is the reporting route under
[governance](GOVERNANCE.md#releases-and-publication).

Include the affected commit or toolchain, platform, observed behavior, expected security
boundary, and a minimal reproducer or evidence. Remove credentials, private source, and
personal data. Security reports do not wait for roadmap priority.

[STATUS.md](STATUS.md) identifies the current implementation and its limits, among them three
known gaps in the trust boundaries: registry metadata has no freshness, a supervisor bounds no
memory or time, and an image carries no native evidence. The
[authority design](docs/design/authority.md) distinguishes compiler reports, launch grants,
and the planned runtime and package boundaries; a report is not an operating-system
sandbox.

The public-preview reporting route, supported versions, disclosure process, response
owner, and acknowledgement expectation must be recorded before
[Gate 2](docs/launch/readiness.md#contributor-and-community-readiness). This document does
not establish those public support commitments.
