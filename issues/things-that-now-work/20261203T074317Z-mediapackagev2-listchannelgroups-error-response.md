Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: acf5d0e1e206c59f6f96a4de047371a1ef0e957a

# A MaxResults outside the paginated range is refused with the generic MEMBER_MIN_VALUE/MEMBER_MAX_VALUE discriminator, although the model declares INVALID_PAGINATION_MAX_RESULTS beside the pagination-token one the crate does honour

_Filed: 2026-12-03T07:43:17Z_
_Operation: ListChannelGroups | Class: error-response_

> _Note: this issue was identified against the code base at commit `acf5d0e1e206c59f6f96a4de047371a1ef0e957a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The model's `ValidationExceptionType` declares two pagination-specific discriminators side by side: `INVALID_PAGINATION_TOKEN` and `INVALID_PAGINATION_MAX_RESULTS`. The crate honours the first one in every paged list — a `nextToken` it did not issue is answered with `invalid_pagination_token()`, whose `ValidationExceptionType` is `INVALID_PAGINATION_TOKEN` — but a `maxResults` outside the member's declared range falls through this service's generic constraint-class mapping and is reported as `MEMBER_MIN_VALUE` / `MEMBER_MAX_VALUE`, so `INVALID_PAGINATION_MAX_RESULTS` is a value this emulator can never emit (a repo-wide grep for it finds only the generated enum-value list).

The refusal body for a declared-constraint violation is this service's own (that is the whole point of the `ModeledInputValidation` gate in `src/service.rs`), and the gate already has the violated member path in hand (`maxResults`), so the pagination discriminator is decidable exactly where the generic one is chosen today. The message text (`Validation error encountered at request.maxResults: Member must have value less than or equal to 100. ...`) is unaffected — only the discriminator a client branches on is wrong.

Filed against `ListChannelGroups` as the first paged list whose handler resolves the page size through the shared helpers; the same refusal is served for `ListChannels`, `ListOriginEndpoints` and `ListHarvestJobs`, all four of which share `crate::state::page_size` and the one gate.

## Evidence

MODEL — `smithy_query(query="shape", shape="ValidationExceptionType")` values include, adjacent to each other:
  "INVALID_PAGINATION_TOKEN", "INVALID_PAGINATION_MAX_RESULTS"
and `ListChannelGroupsRequest$MaxResults` is `{"target": "ListResourceMaxResults", "httpQuery": "maxResults", "default": 10, "range": {"min": 1, "max": 100}}` — the only member either pagination discriminator can describe.

REPO, the half that IS honoured — `src/state.rs:3646-3657`:
```
/// The modeled 400 a paged list refuses a token this service did not issue with.
...
pub fn invalid_pagination_token() -> ValidationException {
    validation_failed(
        NEXT_TOKEN_MEMBER,
        INVALID_PAGINATION_TOKEN_DETAIL,
        VALIDATION_INVALID_PAGINATION_TOKEN,
    )
}
```
reached by the handler, `src/ops/list_channel_groups.rs:194-205`:
```
        let resume_after = match input.next_token.as_deref() {
            None => None,
            Some(token) => match crate::state::page_resume_after(scope, token) {
                Some(after) => Some(after),
                None => {
                    return Err(ListChannelGroupsErrorModeled::ValidationException(
                        crate::state::invalid_pagination_token(),
                    )
```
REPO, the half that is NOT — `src/state/refusals.rs:271-291`:
```
/// The model's `ValidationExceptionType` enum carries one `MEMBER_*` value per Smithy
/// constraint class ... This is that mapping and nothing more.
fn validation_exception_type(kind: &ViolationKind) -> &'static str {
    match kind {
        ViolationKind::MissingRequiredMember => "MEMBER_MISSING",
...
        ViolationKind::MinValue(_) => "MEMBER_MIN_VALUE",
        ViolationKind::MaxValue(_) => "MEMBER_MAX_VALUE",
```
which is what this service's own gate renders the refusal from, `src/service.rs:131-137`:
```
//! So this service answers a constraint refusal from its own modelled shape, through
//! [`ModeledInputValidation`]: a gate [`Service::override_operation`] puts in front of
//! every modelled operation, which asks the framework's OWN constraint walk
//! ... renders the first violation through
//! [`crate::state::member_validation_failed`]
```
`grep -rn 'INVALID_PAGINATION_MAX_RESULTS' src/ tests/` matches only the generated value list `src/ops/types/shared_types.rs:592` — no builder, no handler, no test.

TEST COVERAGE: `tests/all/error_bodies.rs:571-580` pins the current discriminator for this exact request:
```
        ViolationCase {
            case: "ListOriginEndpoints, query parameter above the declared range",
            ...?maxResults=101...
            member_path: "maxResults",
            expected_type: "MEMBER_MAX_VALUE",
```
(and `:561-570` the `maxResults=0` / `MEMBER_MIN_VALUE` twin), so that one case list has to be updated with the fix. `tests/all/control_plane_validation.rs:756-782` pins only the MESSAGE for the same requests, which the fix leaves byte-for-byte identical, and `tests/all/shared_page_size.rs:257-267` asserts only the 400 and the `ValidationException` envelope.

## Steps to Reproduce

1. GET `/channelGroup?maxResults=101` (ListChannelGroups).
2. Observe 400 with `{"__type": "ValidationException", "Message": "Validation error encountered at request.maxResults: Member must have value less than or equal to 100. ...", "ValidationExceptionType": "MEMBER_MAX_VALUE"}` — the model's `INVALID_PAGINATION_MAX_RESULTS` discriminator is never used.
3. Repeat with `?maxResults=0` — `MEMBER_MIN_VALUE`, same gap.
4. For the contrast, GET `/channelGroup?nextToken=not-a-token`: the sibling pagination failure IS reported with the model's own pagination discriminator, `ValidationExceptionType=INVALID_PAGINATION_TOKEN`.
5. Repeat step 1 against `/channelGroup/grp/channel`, `/channelGroup/grp/channel/chan/originEndpoint` and `/channelGroup/grp/harvestJob` — all four paged lists answer the same generic discriminator.
