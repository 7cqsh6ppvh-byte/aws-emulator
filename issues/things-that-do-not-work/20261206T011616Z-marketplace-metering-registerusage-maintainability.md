Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: c3b94c8dc787ed0299a974b99633f2d3f86de11a

# Fold state::base64url_encode onto service_common::jwt::encode_base64url

_Filed: 2026-12-06T01:16:16Z_
_Operation: RegisterUsage | Class: maintainability_

> _Note: this issue was identified against the code base at commit `c3b94c8dc787ed0299a974b99633f2d3f86de11a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`RegisterUsage`'s signature is a compact JWT, and its two segments are encoded by a base64url helper this crate hand-rolls in `state.rs`. The identical function already exists in `service-common` — a crate this service crate already depends on — as `service_common::jwt::encode_base64url`, whose module declares itself the single home for that coding. The two copies are byte-for-byte the same expression (standard-alphabet encode, strip padding, substitute `+`/`/`), so they can drift: a correction to the JOSE coding in `service-common` would not reach the signature this service mints.

Replacing the local helper with the shared one changes no response (the expression is identical) and leaves every existing test unchanged.

## Evidence

This crate's copy:

- `services/service-com-amazonaws-marketplacemetering-awsmpmeteringservice/src/state.rs:440-450`: "/// Base64url without padding (RFC 4648 §5), the encoding a JWT's segments use." — `pub fn base64url_encode(bytes: impl AsRef<[u8]>) -> String { ::aws_smithy_types::base64::encode(bytes.as_ref()).trim_end_matches('=').replace('+', "-").replace('/', "_") }`, used at `.../src/state.rs:486-490` to build the `RegisterUsageResult$Signature` segments.

The shared copy, in a crate already in `Cargo.lock` and already a dependency of this crate:

- `services/common/src/jwt.rs:810-818`: "/// `bytes` as one base64url segment, unpadded — the encoding every JOSE value travels in (RFC 7515 §2)" — `pub fn encode_base64url(bytes: &[u8]) -> String { ::aws_smithy_types::base64::encode(bytes).trim_end_matches('=').replace('+', "-").replace('/', "_") }`.
- `services/common/src/jwt.rs:70-71` states it is meant to be the only one: "* [`encode_base64url`] / [`decode_base64url`] — the one coding every JOSE value travels in."
- The dependency already exists: `services/service-com-amazonaws-marketplacemetering-awsmpmeteringservice/Cargo.toml:11` — `service-common = { path = "../common" }`, and the crate already reaches into it (`src/service/caller_platform.rs:62-67`, `src/state/allocation_tags.rs:19`).

Tests that cover the span and must stay green unchanged: `tests/all/metering_loop.rs::register_usage_signature_is_stable_per_registration` (`:629`), which splits the returned signature and decodes both segments through the test's own independent decoder (`tests/all/metering_loop.rs:337-369`, `fn base64url_decode` / `fn jwt_parts`), and `register_usage_refuses_unknown_products_versions_and_customers` (`:760`).

## Steps to Reproduce

1. Read `services/service-com-amazonaws-marketplacemetering-awsmpmeteringservice/src/state.rs:445-450` and `services/common/src/jwt.rs:813-818`: the two function bodies are the same expression.
2. Confirm the dependency is already present: `services/service-com-amazonaws-marketplacemetering-awsmpmeteringservice/Cargo.toml:11`.
3. Delete the local helper, call `::service_common::jwt::encode_base64url` from `registration_signature` (`src/state.rs:486-490`), and run the crate's suite: `register_usage_signature_is_stable_per_registration` and every other test must pass with no expectation edited.
