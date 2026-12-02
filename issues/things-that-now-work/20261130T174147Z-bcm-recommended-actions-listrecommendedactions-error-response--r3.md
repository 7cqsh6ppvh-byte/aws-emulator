Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 2be4a3dac7ddc34fb0251b733f592809b166af47

# The cannotParse refusal reflects the caller's value into message and fieldList, breaking the crate's own "no refusal reflects caller-supplied request data" rule

_Filed: 2026-11-30T17:41:47Z_
_Operation: ListRecommendedActions | Class: error-response_

> _Note: this issue was identified against the code base at commit `2be4a3dac7ddc34fb0251b733f592809b166af47`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This crate states one absolute rule about how `ListRecommendedActions` words a refusal of its input: the value the request sent is NEVER written into the error body, so the strings a client logs and matches on are fixed. The `fieldValidationFailed` path honours it — `field_clause` renders the requirement over the constant `WITHHELD_VALUE` ("[redacted]") and `without_echoed_value` strips the value from the summary clause.

The `cannotParse` path in the SAME file does the opposite: `cannot_parse_input` writes the codec's own failure text straight into `ValidationException$message` AND into every `fieldList` entry's `message`, passed only through `echoed()` — a helper whose own doc describes it as "A caller-supplied value, capped before a refusal echoes it". For inputs whose codec clause interpolates the value, the refusal therefore carries the caller's request data verbatim.

Concretely: `{"maxResults": 1001}` (read, then refused) answers with the value withheld, while `{"maxResults": 99999999999999}` (not readable as an i32) answers with `message` and `fieldList[0].message` both equal to `number 99999999999999 does not fit in i32` — the caller's own number, reflected into the response body and into anything that logs it. Two refusals of the same member, one withholding and one echoing, and a client can no longer "match the message exactly" for the cannotParse class as the crate claims it can.

The divergence is in the crate's wording of a refusal only — the status (400), the modelled `reason` (`cannotParse`) and the named members are correct and must stay as they are.

## Evidence

The rule the crate states, in the handler that renders the refusals — services/service-com-amazonaws-bcmrecommendedactions-awsbillingandcostmanagementrecommendedactions/src/ops/list_recommended_actions.rs:213-226:
```
/// What a `fieldList` entry states where the clause's value would stand: a FIXED
/// token, never the value the request sent in the refused member.
///
/// A per-field message is the part of a refusal a client surfaces to a human and
/// logs, so this service states the requirement a member failed and withholds what
/// that member carried - the slot is a constant, so no refusal reflects
/// caller-supplied request data into an error body or into a log, and a client may
/// match the message exactly.
const WITHHELD_VALUE: &str = "[redacted]";
```
and the module doc that repeats it, src/ops/list_recommended_actions.rs:62-65: "NEITHER statement discloses the value the request sent in that member: the entry states the requirement over the fixed token [`WITHHELD_VALUE`] where a value would stand, and the summary names no value at all".
The crate's test states the same rule over its refusals, tests/all/constraint_refusal_wording.rs:58-61: "/// The token a `fieldList` entry carries where the clause's value would stand. A\n/// FIXED string: this service states the requirement a member failed and withholds\n/// what that member carried, whichever constraint class it belongs to.\nconst WITHHELD: &str = \"[redacted]\";"

The path in the same file that breaks it — src/ops/list_recommended_actions.rs:435-447:
```
    let field_list: Vec<ValidationExceptionField> = members
        .iter()
        .take(MAX_VIOLATIONS)
        .map(|(name, message)| ValidationExceptionField {
            name: echoed(name),
            message: echoed(message),
        })
        .collect();
    ListRecommendedActionsErrorModeled::ValidationException(ValidationException {
        message: echoed(detail),
```
with `echoed`'s own doc admitting what it carries, src/ops/list_recommended_actions.rs:525-531: "/// A caller-supplied value, capped before a refusal echoes it: a message must not\n/// amplify an arbitrarily long request value into the response."

Where `detail`/`members` come from — src/service.rs:186-194:
```
                aws_smithy_schema_server::ProtocolError::Serde(serde_error) => {
                    Some(InputRefusal::Unreadable {
                        detail: serde_error.to_string(),
                        members: Self::unreadable_members(protocol, req),
```

Proof the codec's text interpolates the caller's value — vendor/smithy-schema-server/src/json.rs:905-908:
```
    fn read_byte(&mut self, schema: &Schema) -> Result<i8, SerdeError> {
        let v = self.read_long(schema)?;
        i8::try_from(v).map_err(|_| SerdeError::custom(format!("number {v} does not fit in i8")))
```
and the i32 reader this input's `maxResults` uses, vendor/smithy-schema-server/src/json.rs:917: `i32::try_from(v).map_err(|_| SerdeError::custom(format!("number {v} does not fit in i32")))`.

The withholding half, for contrast — src/ops/list_recommended_actions.rs:400-413 (`field_clause`, `"Value {value} failed to satisfy constraint: {}"` with `value` fixed to `WITHHELD_VALUE`) and :368-377 (`without_echoed_value`, `value: None`).

Test coverage that must keep passing: tests/all/unreadable_input.rs:273-313 `a_member_the_service_cannot_read_is_refused_as_cannot_parse_naming_that_member` asserts only `reason == "cannotParse"`, the member names, and `!message.is_empty()` (lines 306-310); every one of its cases (tests/all/unreadable_input.rs:243-269) is a TYPE mismatch (`"ten"`, `7`, `1`) whose codec clause carries no value, so nothing pins the echo.

## Steps to Reproduce

1. POST / with `X-Amz-Target: AWSBillingAndCostManagementRecommendedActions.ListRecommendedActions` and body `{"maxResults": 1001}`. Observe the refusal withholds the value: `fieldList[0].message` is `Value [redacted] failed to satisfy constraint: ...` (src/ops/list_recommended_actions.rs:400-413).
2. POST the same target with body `{"maxResults": 99999999999999}` — an integer the codec cannot read as i32.
3. Follow src/service.rs:154-199: `ListRecommendedActionsInput::deserialize` fails with `SerdeError::custom("number 99999999999999 does not fit in i32")` (vendor/smithy-schema-server/src/json.rs:917), `refusal_of` returns `None` for a custom Serde error, so the seam builds `InputRefusal::Unreadable { detail: serde_error.to_string(), .. }` (src/service.rs:192) and `unreadable_members` (src/service.rs:214-258) probes the single member and records the same clause for `maxResults`.
4. Observe the 400 body: `message` and `fieldList[0].message` both read `number 99999999999999 does not fit in i32` — the caller's value reflected into the error body, which src/ops/list_recommended_actions.rs:213-226 says no refusal of this input does.
5. Compare the two refusals of the same member: one states the requirement over the fixed `[redacted]` token, the other states the caller's number, so a client cannot match the cannotParse message exactly as the crate's rule promises.
