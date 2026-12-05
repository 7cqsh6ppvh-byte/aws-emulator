Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: bccc5119638009009dcf973ec91685bbfe5ccc95

# The MetricQueries -> MetricQuery item-shape pairing is stated twice, though the envelope layer claims to hold the one statement of it

_Filed: 2026-12-05T17:39:55Z_
_Operation: BatchGetMetrics | Class: maintainability_

> _Note: this issue was identified against the code base at commit `bccc5119638009009dcf973ec91685bbfe5ccc95`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate pairs a batch member to the ITEM shape its elements are read against in two places, while the envelope layer's own header asserts that pairing is stated once, in `item_schema`.

`crate::service::envelope::item_schema` is the stated pairing: `"MetricQueries" -> METRIC_QUERY_SCHEMA`, `"MetricData" -> RAW_METRIC_DATA_SCHEMA`. It is what lets the unreadable-value walk judge a value nested inside a query or a data point against the shape that value is bound to.

`crate::service::authorization::resources_submitted` needs the same pairing, for the same body, to read one query's `ResourceArn` out of a submitted element — and hard-codes `crate::ops::types::METRIC_QUERY_SCHEMA` inline instead of asking `item_schema`. The two copies can drift: the authorization reading already routes its OTHER half (which body key names a member) through the envelope's single reading `submitted_value`, precisely so the two layers cannot answer differently, and its own doc says so; only the item-shape half is restated. If `item_schema` were changed (a renamed member, a model that moves `MetricQuery` behind another shape), the unreadable walk would follow and the resource-reading pass would silently keep pairing the old shape — which decides which ARNs the IAM decision in front of an envelope refusal is taken on.

The fix is behaviour-preserving: widen `item_schema` to `pub(super)` and have `resources_submitted` ask it for the item shape of `METRIC_QUERIES_MEMBER`. No status, error code, body member, sentence or resource list changes, so every existing assertion holds.

## Evidence

The claim that the pairing is stated once — `services/service-com-amazonaws-sagemakermetrics-sagemakermetricsservice/src/service/envelope.rs:74-78`:
```
//! served is still refused for its size rather than for anything its items carry. The members
//! of an item are as deep as this service's inputs nest: a member `Schema` carries its
//! target's KIND but not its target's schema, so the one pairing of a list member to its item
//! shape is stated here ([`item_schema`]) rather than walked generically, and anything nested
//! deeper is left to the codec.
```

Copy 1, the statement that header points at — `src/service/envelope.rs:175-186`:
```
/// The ITEM shape each list member of this service's inputs carries.
///
/// A member `Schema` carries its target's KIND but not its target's schema, so the pairing
/// is stated here — which is what lets a value nested in a batch item be read against the
/// shape it is bound to, as the recorded refusal of a data point's `Value` requires.
fn item_schema(member_name: &str) -> Option<&'static Schema> {
    match member_name {
        "MetricQueries" => Some(crate::ops::types::METRIC_QUERY_SCHEMA),
        "MetricData" => Some(crate::ops::types::RAW_METRIC_DATA_SCHEMA),
        _ => None,
    }
}
```

Copy 2, the same pairing restated for the same body in the sibling module — `src/service/authorization.rs:198-216`:
```
        "BatchGetMetrics" => referenced_resources(
            submitted(input, members, METRIC_QUERIES_MEMBER)
                .and_then(::service_common::ordered_json::Document::entries)
                .unwrap_or_default()
                .iter()
                .take(crate::state::MAX_ITEMS_PER_REQUEST)
                .map(|query| {
                    // A query that is not an object carries no reference, exactly as one
                    // leaving the member out does.
                    if query.is_object() {
                        submitted_text(
                            crate::ops::types::METRIC_QUERY_SCHEMA,
                            query,
                            RESOURCE_ARN_MEMBER,
                        )
```

The same function's own rule for its OTHER half, which it does route through the envelope's single reading — `src/service/authorization.rs:238-247`:
```
/// The value the request carried for the member of `shape` spelled `member_name`, read
/// through the envelope layer's one reading of a submitted member
/// (`crate::service::envelope::submitted_value`): ...
///
/// One reading rather than a second one here, because this decision has to be taken on the
/// values that layer judges and the operation receives: the body is the document it arrived
/// as (`service_common::ordered_json`), which both layers share.
```

Test coverage both copies must keep passing unchanged (none of them asserts on the comments or on which function holds the pairing): the envelope unit tests `fn the_refusal_names_the_first_unreadable_value_the_request_carries` (`src/service/envelope.rs:1148`) and `fn a_request_past_the_item_bound_is_refused_before_anything_is_read` (`src/service/envelope.rs:1363`), which exercise copy 1; and the resource-reading path through copy 2 in `tests/all/envelope_refusal_authorization.rs:668` ("RULE: the IAM decision about the caller is taken before this service judges anything about"), `tests/all/repeated_body_key.rs:389` ("RULE: the IAM decision in front of an envelope refusal is taken on the resource the value") and `tests/all/zero_resource_authorization.rs:244`.

## Steps to Reproduce

1. Read src/service/envelope.rs:74-78: the envelope header states that "the one pairing of a list member to its item shape is stated here ([`item_schema`])".
2. Read src/service/envelope.rs:175-186: `item_schema` pairs "MetricQueries" with METRIC_QUERY_SCHEMA and "MetricData" with RAW_METRIC_DATA_SCHEMA.
3. Read src/service/authorization.rs:198-216: `resources_submitted`, reading the SAME submitted body, hard-codes `crate::ops::types::METRIC_QUERY_SCHEMA` for the elements of METRIC_QUERIES_MEMBER instead of calling `item_schema`, so the pairing exists twice.
4. Read src/service/authorization.rs:238-247: the other half of the same reading (which body key names a member) is deliberately routed through the envelope's single `submitted_value`, so only the item-shape half is duplicated.
5. Confirm the drift is observable in principle: change `item_schema`'s "MetricQueries" arm and only the unreadable-value walk follows; `resources_submitted` keeps pairing the old shape and the IAM decision in front of an envelope refusal would be taken on a different resource set.
6. Confirm the fix is behaviour-preserving: widening `item_schema` to `pub(super)` and calling it from `resources_submitted` leaves every status, error code, body member, sentence and resource list identical, so the tests named in the evidence pass unchanged.
