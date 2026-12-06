Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 45cc240deb4519b94ba0458e67d01ff32bc0dbed

# The absent-member gate only covers top-level input members, so a request omitting several required members of a nested record is still refused naming one

_Filed: 2026-12-06T09:16:11Z_
_Operation: PutActionInteractions | Class: error-response_

> _Note: this issue was identified against the code base at commit `45cc240deb4519b94ba0458e67d01ff32bc0dbed`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`src/service/validation.rs` declares one dialect for every constraint refusal of this service, and the third bullet of its module doc commits unconditionally to "EVERY violated member is stated, in member-path order, and the count the envelope opens with is the number of clauses that follow". The doc then explains that this is the ONE bullet that needs more than the framework's refusal, because "the generated deserializer stops at the first `@required` member it cannot fill ... so a request that left two members out reaches the refusal seam describing one", and names `AbsentMemberGate` as "what closes that".

The gate closes it only for the TOP-LEVEL input members. Its catalog `REQUIRED_MEMBERS` lists nothing but the five operations' own input members, and `absent_required_members` / `carries_value` look only at the top-level keys of the request body, resolved against `O::INPUT_SCHEMA.members()` — the input shape's own members. The required members of the NESTED record shapes are never looked for.

So for the two operations whose nested record has more than one `@required` member the promised rule does not hold. `ActionInteraction` has four bare (required) fields — `action_id`, `session_id`, `timestamp`, `event_type` (`src/ops/types/put_action_interactions_types.rs:23-33`) — and `Event` has two, `event_type` and `sent_at` (`src/ops/types/put_events_types.rs:25-35`). A `POST /action-interactions` body that carries both top-level members but an empty record object passes the gate untouched (nothing is absent at the top level), reaches the generated deserializer, and — by the crate's own statement about that deserializer — is refused describing ONE member, so the envelope opens with `1 validation error detected` for a request that broke four rules. The same client then fixes one member and is refused again, which is exactly the loop the gate's doc says it exists to prevent.

The gap is not admitted anywhere: the doc states the rule without qualification, and no comment in `validation.rs` scopes the rule to top-level members or gives a reason for stopping there.

## Evidence

The rule the module commits to — `src/service/validation.rs:25-26`:
```
//! * EVERY violated member is stated, in member-path order, and the count the envelope
//!   opens with is the number of clauses that follow.
```
and why the gate exists — `src/service/validation.rs:28-34`:
```
//! Only the last of those needs more than the framework's own refusal: absence is found
//! while READING a request, and the generated deserializer stops at the first `@required`
//! member it cannot fill (`missing_member` in the generated `deserialize`), so a request
//! that left two members out reaches the refusal seam describing one. [`AbsentMemberGate`]
//! is what closes that: it reads the members the request's body carries BEFORE the
//! operation runs, states every required one of them that carries no value, and hands a
//! request that left none out straight to the generated handler.
```

The other side — the catalog holds ONLY top-level input members, `src/service/validation.rs:64-73`:
```
const REQUIRED_MEMBERS: &[(&str, &[&str])] = &[
    (
        "PutActionInteractions",
        &["actionInteractions", "trackingId"],
    ),
    ("PutActions", &["actions", "datasetArn"]),
    ("PutEvents", &["eventList", "sessionId", "trackingId"]),
    ("PutItems", &["datasetArn", "items"]),
    ("PutUsers", &["datasetArn", "users"]),
];
```
and the check walks only the body's top-level keys against the INPUT shape's own members — `src/service/validation.rs:144-154`:
```
    required
        .iter()
        .filter(|member| !carries_value(&carried, O::INPUT_SCHEMA, member))
```
`src/service/validation.rs:183-194`:
```
    let declared = input_schema
        .members()
        .iter()
        .copied()
        .find(|declared| declared.member_name() == Some(member));
...
    carried.get(key).is_some_and(|value| !value.is_null())
```

The nested shapes whose required members are therefore never gated — `src/ops/types/put_action_interactions_types.rs:23-29` (a bare field is a `@required` member, per `validation.rs:56-58`):
```
pub struct ActionInteraction {
    pub action_id: String,
    pub user_id: Option<String>,
    pub session_id: String,
    pub timestamp: ::aws_smithy_types::DateTime,
    pub event_type: String,
```
`src/ops/types/put_events_types.rs:25-31`:
```
pub struct Event {
    pub event_id: Option<String>,
    pub event_type: String,
...
    pub sent_at: ::aws_smithy_types::DateTime,
```

Test coverage: every row of `tests/all/constraint_refusal_messages.rs:294 every_member_a_request_left_out_is_stated_in_one_counted_envelope` and of `:504 several_broken_rules_are_stated_as_several_counted_clauses` omits only TOP-LEVEL members (`ROUTES[*].required`, constraint_refusal_messages.rs:197-218); `valid_body` is built "with the nested records carrying only the members their own shapes require" (constraint_refusal_messages.rs:220-252), so no test ever omits a nested required member and nothing pins the behaviour described here.

## Steps to Reproduce

1. POST /action-interactions with the body `{"trackingId":"tracker-1","actionInteractions":[{}]}` — the record omits all four of `ActionInteraction`'s required members (`actionId`, `sessionId`, `timestamp`, `eventType`).
2. Observe the gate finds nothing absent (both top-level members are carried), so the request is handed to the generated handler and the deserializer refuses it. Expected from `validation.rs:25-26`: one clause per violated member, i.e. `4 validation errors detected: ...`. Actual: a `1 validation error detected: ...` envelope, because — as `validation.rs:30-32` itself states — the deserializer "stops at the first `@required` member it cannot fill".
3. Compare with the top-level case the same rule covers: POST /action-interactions with `{}` is refused `2 validation errors detected: Value at 'actionInteractions' ...; Value at 'trackingId' ...` (pinned by tests/all/constraint_refusal_messages.rs:294).
4. Repeat for /events with `{"trackingId":"tracker-1","sessionId":"s","eventList":[{}]}` — `Event$eventType` and `Event$sentAt` are both absent and only one is stated.
