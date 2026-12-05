Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 4d97da6ee8f91223680f966b51ec923ea0fdfc83

# State the base64url JWT-segment codec once: this crate hand-rolls the pair service-common's `jwt` module already publishes

_Filed: 2026-12-05T13:01:15Z_
_Operation: AssumeRoleForPodIdentity | Class: maintainability_

> _Note: this issue was identified against the code base at commit `4d97da6ee8f91223680f966b51ec923ea0fdfc83`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`AssumeRoleForPodIdentity` reads a presented service account token through `crate::state::parse_service_account_token`, whose only decode step is `decode_jwt_segment` (`header_object`), and the crate's own test harness encodes every segment it presents with `encode_jwt_segment`. Both functions are hand-rolled in `src/state.rs`: standard-alphabet base64 from `aws_smithy_types::base64` plus the two RFC 4648 §5 alphabet substitutions and the dropped/restored padding.

`service-common` — already a direct dependency of this crate (`Cargo.toml:16`), and already the crate that ENCODES the tokens this service mints (`Cluster::issue_service_account_token` → `signing_key.signed_compact_jws`, which encodes through `service_common::jwt::encode_base64url`) — publishes exactly that pair: `service_common::jwt::encode_base64url` / `decode_base64url`, with a byte-for-byte equivalent body and the same stated rationale ("No second codec is introduced for it"). So the one coding of a JOSE segment exists twice: once in the shared module this crate's signer already uses, and once in this crate's `state.rs`. `service_common::jwt`'s module doc names this very crate's `parse_service_account_token` as a copy that is "to be MIGRATED onto it".

The two copies have already drifted on one input the model admits: `JwtToken`'s pattern is `^[A-Za-z0-9-_=]+\.[A-Za-z0-9-_=]+\.[A-Za-z0-9-_=]+$`, so a header segment carrying surplus `=` padding (e.g. `abcd====`) reaches the handler. `decode_jwt_segment` does not trim existing padding before re-padding, so that segment fails to decode (`TokenMalformation::HeaderEncoding`); `decode_base64url` trims first and decodes it (which would then fall to `TokenMalformation::HeaderNotJson`). Both malformations are rendered by the SAME arm of `malformed_token`, so the response and the status are identical either way — only the logged `malformation` differs.

Fix without touching any response: keep the two public names (the integration suites import them) and implement each as a one-line delegation to the shared codec; leave `header_object`'s mapping onto `TokenMalformation` and the layered `parse_service_account_token` taxonomy exactly as they are. Do NOT fold `parse_service_account_token` onto `service_common::jwt::read`: that function also decodes the CLAIMS segment, which a fixed issue of this service explicitly removed from this path ("parses the token's CLAIMS segment ... instead of the kid-resolution" — 20261029T212137Z).

## Evidence

The hand-rolled copy — services/service-com-amazonaws-eksauth-eksauthfrontend/src/state.rs:62-90:
```
/// Encode `bytes` as one segment of a JSON Web Token: base64url without padding
/// (RFC 7515 §2, which is RFC 4648 §5 "with all trailing '=' characters omitted").
///
/// The codec is `aws_smithy_types::base64`, the standard-alphabet encoder the wire
/// serializer already uses for every Smithy blob, plus the two alphabet substitutions
/// (`+` -> `-`, `/` -> `_`) and the dropped padding that turn RFC 4648 §4 into §5 [...] No
/// second encoder is introduced for it.
pub fn encode_jwt_segment(bytes: impl AsRef<[u8]>) -> String {
    ::aws_smithy_types::base64::encode(bytes.as_ref())
        .replace('+', "-")
        .replace('/', "_")
        .trim_end_matches('=')
        .to_string()
}
[...]
pub fn decode_jwt_segment(segment: &str) -> Option<Vec<u8>> {
    let mut standard = segment.replace('-', "+").replace('_', "/");
    while !standard.len().is_multiple_of(4) {
        standard.push('=');
    }
    ::aws_smithy_types::base64::decode(&standard).ok()
}
```

The shared pair this crate already depends on — services/common/src/jwt.rs:810-838:
```
/// `bytes` as one base64url segment, unpadded — the encoding every JOSE value travels in
/// (RFC 7515 §2), and the inverse of [`decode_base64url`].
pub fn encode_base64url(bytes: &[u8]) -> String {
    ::aws_smithy_types::base64::encode(bytes)
        .trim_end_matches('=')
        .replace('+', "-")
        .replace('/', "_")
}
[...]
/// The codec is `aws_smithy_types::base64`, the standard-alphabet decoder this workspace
/// already uses for every Smithy blob, plus the two alphabet substitutions (`-` -> `+`,
/// `_` -> `/`) and the restored padding that turn §5 back into §4. No second codec is
/// introduced for it.
pub fn decode_base64url(segment: &str) -> Option<Vec<u8>> {
    let mut standard = segment
        .trim_end_matches('=')
        .replace('-', "+")
        .replace('_', "/");
    while !standard.len().is_multiple_of(4) {
        standard.push('=');
    }
    ::aws_smithy_types::base64::decode(&standard).ok()
}
```

The shared module names THIS crate's copy as the one to migrate — services/common/src/jwt.rs:39-43:
```
//! Services with their own copy of this reading — `service/jwt.rs` in
//! `service-com-amazonaws-apigatewayv2-apigatewayv2` and `parse_service_account_token` in
//! `service-com-amazonaws-eksauth-eksauthfrontend` — are to be MIGRATED onto it, each in
//! the change that owns its service [...] Nothing new should read a token by hand.
```

The crate already routes its MINTED tokens through the shared codec, so the second copy is only on the read side — services/service-com-amazonaws-eksauth-eksauthfrontend/src/state.rs:694:
```
        let token = signing_key.signed_compact_jws(&claims)?;
```
which encodes through services/common/src/jws_signing.rs:323-329:
```
            crate::jwt::encode_base64url(header.to_string().as_bytes()),
            crate::jwt::encode_base64url(claims.to_string().as_bytes())
[...]
            crate::jwt::encode_base64url(&signature)
```
and the dependency is already declared — services/service-com-amazonaws-eksauth-eksauthfrontend/Cargo.toml:16: `service-common = { path = "../common" }`.

The only wire-visible divergence collapses to one message — services/service-com-amazonaws-eksauth-eksauthfrontend/src/ops/assume_role_for_pod_identity.rs:519-525:
```
        TokenMalformation::Length
        | TokenMalformation::Segments
        | TokenMalformation::HeaderEncoding
        | TokenMalformation::HeaderNotJson
        | TokenMalformation::NotJoseHeader => {
            "Failed to parse the token included in the request.".to_string()
        }
```
(`HeaderEncoding` is produced at src/state.rs:1103, `HeaderNotJson` at src/state.rs:1106.)

Test coverage that must keep passing unchanged (all import the two public names from `state`): tests/all/token_header_layers.rs:42,99-111 (the four header layers, every row built with `encode_jwt_segment`); tests/all/token_claims_are_never_read.rs:26,79-178; tests/all/rejection_errors.rs:39 and :145 ("RULE 1, over the parse itself"), with :894 and :912 calling `decode_jwt_segment` on a genuine token's segments; tests/all/cluster_label_and_claim_rejections.rs:30,263-288.

## Steps to Reproduce

1. Open services/service-com-amazonaws-eksauth-eksauthfrontend/src/state.rs:62-90 and read `encode_jwt_segment` / `decode_jwt_segment`.
2. Open services/common/src/jwt.rs:810-838 and read `encode_base64url` / `decode_base64url`: same codec, same two substitutions, same padding handling, same "No second codec is introduced for it" rationale.
3. Confirm the dependency is already there: services/service-com-amazonaws-eksauth-eksauthfrontend/Cargo.toml:16 declares `service-common`, and src/state.rs:694 mints tokens via `signed_compact_jws`, which encodes with `crate::jwt::encode_base64url` (services/common/src/jws_signing.rs:323-329) — so this crate's tokens are already encoded by the shared codec while its reader uses the local copy.
4. Read services/common/src/jwt.rs:39-43, which names `parse_service_account_token` in this crate as a copy "to be MIGRATED onto it".
5. Observe the existing drift: call `decode_jwt_segment("abcd====")` (a value the modelled `JwtToken` pattern admits as a segment) — it returns `None`; `service_common::jwt::decode_base64url("abcd====")` returns `Some` 3 bytes. Both paths end in the same handler message at src/ops/assume_role_for_pod_identity.rs:519-525, so no response changes.
6. Replace the two bodies with one-line delegations to `::service_common::jwt::{encode_base64url, decode_base64url}`, keeping the public names and `header_object`'s `TokenMalformation` mapping, and run the crate's `all` test target: tests/all/token_header_layers.rs, tests/all/token_claims_are_never_read.rs, tests/all/rejection_errors.rs and tests/all/cluster_label_and_claim_rejections.rs must pass unchanged.
