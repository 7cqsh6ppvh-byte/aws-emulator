Issue-Severity: LOW
Issue-Gap-Class: error-response
Issue-Commit: 4f159348e7951d79322bf51de4e7ee0daf2ab61f

# Deserialization refusal does not name the first unreadable value when it sits inside MetricData

_Filed: 2026-12-02T15:38:19Z_
_Operation: BatchPutMetrics | Class: error-response_

> _Note: this issue was identified against the code base at commit `4f159348e7951d79322bf51de4e7ee0daf2ab61f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::service::envelope` states ONE rule for which of several unreadable values a request is refused for: the value the body carries FIRST, "as the codec stops at the first value it cannot read". The implementation breaks that rule whenever the first unreadable value sits inside a batch ITEM and a LATER top-level member is also unreadable, because `refusal_of` runs the whole top-level pass before it looks at any item: `unreadable_top_level_member` returns first and the sentence names the top-level member's JSON class, even though the request stated the item's offending value earlier in the body text (and the codec, reading members in body order, would have failed on the item first).

This is only reachable on `BatchPutMetrics`, because it is the only input of this service that declares a top-level member (`TrialComponentName`) beside its batch member (`MetricData`) — a `BatchGetMetrics` body has only `MetricQueries` at the top level, so its two passes can never disagree.

The divergence is confined to WHICH class the constant sentence names (`NUMBER_VALUE` vs `STRING_VALUE`); the status (400), the error code (`SerializationException`) and the body member (`Message`) are unaffected. No test pins the cross-depth case: the suite that pins this rule says so explicitly, so nothing in the crate justifies the divergence from the rule the module states.

## Evidence

The rule, stated unconditionally by the module that implements it — services/service-com-amazonaws-sagemakermetrics-sagemakermetricsservice/src/service/envelope.rs:24-28:

    //!   ... A body carrying SEVERAL
    //!   such values is refused for the one the request carries FIRST, as the codec stops at the
    //!   first value it cannot read: the body is walked in the order its own text declares its
    //!   members ([`submitted_members`] reads it as the document it arrived as), so one request
    //!   earns one sentence rather than one decided by how its keys sort;

The code under it, which decides the sentence by DEPTH before order — envelope.rs:398-414:

    fn refusal_of(input: &Schema, members: &Document) -> Option<Refusal> {
        // A value that never became a value comes first: ...
        if let Some(unreadable) = unreadable_top_level_member(input, members) {
            return Some(unreadable);
        }
        ...
        if let Some(unreadable) = unreadable_item_member(input, members) {
            return Some(unreadable);
        }

`unreadable_top_level_member` (envisible at envelope.rs:548-552) walks only the body's own top level, and `unreadable_item_member` (envelope.rs:565-578) — the pass that would have named the item's value — is reached only after it returns `None`.

That the rule is otherwise honoured, and honoured from the body's TEXT order, is pinned WITHIN one depth — tests/all/body_member_order.rs:113-128:

        (
            "put: a point's measurement, carried before its instant",
            ... r#"{"TrialComponentName": "tc-order",
                "MetricData": [{"Value": "x", "Timestamp": true}]}"#,
            "STRING_VALUE",
        ),
        (
            "put: the same point's values the other way round",
            ... r#"{"TrialComponentName": "tc-order",
                "MetricData": [{"Timestamp": true, "Value": "x"}]}"#,
            "BOOLEAN_VALUE",
        ),

and the same suite states that the CROSS-depth case is deliberately untested — tests/all/body_member_order.rs:10-13:

    //! The two passes of the envelope keep their own stated order (the body's own top level, then
    //! the item bound, then the items of a batch, `src/service/envelope.rs`); what this suite pins
    //! is which value WITHIN a pass is named, so every row states its unreadable values at one
    //! depth.

So no test or recorded row covers a body whose first unreadable value is inside `MetricData` and whose later `TrialComponentName` is unreadable too; the only statement about it is the module rule the code contradicts.

## Steps to Reproduce

1. Send `PUT /BatchPutMetrics` with the body TEXT `{"MetricData": [{"MetricName": "loss", "Timestamp": 1700000000, "Value": "x"}], "TrialComponentName": 7}` (the order matters, so send the raw text as tests/all/body_member_order.rs does).
2. The first value the body carries that its member cannot be read from is `"x"`, bound to `RawMetricData$Value` (a `Double`, and `"x"` is not one of `NON_FINITE_TEXTS`), so by the rule in envelope.rs:24-28 the refusal must state `Message: "STRING_VALUE is not an expected Json type"`.
3. Observe instead `Message: "NUMBER_VALUE is not an expected Json type"`: `refusal_of` (envelope.rs:402) returns `unreadable_top_level_member`'s verdict on `"TrialComponentName": 7` before `unreadable_item_member` (envelope.rs:412) ever reads the batch's items.
4. Send the same two faults in the opposite order, `{"TrialComponentName": 7, "MetricData": [{"MetricName": "loss", "Timestamp": 1700000000, "Value": "x"}]}`, and observe the SAME `NUMBER_VALUE` sentence — proving the body's declaration order did not decide the sentence for this pair, which is what the module rule says it must.
