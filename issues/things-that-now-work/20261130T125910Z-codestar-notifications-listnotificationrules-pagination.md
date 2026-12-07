Issue-Severity: MEDIUM
Issue-Gap-Class: pagination
Issue-Commit: 4a58c7a19e465dad5d79c953c3ebeb84385bfe3b

# A NextToken minted by one listing is honoured by the other two, silently skipping results instead of refusing the token

_Filed: 2026-11-30T12:59:10Z_
_Operation: ListNotificationRules | Class: pagination_

> _Note: this issue was identified against the code base at commit `4a58c7a19e465dad5d79c953c3ebeb84385bfe3b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

All three paginated operations of this crate (ListEventTypes, ListNotificationRules, ListTargets) mint and consume ONE page-token namespace through `crate::state::encode_page_token` / `decode_page_token`, but the integer those tokens carry names a position in TWO incompatible total orders: for ListEventTypes it is an index into the static `EVENT_TYPE_CATALOG`, and for ListNotificationRules / ListTargets it is a store `sequence` number handed out by `take_sequence()`.

Because the codec carries nothing that identifies the listing that minted a token, a token issued by `/listEventTypes` decodes successfully inside `/listNotificationRules` (and vice versa) and is used as a store sequence cursor. The result is a silently truncated listing: `/listNotificationRules` answers HTTP 200 with `NotificationRules: []` and no `NextToken` while the store holds rules, instead of the `InvalidNextTokenException` the model declares for a token that is not valid. A token from `/listNotificationRules` fed to `/listEventTypes` likewise skips an arbitrary prefix of the published catalog.

This contradicts two rules the crate states itself: (1) `decode_page_token`'s contract — a token this service did not mint must not decode, which the `v1:` prefix is said to guarantee — and (2) the principle the crate already applies to the OTHER opaque token it accepts, where the idempotency ledger key is deliberately `(operation, token)` "so one token used on two operations cannot hand either of them the other's resource". The page-token path has no such scoping, so one token used on two listings hands either of them the other's cursor.

## Evidence

The shared codec carries only a position, and claims a foreign token cannot decode — `src/state.rs:749-763`:
```
/// Encode the position a page ended at into an opaque `NextToken`.
///
/// Hex keeps the token inside `NextToken`'s `^[\w/+=]+$` pattern, and the version
/// prefix is what makes a token from anywhere else fail to decode.
pub fn encode_page_token(next_sequence: u64) -> String {
    hex::encode(format!("v1:{next_sequence}"))
}

/// Decode a `NextToken` back into the position it marks. `None` for anything this
/// service did not mint — the caller gets `InvalidNextTokenException`.
pub fn decode_page_token(token: &str) -> Option<u64> {
```

The two position spaces that share it:
* `src/ops/list_event_types.rs:192-197` — "The catalog's own order is the stable total order pages walk, so a token is the position in it the next page resumes at." followed by `.filter(|(position, _)| *position >= start)` over `st::EVENT_TYPE_CATALOG`;
* `src/ops/list_notification_rules.rs:182-185` — `store.rules_in_region_order(&region).into_iter().filter(|rule| rule.sequence >= start)`, with `src/ops/list_notification_rules.rs:207-212` minting `st::encode_page_token(sequence + 1)` ("Resume one position past the rule this page ended on");
* `src/ops/list_targets.rs:184-187` / `:209-213` — the same, over `targets_in_region_order` subscription sequences.

The scoping rule this crate applies to its other opaque token, and does not apply here — `src/state.rs:836-841`:
```
/// The ledger key for an idempotency token: the OPERATION as well as the token, so one
/// token used on two operations cannot hand either of them the other's resource.
fn idempotency_key(operation: &str, token: &str) -> String {
```

Test coverage: `tests/all/event_type_catalog_and_next_token.rs:266-338` runs undecodable tokens against `PAGINATED_PATHS = ["/listEventTypes", "/listNotificationRules", "/listTargets"]` (the closest row, `"76393a33"`, decodes to `v9:3` and so is refused on the version prefix), and `:340-398` (`a_token_a_page_issued_still_pages`) only ever replays a token on the SAME path it was issued by — so no existing test pins the cross-listing case either way.

## Steps to Reproduce

1. Seed three rules: POST /createNotificationRule three times in us-east-1 (each with one Target), so the store holds rules at sequences 0, 2, 4.
2. POST /listEventTypes with {"MaxResults": 30}: the catalog holds more than 30 entries, so the response carries a NextToken — hex of "v1:30", a CATALOG position.
3. POST /listNotificationRules with {"NextToken": "<the token from step 2>"}: the token decodes to start = 30, every seeded rule has sequence < 30, so the answer is HTTP 200 with NotificationRules: [] and no NextToken — three existing rules silently dropped, where the modelled InvalidNextTokenException is what a token that is not this listing's own should earn.
4. Reverse direction: POST /listNotificationRules with {"MaxResults": 1} to obtain a token, then POST /listEventTypes with that token — the catalog resumes at that store sequence and silently skips the entries before it.
