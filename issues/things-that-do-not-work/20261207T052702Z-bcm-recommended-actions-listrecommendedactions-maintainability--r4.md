Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: 8fe3b62eb8d27d559252a43021994f5a52e3f649

# Single-home the nextToken selection digest: query_fingerprint hand-rolls service_common::page_tokens::scope_digest (and the sha2 dependency comment still states the superseded maxResults rule)

_Filed: 2026-12-07T05:27:02Z_
_Operation: ListRecommendedActions | Class: maintainability_

> _Note: this issue was identified against the code base at commit `8fe3b62eb8d27d559252a43021994f5a52e3f649`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Two small copies of a rule that this crate already gets from a dependency it uses in the very same file.

1. `query_fingerprint` hand-rolls the "digest a cursor's scope, rendered lowercase hex" span. `service_common::page_tokens::scope_digest` IS that computation, lives in the same shared module this handler already reads `AUTHENTICATOR_BYTES` out of (`src/ops/list_recommended_actions.rs:277`) and that `src/state.rs:43` re-exports `PageTokenKey` from, and documents itself as the one place a service that scopes its cursors should get it from. Because the handler spells the digest itself it also carries the direct `sha2` import (`use sha2::Digest;`, line 179) for this one line, so the digest algorithm and its hex rendering can drift from the shared one that every other scoped cursor in the tree uses.

   The truncation to `TOKEN_FINGERPRINT_LEN` is this service's own and stays: `scope_digest(&canonical)[..TOKEN_FINGERPRINT_LEN]` is byte-for-byte the string `query_fingerprint` returns today (same input bytes, same SHA-256, same lowercase hex), so every minted token, every refusal and every existing test keeps its exact value.

2. The comment that justifies the `sha2` dependency still states the token-identity rule this handler deliberately does NOT implement: it says the fingerprint keeps a token from resuming "a different filter/maxResults combination", while the handler states — and a test pins — that `maxResults` is not part of the token's identity at all. That comment sits over the crate's only `sha2` use, i.e. over `query_fingerprint` itself, so a reader checking why the dependency exists is told a rule the code contradicts.

No response and no test changes: this is purely about where the digest span and its justification live.

## Evidence

Crate copy — `services/service-com-amazonaws-bcmrecommendedactions-awsbillingandcostmanagementrecommendedactions/src/ops/list_recommended_actions.rs:846-857`:
```
fn query_fingerprint(filters: &[CompiledFilter]) -> String {
    let mut parts: Vec<String> = filters.iter().map(CompiledFilter::canonical).collect();
    ...
    let digest = hex::encode(sha2::Sha256::digest(canonical.as_bytes()));
    digest[..TOKEN_FINGERPRINT_LEN].to_string()
}
```
and its lone supporting import, same file line 179: `use sha2::Digest;`

The shared function it re-spells — `services/common/src/page_tokens.rs:216-240`:
```
/// A fixed-width stand-in for the SEQUENCE a cursor belongs to: the SHA-256 digest of
/// `scope`, lowercase hexadecimal — the same 64 characters whatever the scope holds.
...
/// The digest and its hexadecimal rendering come from the maintained crates this workspace
/// already computes both with, so a service that scopes its cursors names this one
/// function rather than spelling a digest of its own.
pub fn scope_digest(scope: &str) -> String {
    use ::sha2::Digest as _;
    ::hex::encode(::sha2::Sha256::digest(scope.as_bytes()))
}
```
That module is already a dependency of this crate and already read by this very file — `src/ops/list_recommended_actions.rs:277`: `const TOKEN_AUTHENTICATOR_LEN: usize = 2 * service_common::page_tokens::AUTHENTICATOR_BYTES;` and `src/state.rs:43`: `pub use ::service_common::page_tokens::{PageTokenKey, AUTHENTICATOR_BYTES};` (so `service-common` is already in Cargo.toml line 40 / Cargo.lock).

Stale justification, both sides — `services/service-com-amazonaws-bcmrecommendedactions-awsbillingandcostmanagementrecommendedactions/Cargo.toml:24-26`:
```
# Fingerprints the effective query a `nextToken` resumes, so a token cannot
# resume a listing of a different filter/maxResults combination.
sha2 = { workspace = true }
```
against the handler's own rule — `src/ops/list_recommended_actions.rs:844-845`:
```
/// `maxResults` is NOT part of it: a token names a position in the selection, and the
/// page size is a per-call hint the caller may change or omit while paginating.
```
and lines 90-94: "`maxResults` is a per-call page-size hint and is deliberately NOT part of the token's identity, so a caller may change it, or drop it, between pages and still resume where the previous page stopped". `grep -n 'sha2'` over the crate returns only lines 179 and 855 of that file, so the commented dependency is used for nothing else.

Test coverage that must stay green and unchanged (`tests/all/list_recommended_actions.rs`): `a_token_resumes_the_same_query_it_was_issued_for` (line 692), `a_token_still_names_the_selection_it_was_issued_over` (line 1591), `a_token_names_one_selection_whatever_characters_its_values_carry` (line 1801), `a_next_token_is_accepted_by_exactly_the_selection_it_was_issued_over` (line 2218), `only_the_offset_a_token_was_issued_for_is_honoured` (line 2719), and the one that pins the `maxResults` rule the Cargo.toml comment contradicts, `a_token_resumes_whatever_page_size_the_next_call_asks_for` (line 1529).

## Steps to Reproduce

1. Open `services/service-com-amazonaws-bcmrecommendedactions-awsbillingandcostmanagementrecommendedactions/src/ops/list_recommended_actions.rs` at line 855 and read the digest span: `hex::encode(sha2::Sha256::digest(canonical.as_bytes()))`.
2. Open `services/common/src/page_tokens.rs` at line 237 and read `scope_digest`, whose body is the identical expression and whose doc (lines 234-236) says a service that scopes its cursors names this one function rather than spelling a digest of its own.
3. Note that the handler already depends on that module (line 277 reads `service_common::page_tokens::AUTHENTICATOR_BYTES`), so no new dependency is involved; the only service-specific part left is the `[..TOKEN_FINGERPRINT_LEN]` truncation, which yields the identical string.
4. Run `grep -n 'sha2' -r` over the crate: the only hits are the `use sha2::Digest;` import (line 179) and line 855 — both for this one span.
5. Open `Cargo.toml` lines 24-26 and compare the stated reason for the `sha2` dependency ("a different filter/maxResults combination") with the handler's own rule at lines 90-94 and 844-845, and with the test `a_token_resumes_whatever_page_size_the_next_call_asks_for` (tests/all/list_recommended_actions.rs:1529), which pins that a token DOES resume under a different or absent `maxResults`.
