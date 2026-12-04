Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: f9cf6977785c3f2ab5e151401a544cfa8ff3536b

# Boundary ValidationExceptions omit the @required `reason` (and `fieldList`) that this crate's own handler refusals always carry

_Filed: 2026-12-02T13:39:33Z_
_Operation: ActivateEmailContact | Class: error-response_

> _Note: this issue was identified against the code base at commit `f9cf6977785c3f2ab5e151401a544cfa8ff3536b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

This service answers the SAME modelled `ValidationException` (400) in two different SHAPES, depending on which layer refused the request.

* A refusal a HANDLER raises is built by `crate::state::field_validation_failure` / `crate::state::pattern_validation_failure`, which always populate `reason` (`fieldValidationFailed`) and a `fieldList` naming the member at fault.
* A refusal the framework's centralized constraint walk raises is reworded by `src/service/validation.rs::refused`, whose return type is `smithy_server_runtime::Refused` — a code and a message and nothing else. The pre-dispatch JSON renderer then writes `{"__type":"ValidationException","message":"…"}`, so `reason` and `fieldList` are absent.

`ValidationException$reason` is `@required` in this service's model, so the second body is missing a member the model says every instance of that shape carries. `ActivateEmailContact` shows both shapes for ONE member: a `code` of six characters (outside `Token`'s `@length 7..7` / `^[a-z0-9]{7}$`, so the walk refuses it) answers a body with no `reason` and no `fieldList`, while a well-formed code that disagrees with the stored token answers `crate::state::activation_token_mismatch`, carrying both. The same split hits every other constrained member of the service (`name`, `emailAddress`, the `tags` map's entry count, `maxResults`).

That contradicts the rule the crate states for itself in `src/service/validation.rs`: that a constraint the walk applies and one a handler applies "read alike". Only the MESSAGE reads alike today; the response SHAPE does not. The defect is in the walk-path body (the handler-built one carries what the model declares), and closing it does not change any message: the gap is additive.

## Evidence

Model side — `ValidationException$reason` is `@required` (smithy_query(query="shape",shape="ValidationException")):
```
"ValidationException": {"type": "structure", "errorKind": "client", "httpError": 400, "members": {"message": {"target": "ErrorMessage", "required": true}, "reason": {"target": "ValidationExceptionReason", "required": true, "type": "enum", "doc": "<p>The reason why your input is considered invalid.</p>"}, "fieldList": {"target": "ValidationExceptionFieldList", "type": "list"}}}
```

Handler side — every refusal this crate builds itself carries both members. src/state.rs:763-773:
```
/// The modelled 400 blaming one named input member.
pub fn field_validation_failure(member: &str, why: &str) -> ValidationException {
    ValidationException {
        message: format!("{member} {why}"),
        reason: VALIDATION_REASON_FIELD.to_string(),
        field_list: Some(vec![ValidationExceptionField {
            name: member.to_string(),
            message: why.to_string(),
        }]),
    }
}
```
and src/state.rs:830-838 (`pattern_validation_failure`, the hand-applied `@pattern` path):
```
    ValidationException {
        message: ::service_common::validation_message::envelope_over(std::slice::from_ref(&clause))
            .unwrap_or(clause),
        reason: VALIDATION_REASON_FIELD.to_string(),
        field_list: Some(vec![ValidationExceptionField {
            name: path.to_string(),
            message: ::service_common::validation_message::requirement(kind),
        }]),
    }
```
and the activation mismatch, src/state.rs:791-798, which carries `reason` + `fieldList` naming `code`.

Boundary side — the seam this service rewords the walk's refusal through can carry neither member. src/service/validation.rs:35-43:
```
pub(crate) fn refused(refusal: &Refusal) -> Option<Refused> {
    if let Some(refused) = service_common::validation_message::property_count_refusal(refusal) {
        return Some(refused);
    }
    service_common::validation_message::aws_validation_refusal_withholding_violations(
        refusal,
        |violation| violation.value.is_some() || violation.sensitive,
    )
}
```
vendor/smithy-server-runtime/src/pre_dispatch.rs:182-188:
```
pub struct Refused {
    /// Error code / `__type` shape name.
    pub code: String,
    /// Human-readable message, unescaped — each protocol escapes it itself.
    pub message: String,
}
```
and the body that renderer writes, vendor/smithy-server-runtime/src/pre_dispatch.rs:462-464:
```
    let (type_name, message) = apply(chosen, type_name, message);
    let message = escape_json(&message);
    let body = format!(r#"{{"__type":"{type_name}","message":"{message}"}}"#);
```

The rule the two sides are supposed to keep — src/service/validation.rs:23-26:
```
//! Nothing here is keyed to an operation or to a submitted value, so one rule covers every
//! constrained member of every operation of this service; the `@pattern`s this service has
//! to apply ITSELF (`crate::state::pattern_validation_failure`) are worded through the
//! same renderings, so a constraint the walk applies and one a handler applies read alike.
```

Test coverage (nothing pins the absence, and the handler side is pinned to carry both): tests/all/error_message_templates.rs:274-313 asserts only the status, the `error_code` and the `message` for every walk refusal and never looks at `reason`/`fieldList`; tests/all/hand_applied_pattern_refusals.rs:485-489 (`let fields = body.get("fieldList") … panic!("expected a fieldList")`) and tests/all/email_contact_name_pattern.rs:255-260 require them on the handler-applied refusals; tests/all/activation_token_resource.rs:117-118 asserts their absence only for `ResourceNotFoundException`, a shape that declares neither.

Closable inside a service crate, with a helper already in this workspace: service-com-amazonaws-geoplaces-placesservice/src/service/validation.rs:5-20 states the identical gap ("[`smithy_server_runtime::Refused`] is a code and a message: it cannot carry `reason` or `fieldList` at all") and answers the modelled shape from a front wrapping each operation, driven by `service_common::validation::refusing_violations` (services/common/src/validation.rs:241).

## Steps to Reproduce

1. Create a contact and call SendActivationCode for it, so a token is outstanding.
2. PUT /emailcontacts/{arn}/activate/aaaaaa (a six-character `code`, outside `Token`'s @length 7..7): the walk refuses it and the body is `{"__type":"ValidationException","message":"2 validation errors detected: …"}` — no `reason`, no `fieldList`.
3. PUT /emailcontacts/{arn}/activate/0000000 (well formed, but not the stored code): the handler refuses it through `crate::state::activation_token_mismatch` (src/state.rs:787-799), and the body carries `reason: "fieldValidationFailed"` plus a `fieldList` entry naming `code`.
4. Compare the two bodies against the model: `smithy_query(query="shape",shape="ValidationException")` marks `reason` `@required`, so the first body omits a member every instance of the shape must carry.
5. Read src/service/validation.rs:23-26 against src/state.rs:763-773 — the crate states the two paths "read alike", while only one of them populates the modelled members.
6. Repeat with any other walk-refused member (`name` past 64 characters, `maxResults=0`, a 201-entry `tags` map) to see the same two-shaped answer across the service.
