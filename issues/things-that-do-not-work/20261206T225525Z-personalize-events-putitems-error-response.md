Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: e9c4ebfb6d20a7521d69899146597eb46b91fb3c

# A request that both omits a required member and carries an out-of-bounds value is refused stating only the absence, not every violated member

_Filed: 2026-12-06T22:55:25Z_
_Operation: PutItems | Class: error-response_

> _Note: this issue was identified against the code base at commit `e9c4ebfb6d20a7521d69899146597eb46b91fb3c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`src/service/validation.rs` declares ONE dialect for every constraint refusal of this service and commits, without qualification, to stating EVERY violated member in one counted envelope. The `AbsentMemberGate` that owns the absence half of that promise SHORT-CIRCUITS: `run` builds the absence violations first, and as soon as that list is non-empty it renders the refusal and RETURNS, so the request never reaches the framework's own constraint walk and the value-constraint violations (`@length`, `@pattern`) the SAME request carries are never stated.

So a request that breaks one rule of each kind is answered with a 1-clause envelope: `POST /items` with `{"items": []}` is refused `1 validation error detected: Value at 'datasetArn' failed to satisfy constraint: Member must not be null`, although the empty `items` list is also outside its declared `@length 1..10` — which the same service states as a clause of its own whenever `datasetArn` happens to be present (pinned by the test row `a datasetArn outside its pattern and an empty items list` -> 2 clauses). The caller fixes `datasetArn`, re-sends, and is refused again for `items`: exactly the loop the gate's own doc says it exists to prevent.

The module's own unit test asserts the mixed envelope IS the right answer (a row of `absent("actionInteractions")` + `MinLength(1)` on `trackingId` expecting `2 validation errors detected: ...`), so `refused()` can render a mix — no code path can ever hand it one. The integration test that would catch this states in its own RULE comment that it covers refusals "whether the members were absent, out of bounds, or a mix of the two", but not one of its four rows actually mixes an absence with an out-of-bounds value.

This is NOT the already-open PutActionInteractions/error-response issue (20261206T091611Z), whose cause is the catalog's scope — `REQUIRED_MEMBERS` lists top-level members only, so NESTED absences are under-reported. Here every member involved is top-level and in the catalog; the cause is the early `return` in `AbsentMemberGate::run`, which suppresses the violations the framework walk would have added. The gate instance cited is `put_items_gate` (`src/service.rs:99`, dispatched at `src/service.rs:165`); all five operations are wrapped the same way.

## Evidence

The unconditional rule, `services/service-com-amazonaws-personalizeevents-amazonpersonalizeevents/src/service/validation.rs:25-26`:
```
//! * EVERY violated member is stated, in member-path order, and the count the envelope
//!   opens with is the number of clauses that follow.
```
The other side — the gate renders the absence violations ALONE and returns, `src/service/validation.rs:250-265`:
```
        Box::pin(async move {
            let started = std::time::Instant::now();
            let absent = absent_required_members::<O>(req);
            if let Some(stated) = refused(&Refusal::Invalid(absent.clone())) {
...
                return svc
                    .definition()
                    .refusal_response(ProtocolError::Invalid(absent), Some(stated), req);
            }
```
`absent_required_members` collects nothing but `ViolationKind::MissingRequiredMember` (`src/service/validation.rs:144-153`), so no `@length`/`@pattern` violation of the same request is in the list that is rendered; the framework walk that would have found them is only reached on the fall-through path (`src/service/validation.rs:272-278`).

The crate asserts the mixed envelope is the correct answer, `src/service/validation.rs:372-381`:
```
            (
                "one absent member and one value out of bounds",
                vec![
                    outside("trackingId", ViolationKind::MinLength(1), ""),
                    absent("actionInteractions"),
                ],
                "2 validation errors detected: Value at 'actionInteractions' failed to satisfy \
                 constraint: Member must not be null; Value at 'trackingId' failed to satisfy \
                 constraint: Member must have length greater than or equal to 1",
            ),
```

Test coverage — the integration test claims the mix and never exercises it, `tests/all/constraint_refusal_messages.rs:500-536`:
```
/// RULE: a request that breaks several rules at once states one clause per violated
/// constraint, counted and ordered by the member each names — whether the members were
/// absent, out of bounds, or a mix of the two.
```
its four rows are: two min-length clauses (`{"trackingId": "", "actionInteractions": []}`), pattern + min-length (`{"datasetArn": "nope", "items": []}`), two absences (`/events`), two absences (`/users`) — no row carries an absence AND an out-of-bounds value. Row two also proves the framework states two VALUE violations of one request together, `tests/all/constraint_refusal_messages.rs:518-523`:
```
            "a datasetArn outside its pattern and an empty items list",
            "/items",
            json!({ "datasetArn": "nope", "items": [] }),
            vec![pattern_clause("datasetArn"), min_length_clause("items", 1)],
```

## Steps to Reproduce

1. POST /items with the body `{"items": []}` (the `datasetArn` member is absent, and the `items` list is under its declared `@length` minimum of 1).
2. Observe the answer: HTTP 400 with `1 validation error detected: Value at 'datasetArn' failed to satisfy constraint: Member must not be null`. Expected per `src/service/validation.rs:25-26`: `2 validation errors detected: Value at 'datasetArn' ... Member must not be null; Value at 'items' ... Member must have length greater than or equal to 1`.
3. Add a valid `datasetArn` and re-send `{"datasetArn": "arn:aws:personalize:us-east-1:123456789012:dataset/demo/ITEMS", "items": []}`: the `items` clause now appears (pinned by tests/all/constraint_refusal_messages.rs:444-449), showing the clause was suppressed by the gate's early return and not by the framework.
4. Repeat on /events with `{"trackingId": "", "eventList": [{"eventType": "click", "sentAt": 1764000000.0}]}` — `sessionId` is absent and `trackingId` is under its `@length` minimum: only the `sessionId` clause is stated, so the envelope counts 1 where the dialect requires 2.
