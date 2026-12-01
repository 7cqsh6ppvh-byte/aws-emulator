Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 2544fa8e66e7a199d0d006b92d1c7e512916015f

# A body that declares TrialComponentName twice escapes the "Invalid resource." refusal and ingests metrics under a name that states no value, unreadable forever

_Filed: 2026-11-29T20:26:02Z_
_Operation: BatchPutMetrics | Class: validation_

> _Note: this issue was identified against the code base at commit `2544fa8e66e7a199d0d006b92d1c7e512916015f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate's envelope layer refuses a `BatchPutMetrics` that "names no trial component" before the operation runs, and it reads blank text as naming nothing. But the pass that applies that rule (`unset_member_refusal` -> `submitted_value`) stops at the FIRST body key naming the member, while the codec that actually builds the input assigns the member once per occurrence, so the LAST key wins. The two therefore disagree for a body that declares `TrialComponentName` twice, which is exactly what `declared_members`' own doc forbids ("every pass of this layer reads a key the way the codec reads it").

Consequence: a body such as `{"TrialComponentName":"tc-1","MetricData":[...],"TrialComponentName":""}` earns NO envelope refusal (the first occurrence states a value), the handler then receives `trial_component_name == ""`, and `state.record("", ...)` creates a trial-component entry keyed by a name that states no value and stores the point in it. The call answers HTTP 200 with `Errors: []` — "ingested" — for a request this service's own rule refuses with HTTP 400 `Invalid resource.`.

The stored series is then unreachable for the life of the process: `BatchGetMetrics` resolves a component through `trial_component_of`, which returns `None` when the ARN's final segment states no value, so no query can ever name that component. The write also consumes one of the `MAX_TRIAL_COMPONENTS` slots that nothing can free. The same substitution also silently changes the IAM decision the handler takes: `trial_component_addressed` turns the blank name into `ANY_RESOURCE`, so the call is judged against the wildcard instead of the trial-component ARN the body's first key named — which is the resource the envelope's own `resources_submitted` path would have judged.

## Evidence

The rule the request escapes — `services/service-com-amazonaws-sagemakermetrics-sagemakermetricsservice/src/service/envelope.rs:29-31`:
```
//! * a `BatchPutMetrics` that names no trial component to associate the metrics with:
//!   HTTP 400 with the constant [`INVALID_RESOURCE`] in the body member spelled `message`;
```
and blank text IS no value — `src/service/envelope.rs:619-636`:
```
/// Whether the request carries NO value for a member: the key is absent, its value is JSON
/// `null`, or it is an empty collection or blank text — a list with no element and a name
/// with no non-blank character state no more than an absent member does.
...
        Some(Document::Text(text)) => super::member_text::states_no_value(text),
```

The pass that reads only the FIRST occurrence — `src/service/envelope.rs:598-617`:
```
fn submitted_value<'a>(
    shape: &'a Schema,
    submitted: &'a Document,
    member_name: &str,
) -> Option<&'a Document> {
    declared_members(shape, submitted)
        .find(|(member, _)| member.member_name() == Some(member_name))
        .map(|(_, held)| held)
}
...
fn unset_member_refusal(input: &Schema, members: &Document) -> Option<Refusal> {
    input.members().iter().find_map(|member| {
        let name = member.member_name()?;
        let refusal = unset_member_refusal_for(name)?;
        carries_no_value(submitted_value(input, members, name)).then_some(refusal)
```
while the SAME module claims both halves read a key as the codec does — `src/service/envelope.rs:569-575`:
```
/// stated first, in this build and in every other. A key the body declares twice is walked
/// twice, as the text carries it.
///
/// This module's ONE pairing of a body key to a member: the rule itself — a member's wire
/// name is its `@jsonName` when the model gives one, else its Smithy member name — is the
/// workspace's single statement of it (`service_common::json_wire_values`), so every pass
/// of this layer reads a key the way the codec reads it.
```
and the shared document value states the first-wins reading that `find` inherits — `services/common/src/ordered_json.rs:62-66`:
```
    /// An object, as `(name, value)` in DECLARATION order. A name declared twice keeps
    /// both entries, exactly as the text carries them, and the FIRST declaration is the
    /// one [`Document::get`] answers
```

The codec takes the LAST occurrence — `vendor/smithy-schema-server/src/json.rs:792-819` calls the consumer once per key:
```
        loop {
            match self.next_token()? {
                Token::EndObject { .. } => return Ok(()),
                Token::ObjectKey { key, .. } => {
...
                    if let Some(member) = member {
                        consumer(member, self)?;
```
and the generated struct reader overwrites its slot each time — `vendor/smithy-macros/src/lib.rs:2761-2773`:
```
        deserialize_arms.push(quote! {
            Some(#arm_idx) => {
...
                #slot_ident = ::std::option::Option::Some(__read.map_err(|__e| {
```

What the handler then does with it — `src/ops/batch_put_metrics.rs:199-207` and `:254`:
```
        let resources = [crate::service::authorization::trial_component_addressed(
            ctx,
            &input.trial_component_name,
        )];
...
            match state.record(&input.trial_component_name, &raw.metric_name, datum) {
```
(`src/service/authorization.rs:104-107`: `if crate::service::member_text::states_no_value(trial_component_name) { return ANY_RESOURCE.to_string(); }`), and the store creates the entry unconditionally — `src/state.rs:187-194`:
```
        let component = self
            .components
            .entry(trial_component_name.to_string())
            .or_insert_with(|| TrialComponentMetrics {
```

Why the point can never be read back — `src/ops/batch_get_metrics.rs:471-474`:
```
fn trial_component_of(resource_arn: &str) -> Option<&str> {
    let (_, name) = resource_arn.rsplit_once('/')?;
    (!crate::service::member_text::states_no_value(name)).then_some(name)
}
```
with `src/ops/batch_get_metrics.rs:523-525` answering `nothing_matched()` for `None`.

Test coverage: nothing in the crate sends a body key twice — `grep -n 'twice|duplicate'` over `src/` and `tests/` matches only `src/service/envelope.rs:569` (the doc above), `src/service/authorization.rs:317` ("the same reference twice", two ARNs in one batch) and `tests/all/metrics_roundtrip.rs:1343` ("Written twice", the idempotence of two separate requests). So the fix changes no existing assertion.

## Steps to Reproduce

1. Read src/service/envelope.rs:29-31 and :619-636: a BatchPutMetrics whose TrialComponentName states no value (blank text included) is refused HTTP 400 with the body member `message` = "Invalid resource." before anything is ingested.
2. Send PUT /BatchPutMetrics with the RAW body (not buildable through serde_json::json!, which collapses duplicate keys): {"TrialComponentName":"tc-1","MetricData":[{"MetricName":"loss","Timestamp":1700000000,"Step":0,"Value":2.5}],"TrialComponentName":""}
3. Observed: HTTP 200 with {"Errors":[]} — src/service/envelope.rs:603-605 reads the FIRST "TrialComponentName" ("tc-1", a value), so no refusal is derived, while vendor/smithy-schema-server/src/json.rs:812-813 plus vendor/smithy-macros/src/lib.rs:2770 hand the handler the LAST one ("").
4. Expected from the quoted rule: the request is refused HTTP 400 ValidationException with message "Invalid resource.", and nothing is ingested.
5. Confirm the state is now unreachable: BatchGetMetrics for any ResourceArn ending in `/` (segment "") answers Status=Complete with empty lists (src/ops/batch_get_metrics.rs:471-474 returns None for a segment that states no value), so the stored point can never be read, while it holds one of src/state.rs:19 MAX_TRIAL_COMPONENTS slots.
6. Repeat with the blank spelling {"TrialComponentName":"tc-1",...,"TrialComponentName":"   "} for the same 200 and a component keyed by "   ".
