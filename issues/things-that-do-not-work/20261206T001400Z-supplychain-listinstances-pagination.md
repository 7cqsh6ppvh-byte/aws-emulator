Issue-Severity: LOW
Issue-Gap-Class: pagination
Issue-Commit: fa305b9993f2ed6e613a609cfe4d06acf4a57f10

# ListInstances honours a nextToken issued for a different instanceNameFilter/instanceStateFilter, while the sibling filtered listing refuses exactly that

_Filed: 2026-12-06T00:13:59Z_
_Operation: ListInstances | Class: pagination_

> _Note: this issue was identified against the code base at commit `fa305b9993f2ed6e613a609cfe4d06acf4a57f10`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every other paginated operation in this crate binds its continuation token to the QUERY it was cut from and refuses a token presented back under a different query — the filtered listing `ListDataIntegrationEvents` puts the `eventType` filter in effect into the token and rejects a token whose filter does not match the request. `ListInstances` is the crate's other FILTERED listing (`instanceNameFilter`, `instanceStateFilter`), but its token payload is only the creation position: `encode_page_token(creation_seq)` stamps `scn:2:instance:` plus the position and nothing about the filters, and `decode_page_token` checks only the stamp and that the payload parses as a position. So a token cut from a page of `instanceNameFilter=alpha` is honoured as a boundary for an unfiltered listing (or for a listing with other filters) instead of being refused, while the same mismatch on the event listing is a 400 `ValidationException`. One crate therefore answers two different ways for one refusal class, and the check the sibling already implements is simply skipped on the one other filtered listing.

## Evidence

The rule, as the sibling filtered listing states and implements it — services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/list_data_integration_events.rs:280-289:
```
/// The page token naming the event keyed `event_id`, for the query it was cut from: the
/// instance addressed and the `eventType` filter in effect (empty when the request named
/// none).
/// ... Carrying the query identity is what lets a forged value, or one issued for another
/// instance or another filter, be refused instead of honoured as a boundary for THIS query.
```
and the check it performs, list_data_integration_events.rs:316-320:
```
    (fields.next().is_none()
        && token_instance == instance_id
        && token_filter == event_type.unwrap_or_default()
        && crate::state::is_modelled_uuid(token_key))
```

The path that skips it — services/service-com-amazonaws-supplychain-galaxypublicapigateway/src/ops/list_instances.rs:288-312 (the filters are nowhere in the token, and nowhere in the decode):
```
const PAGE_STAMP: &str = "scn:2:instance:";
...
fn encode_page_token(creation_seq: u64) -> String {
    ::hex::encode(format!("{PAGE_STAMP}{creation_seq}").as_bytes())
}
...
fn decode_page_token(token: &str) -> Option<u64> {
    let decoded = String::from_utf8(::hex::decode(token).ok()?).ok()?;
    decoded.strip_prefix(PAGE_STAMP)?.parse().ok()
}
```
while the same handler does read filters out of the request it is answering, list_instances.rs:196-197:
```
        let name_filter = input.instance_name_filter.unwrap_or_default();
        let state_filter = input.instance_state_filter.unwrap_or_default();
```

Test coverage: the instance listing's token round-trip and its filters are exercised separately (tests/all/instance_lifecycle.rs:565-620 for paging, :680-760 for the filters) and no test presents an instance token back under a different filter, so nothing pins the current acceptance; the sibling's query-identity refusal is exercised in tests/all/data_integration_events.rs:800-830.

## Steps to Reproduce

1. CreateInstance three times, with instanceName alpha, beta and alpha; poll GetInstance until each reports Active.
2. GET /api/instance?maxResults=1&instanceNameFilter=alpha — note the nextToken T the page carries.
3. GET /api/instance?maxResults=1&nextToken=T with NO instanceNameFilter — observe 200: a boundary cut from the filtered query is honoured for a different query.
4. For contrast, SendDataIntegrationEvent twice with two different eventTypes, then GET /api-data/data-integration/instance/{instanceId}/data-integration-events?maxResults=1&eventType=scn.data.reservation — note its nextToken T2.
5. GET /api-data/data-integration/instance/{instanceId}/data-integration-events?maxResults=1&nextToken=T2 with no eventType — observe 400 ValidationException, the refusal list_data_integration_events.rs:280-289 states for a token issued for another filter.
