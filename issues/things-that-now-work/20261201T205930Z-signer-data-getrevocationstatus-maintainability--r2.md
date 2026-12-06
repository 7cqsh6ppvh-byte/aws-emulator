Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: b68a7c5f18058292cbc0d45e6f2cf63d32e3605f

# service.rs carries its own copy of claims_modeled_path/first_path_segment that service_common already publishes

_Filed: 2026-12-01T20:59:30Z_
_Operation: GetRevocationStatus | Class: maintainability_

> _Note: this issue was identified against the code base at commit `b68a7c5f18058292cbc0d45e6f2cf63d32e3605f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate's `src/service.rs` hand-rolls two functions — `first_path_segment` and `claims_modeled_path` — that `service-common`, a dependency this very file already imports (`use service_common::query_timestamps::QueryTimestampForms;`, `use service_common::quoted_refusals::QuotedRefusals;`, Cargo.toml:14), already publishes as a public function with the IDENTICAL signature, the identical body and the identical doc prose (`service_common::claims_modeled_path`, backed by that crate's own private `first_path_segment`). `can_handle` is the only caller, so the local copy buys nothing: it is a second home for a rule whose maintained home is `services/common/src/lib.rs`, where the shared copy is also used by that crate's own `claims_request` (lib.rs:1295) and by several peer services (`service-com-amazonaws-ses-simpleemailservice/src/service.rs:155`, `service-com-amazonaws-sesv2-simpleemailservice-v2/src/service.rs:550`, `service-com-amazonaws-pinpointemail-amazonpinpointemailservice/src/service.rs:101`, `service-com-amazonaws-lambdamicrovms-lambdamicrovms/src/service.rs:109`). Because the local copy mirrors a framework discriminator by hand — its own doc says so — any correction made to the shared reading (for instance to either of the two edge cases both docs enumerate: the empty segment list, and the `ROOT_PATH_SEGMENT` sentinel) silently does not reach this service, and the two copies drift. Replacing the two local fns with the call to `service_common::claims_modeled_path` leaves every response and every existing test byte-identical, because the bodies are the same code over the same `emulator_server::ROOT_PATH_SEGMENT` sentinel.

## Evidence

This crate's copy, `services/service-com-amazonaws-signerdata-signerdataplane/src/service.rs:87-107`:
```
/// Whether `parts` addresses a path inside `path_segments` — the model-derived first URI
/// path segments this service declares (`crate::ROUTE_PATH_SEGMENTS`).
///
/// This mirrors the framework's own discriminator,
/// `emulator_server::can_handle_based_on_route_key_and_path`, which the generated
/// `can_handle` entry point uses. ... Matching is EXACT segment equality, deliberately never a prefix test.
fn claims_modeled_path(parts: &http::request::Parts, path_segments: &[&str]) -> bool {
    if path_segments.is_empty() {
        return true;
    }
    match first_path_segment(parts.uri.path()) {
        Some(segment) => path_segments.contains(&segment),
        None => path_segments.contains(&emulator_server::ROOT_PATH_SEGMENT),
    }
}
```
plus `services/service-com-amazonaws-signerdata-signerdataplane/src/service.rs:72-77`:
```
/// The first `/`-separated segment of `path`, or `None` for a path with no non-empty
/// first segment (`"/"`, `""`).
fn first_path_segment(path: &str) -> Option<&str> {
    let segment = path.trim_start_matches('/').split('/').next()?;
    (!segment.is_empty()).then_some(segment)
}
```

The copy already published by the dependency, `services/common/src/lib.rs:1582-1599`:
```
/// Whether `parts` addresses a path inside `path_segments` — the model-derived first
/// URI path segments a service declares (`crate::ROUTE_PATH_SEGMENTS`).
///
/// This mirrors the framework's own discriminator,
/// `emulator_server::can_handle_based_on_route_key_and_path`, keeping both of its
/// edge cases: ... Matching is EXACT segment equality, deliberately never a prefix test.
pub fn claims_modeled_path(parts: &http::request::Parts, path_segments: &[&str]) -> bool {
    if path_segments.is_empty() {
        return true;
    }
    match first_path_segment(parts.uri.path()) {
        Some(segment) => path_segments.contains(&segment),
        None => path_segments.contains(&ROOT_PATH_SEGMENT),
    }
}
```
and `services/common/src/lib.rs:1655-1659`:
```
/// The first `/`-separated segment of `path`, or `None` for a path with no non-empty
/// first segment (`"/"`, `""`).
fn first_path_segment(path: &str) -> Option<&str> {
    let segment = path.trim_start_matches('/').split('/').next()?;
    (!segment.is_empty()).then_some(segment)
}
```
(`ROOT_PATH_SEGMENT` there is the same sentinel: `services/common/src/lib.rs:1120` — `use emulator_server::{resolve_route_key, ROOT_PATH_SEGMENT};`.)

The dependency is already declared and already used by the same file: `services/service-com-amazonaws-signerdata-signerdataplane/Cargo.toml:14` (`service-common = { path = "../common" }`) and `src/service.rs:63-64` (`use service_common::query_timestamps::QueryTimestampForms;`).

The only caller is `src/service.rs:182-187`:
```
match smithy_server_runtime::resolve_route_key(parts) {
    Some(key) if key == ENDPOINT_PREFIX => {
        claims_modeled_path(parts, crate::ROUTE_PATH_SEGMENTS)
    }
    _ => false,
}
```

Test coverage that pins the behaviour the swap must not change: `core/router/tests/all/signer_data_plane_endpoint_claim.rs` — named by the code itself at `src/service.rs:178-181` ("This is the ONE statement of the rule, and `core/router/tests/all/signer_data_plane_endpoint_claim.rs` asks the code for it with both services mounted") — and this crate's own suite, whose every request is dispatched through `MultiServiceRouter` and therefore through `can_handle` (`tests/all/revocation_status.rs:177-188` `Emulator::new`, `tests/all/revocation_status.rs:339-359` `send`, which addresses `https://data-signer.{REGION}.amazonaws.com/revocations`).

## Steps to Reproduce

1. Open `services/service-com-amazonaws-signerdata-signerdataplane/src/service.rs` and read `first_path_segment` (lines 72-77) and `claims_modeled_path` (lines 87-107); note that `claims_modeled_path` has exactly one caller, `can_handle` at line 184.
2. Open `services/common/src/lib.rs` and read `pub fn claims_modeled_path` (lines 1582-1599) and `fn first_path_segment` (lines 1655-1659): same signature, same body, same doc prose, same `ROOT_PATH_SEGMENT` sentinel (imported at line 1120).
3. Confirm the dependency is already present and already used by that same file: `Cargo.toml:14` declares `service-common`, and `src/service.rs:63-64` imports from `service_common`.
4. Confirm peers already call the shared copy instead of inlining it: `grep -n 'service_common::claims_modeled_path' services/*/src/service.rs` lists ses, sesv2, pinpointemail, lambdamicrovms and elasticloadbalancing-v7.
5. Replace the two local fns with `service_common::claims_modeled_path(parts, crate::ROUTE_PATH_SEGMENTS)` in `can_handle` and re-run `core/router/tests/all/signer_data_plane_endpoint_claim.rs` plus this crate's `tests/all/*`: every status and body is unchanged, because the two bodies are the same code.
