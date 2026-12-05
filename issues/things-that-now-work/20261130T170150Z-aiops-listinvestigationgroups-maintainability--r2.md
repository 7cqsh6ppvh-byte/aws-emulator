Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: e73781e009cc5a9b0d8e5be1eebbcd47aac2b5e7

# state::is_group_id's doc still claims the page token is judged by it, which decode_page_token no longer does

_Filed: 2026-11-30T17:01:50Z_
_Operation: ListInvestigationGroups | Class: maintainability_

> _Note: this issue was identified against the code base at commit `e73781e009cc5a9b0d8e5be1eebbcd47aac2b5e7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::is_group_id` documents itself as the ONE place every judgement of "could this text name a stored group" is made, and names TWO such judges: the ARN resolver and `ListInvestigationGroups`' page token. That second claim is no longer true. `decode_page_token` resolves a token against the STORE (`holds_group_in_region`) and never calls `is_group_id`; a grep of `src/` shows `is_group_id`'s only caller is `group_id_from_arn`. The handler's own doc and the crate's own test module doc both state the opposite of the state doc: the token is "resolved against the STORE, not judged on its shape" and "a `nextToken` is NOT judged that way".

The CODE is correct and must stay as it is — store resolution is what the fixed (ListInvestigationGroups, pagination) issue introduced, and nothing here asks for the shape check to come back. The defect is the stale sentence in `is_group_id`'s doc: it tells a maintainer that tightening or loosening the id-shape rule also changes which page tokens the listing accepts, when it does not, and it contradicts two other texts in the same crate. The fix is doc-only: narrow `is_group_id`'s doc to the judge that actually calls it (the ARN resolver), leaving every response and every existing test byte-identical.

This is NOT the already-fixed (ListInvestigationGroups, maintainability) issue, which was about the handler re-implementing the per-region reader and the id-shape expression inline; those duplications are gone (the handler now calls `groups_in_region_from`). What is left behind is the doc sentence that described the intermediate state in which `decode_page_token` did call `is_group_id`.

## Evidence

The stale claim — `services/service-com-amazonaws-aiops-aiops/src/state.rs:1777-1786`:
```
/// Whether `text` has the shape of an investigation-group id.
///
/// One modelled pattern segment decides it: the last segment of
/// `InvestigationGroupArn` is `[A-Za-z0-9]{16}`
/// (`smithy_query(query="shape",shape="InvestigationGroupArn")`). Everything that has
/// to judge whether some text could name a stored group — the ARN resolver below and
/// the opaque page token a regional reader hands back — judges it here, so the rule is
/// read off that pattern in exactly one place.
pub fn is_group_id(text: &str) -> bool {
    text.len() == GROUP_ID_LEN && text.bytes().all(|b| b.is_ascii_alphanumeric())
```

What the page-token path actually does — `src/ops/list_investigation_groups.rs:159-183`:
```
/// The token is resolved against the STORE, not judged on its shape: a token this
/// operation issued names a group it listed in the Region the page was served for, so
/// it is accepted exactly when `region` still holds a group with that id
/// ([`crate::state::ComAmazonawsAiopsAiopsState::holds_group_in_region`]).
fn decode_page_token(
    token: &str,
    store: &crate::state::ComAmazonawsAiopsAiopsState,
    region: &str,
) -> Result<String, ListInvestigationGroupsError> {
    hex::decode(token)
        .ok()
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .filter(|id| store.holds_group_in_region(id, region))
```
No `is_group_id` call anywhere in that function.

grep over the crate's sources for `is_group_id` returns only:
```
src/state.rs:24:  //! What an id looks like is likewise decided once, in [`is_group_id`], ...
src/state.rs:1785: pub fn is_group_id(text: &str) -> bool {
src/state.rs:1800:     is_group_id(id).then_some(id)      // inside group_id_from_arn
```
so the ARN resolver is its ONLY judge; the "opaque page token" half of the doc has no code behind it.

The crate's own test module doc states the opposite of the state doc — `tests/all/group_reader_and_id_shape.rs:15-22`:
```
//! 2. What a group id looks like: 16 characters from `[A-Za-z0-9]` ... The same
//!    `state::is_group_id` judgement decides whether an ARN addresses a group
//!    (`GetInvestigationGroup`) and, through it, every identifier this service
//!    resolves. A `nextToken` is NOT judged that way: a resume position is resolved
//!    against the store, so id-shaped text no group carries addresses nothing there
//!    either and the listing refuses it.
```

Test coverage that must remain unchanged by the doc fix: `tests/all/group_reader_and_id_shape.rs::one_rule_decides_what_a_group_id_looks_like` (asserts every candidate token, id-shaped or not, is refused 400 `ValidationException`, and that the stored id IS accepted), `tests/all/page_token_resumes_only_at_a_stored_position.rs`, `tests/all/page_token_refusal_is_modelled.rs`.

## Steps to Reproduce

1. Read services/service-com-amazonaws-aiops-aiops/src/state.rs:1777-1784: is_group_id claims both the ARN resolver and 'the opaque page token a regional reader hands back' judge the id shape there, 'in exactly one place'
2. Read src/ops/list_investigation_groups.rs:159-183: decode_page_token hex-decodes the token and filters it with store.holds_group_in_region(id, region) — it never calls is_group_id
3. grep -n 'is_group_id' services/service-com-amazonaws-aiops-aiops/src: the only call site is src/state.rs:1800, inside group_id_from_arn
4. Read tests/all/group_reader_and_id_shape.rs:20-22: 'A `nextToken` is NOT judged that way: a resume position is resolved against the store' — the test doc contradicts the state doc
5. Change is_group_id (e.g. its length rule) and observe that no page-token acceptance changes, contrary to what its doc promises
