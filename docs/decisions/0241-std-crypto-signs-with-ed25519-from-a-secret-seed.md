# ADR-0241: std.crypto signs with Ed25519 from a secret seed

- Status: accepted
- Date: 2026-12-19
- Extends: [ADR-0139](0139-secrets-are-minted-under-their-own-effect.md) (a signing seed is a
  `Secret`), [ADR-0178](0178-standard-library-gaps-are-decided-per-gap.md) (one gap, decided with
  its program)
- Reaffirms: [ADR-0028](0028-stdlib-scope.md) (the library grows in ordinary Wizzy over a small
  trusted core)

## Problem

`std.crypto` verified an Ed25519 signature and could not make one. The package tools that sign,
`wzi key`, `wzi publish` and `wzi yank`, therefore signed in Rust, and G-112 asks for the
project's tools to be written in Wizzy. Signing was the one piece of the registry's write side the
library could not express.

## Program

[std_crypto_hashes_sha512_and_signs_and_verifies_ed25519_to_the_published_vectors.wzi](../../crates/wizc/tests/programs/crypto/std_crypto_hashes_sha512_and_signs_and_verifies_ed25519_to_the_published_vectors.wzi)
derives the public key and signs for the five test vectors of RFC 8032 section 7.1, prints each
result, and checks that `ed25519_verify` accepts every signature and refuses it once the message
grows by a byte. Its expected output was written from the RFC's text.

## Decision

```wzi no-parse
pub fn ed25519_public_key(seed: Secret) -> Bytes
pub fn ed25519_sign(seed: Secret, message: Bytes) -> Bytes
```

1. **Signing is pure Ed25519 as RFC 8032 defines it**: no context and no prehash. The same seed
   and message always give the same 64 bytes.
2. **The seed is a `Secret`.** It is redacted when shown, has no `==`, cannot key a map and is
   zeroed when freed, which is what ADR-0139 exists for. A public key and a signature are public
   and stay `Bytes`, as `ed25519_verify` already takes them.
3. **There is no key pair type.** `ed25519_sign` derives the public key from the seed on every
   call, so a caller cannot pair a seed with the wrong public key. That costs one more base-point
   multiplication a signature.
4. **A new key is `secrets.bytes(32)`.** `std.secrets` already draws from the operating system's
   source in production and from its own seeded stream under simulation, so there is no second
   entropy API.
5. **A seed that is not 32 bytes panics**, as a contract violation, with the length it had.
6. **No timing promise is made.** Signing does the same point additions for every seed and
   message, through a fixed 4-bit window, but its table reads, carries and reductions depend on
   secret values. The module says so where it is read.

## Rejected

- **A `Bytes` seed.** It would print in a trace and compare with `==`, and nothing about signing
  needs either.
- **A key pair type, or a 64-byte private key holding the public key.** libsodium's detached
  signing takes the pair, and a mismatched public key there leaks the private one. Go, dalek and
  Zig each add a type or a layout to avoid recomputing the public key; at one signature a
  `wzi publish` the saving does not earn a second mechanism.
- **Contexts and prehashing (Ed25519ctx, Ed25519ph).** No program needs them, and the registry's
  format is pure Ed25519.
- **A builtin over a Rust library.** Verification is already ordinary Wizzy, and signing reuses
  its field and point arithmetic.

## Interactions

- **Memory:** the arithmetic allocates lists of digits; it is slow on the VM (23 million
  instructions and 1.2 to 1.4 s a signature, measured on the desktop's Linux environment under
  heavy load). As native code a signature took about 13 ms before the arithmetic was made
  cheaper and has not been measured since.
- **Effects and authority:** `std.crypto` carries no effect. Reading the seed out of its `Secret`
  is pure, and making a new seed is a `secrets` operation.
- **Concurrency, native and component boundaries:** none.
- **Tooling:** the registry's write side can now be written in Wizzy. It decodes a stored key to 32
  bytes and wraps it as a `Secret`.
- **Self-hosting:** G-112's `key`, `publish` and `yank` no longer need a Rust signer.

## Migration status

Greenfield incubation under [ADR-0126](0126-stability-is-earned-in-stages.md). The two functions
are additions.

## Acceptance

The corpus program above passes on the VM and as native code.

## Rationale

RFC 8032 fixes the algorithm, and its deterministic signatures need no randomness at signing time,
which removes the failure that broke ECDSA deployments. Taking the key as an opaque secret follows
the direction of Go's `crypto/ed25519` private key type and dalek's `SigningKey`, without their
stored public half.

## Revisit if

- A program signs in bulk and the repeated public-key derivation shows in a measurement.
- A consumer needs constant-time signing: the digit arithmetic would then move to fixed-width
  limbs with no secret-dependent branch or index.
- A protocol the tools must speak needs a context or a prehash.
