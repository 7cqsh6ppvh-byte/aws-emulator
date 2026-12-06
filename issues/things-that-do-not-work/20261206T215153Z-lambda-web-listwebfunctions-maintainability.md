Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: e24582bdf5eadbb2e17da9b2a6cac93db78f6f7b

# The "first 8 bytes of SHA-256 as a u64" computation is written out twice in this crate, once for list cursors and once for the endpoint routing draw

_Filed: 2026-12-06T21:51:53Z_
_Operation: ListWebFunctions | Class: maintainability_

> _Note: this issue was identified against the code base at commit `e24582bdf5eadbb2e17da9b2a6cac93db78f6f7b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

One computation — take SHA-256 over a string, copy its first 8 bytes, read them as a big-endian `u64` — is implemented twice in this crate's own code, byte for byte identical, in two modules: `crate::state::key_digest`, which is what every listing's `nextToken` validates its resume key with (`encode_cursor`/`resume_index`), and `crate::state::endpoint_plane::draw`, which is what a published endpoint's data plane turns a request id into a traffic draw with (`Endpoint::routed_revision`).

The two copies are independent private functions, so a change to one (a different digest, a different byte window, little-endian) silently leaves the other behind, and the two sides of the crate that depend on "the same string always yields the same 64-bit value" can drift apart without any build or test failure. Stating it once — one helper both modules call — leaves every response and every existing test unchanged, because the computation is already identical.

## Evidence

Copy 1, services/service-com-amazonaws-lambdaweb-lambdaweb/src/state.rs:972-978:
```
/// The first 8 bytes of SHA-256 over `key`, as the cursor's validator.
fn key_digest(key: &str) -> u64 {
    let digest = Sha256::digest(key.as_bytes());
    let mut head = [0u8; 8];
    head.copy_from_slice(&digest[..8]);
    u64::from_be_bytes(head)
}
```

Copy 2, services/service-com-amazonaws-lambdaweb-lambdaweb/src/state/endpoint_plane.rs:793-803:
```
/// One request's draw on the endpoint's revision weights: the first 8 bytes of SHA-256 over
/// the id of the response it is answered under.
///
/// A value of the REQUEST's own, so two requests to one endpoint can fall in two different
/// shares and serving one changes nothing a later caller sees.
fn draw(request_id: &str) -> u64 {
    let digest = Sha256::digest(request_id.as_bytes());
    let mut head = [0u8; 8];
    head.copy_from_slice(&digest[..8]);
    u64::from_be_bytes(head)
}
```

The two call sites that depend on the value, services/service-com-amazonaws-lambdaweb-lambdaweb/src/state.rs:1018-1027:
```
pub fn resume_index(cursor: ListCursor, keys: &[&str]) -> usize {
    if keys
        .get(cursor.offset)
        .is_some_and(|key| key_digest(key) == cursor.digest)
```
and services/service-com-amazonaws-lambdaweb-lambdaweb/src/state/endpoint_plane.rs:763-764:
```
    let serving = endpoint
        .routed_revision(draw(request_id))
```

Tests that cover the two copies and must stay unchanged: tests/all/list_web_functions_region_scope.rs (`walk_pages`, which follows `nextToken` across every page size in `PAGE_SIZES`), tests/all/list_web_function_revisions.rs, src/state/endpoints.rs:1169-1170 `a_request_routes_to_the_revision_whose_share_its_draw_lands_in`, and tests/all/endpoint_data_plane.rs.

## Steps to Reproduce

1. Read services/service-com-amazonaws-lambdaweb-lambdaweb/src/state.rs:972-978 (`key_digest`)
2. Read services/service-com-amazonaws-lambdaweb-lambdaweb/src/state/endpoint_plane.rs:793-803 (`draw`)
3. Observe the two function bodies are identical — SHA-256, first 8 bytes, `u64::from_be_bytes` — with no shared helper between them, so the pagination cursor's validator and the endpoint data plane's traffic draw can drift apart
