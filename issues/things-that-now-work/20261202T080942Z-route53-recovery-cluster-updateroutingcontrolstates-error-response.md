Issue-Severity: LOW
Issue-Gap-Class: error-response
Issue-Commit: 84ec1d06a04988fe08afd97d598bf6c349de7ba3

# The batch's own ValidationExceptions carry reason "other" while naming a member in fields, the pairing this crate reserves for fieldValidationFailed

_Filed: 2026-12-02T08:09:42Z_
_Operation: UpdateRoutingControlStates | Class: error-response_

> _Note: this issue was identified against the code base at commit `84ec1d06a04988fe08afd97d598bf6c349de7ba3`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`UpdateRoutingControlStates` builds its two operation-local refusals (a routing control named twice in one batch, and a batch spanning two clusters) through the local `validation_exception` helper, which sets `reason = "other"` AND populates `fields` with the member path `UpdateRoutingControlStateEntries.RoutingControlArn`.

That combination contradicts the rule this same crate states for the two `ValidationExceptionReason` values it uses. `crate::service::handler_refusal` defines `other` as the reason for "a refusal that is about no single member of the request" and `fieldValidationFailed` as the reason for "a refusal of ONE member's value — the refusal that also names that member in `Fields`", and its own member-naming refusal (`routing_control_state_outside_value_set`) follows that pairing, while its member-less refusal (`safety_rule_violation`) carries `other` and explicitly "names no member in `Fields`".

So for these two refusals the response's `reason` member tells a client the failure is about no single member while `fields` hands it a member name: one of the two modelled members is wrong, and the two code paths that build refusals of this API disagree about which pairing is correct. The `validation_exception` doc comment itself claims it reports "in the shape the boundary validator reports one: a message, the `reason` code, and the offending member in `fields`" — but the shape the crate's boundary-equivalent member refusal uses is `fieldValidationFailed` + `fields`, not `other` + `fields`. No test in the crate asserts the `reason` or `fields` of either refusal (the batch suite checks only the status and `__type`), so nothing pins the current pairing.

## Evidence

The rule, stated in this crate — `src/service/handler_refusal.rs:30-37`:
```
/// The modelled `ValidationExceptionReason` a refusal that is about no single member of the
/// request carries: the request's shape is valid and something else about it is not
const REASON_OTHER: &str = "other";

/// The modelled `ValidationExceptionReason` a refusal of ONE member's value carries — the
/// refusal that also names that member in `Fields`.
const REASON_FIELD_VALIDATION_FAILED: &str = "fieldValidationFailed";
```
and the sibling refusal that follows it, `src/service/handler_refusal.rs:44-53`:
```
/// panel's standing configuration is what refuses it — so it carries `Reason` `other` and
/// names no member in `Fields`
...
        reason: Some(REASON_OTHER.to_string()),
        fields: None,
```
versus the member-naming refusal, `src/service/handler_refusal.rs:112-119`:
```
        reason: Some(REASON_FIELD_VALIDATION_FAILED.to_string()),
        fields: Some(vec![ValidationExceptionField {
            name: member_path.to_string(),
```

The code that breaks the pairing — `src/ops/update_routing_control_states.rs:295-302` (duplicate entry):
```
                return Err(validation_exception(
                    format!(
                        "Routing control {} appears more than once in the request",
                        entry.routing_control_arn
                    ),
                    "other",
                    "UpdateRoutingControlStateEntries.RoutingControlArn",
                ));
```
and `src/ops/update_routing_control_states.rs:320-326` (batch spanning two clusters):
```
                    return Err(validation_exception(
                        format!(
                            "All routing controls in the request must be in cluster {first}"
                        ),
                        "other",
                        "UpdateRoutingControlStateEntries.RoutingControlArn",
                    ));
```
which the helper renders as reason + fields together — `src/ops/update_routing_control_states.rs:412-418`:
```
    UpdateRoutingControlStatesErrorModeled::ValidationException(ValidationException {
        message: message.clone(),
        reason: Some(reason.to_string()),
        fields: Some(vec![ValidationExceptionField {
            name: field.to_string(),
```
while its own doc at `src/ops/update_routing_control_states.rs:400-403` says it names "the member that was wrong in the shape the boundary validator reports one: a message, the `reason` code, and the offending member in `fields`".

Test coverage: `tests/all/routing_control_toggle.rs:816-843` exercises both refusals but asserts only `status` and `error_code(&body)` (`400` / `ValidationException`); a repo-wide grep for `reason` across `tests/` returns no assertion on a ValidationException's `reason` or `fields`, so neither pairing is pinned by a test.

## Steps to Reproduce

1. Create a cluster, a control panel and two routing controls through the recovery-control-config plane.
2. Call `UpdateRoutingControlStates` with two entries naming the SAME RoutingControlArn.
3. Observe the 400 `ValidationException` body carries `reason: "other"` together with `fields: [{name: "UpdateRoutingControlStateEntries.RoutingControlArn", ...}]`.
4. Compare with the crate's other member-naming refusal: send `RoutingControlState: "ON"` to the same operation and observe `reason: "fieldValidationFailed"` with the member named in `fields` (src/service/handler_refusal.rs:110-119).
5. Compare with the crate's member-less refusal: trigger a safety-rule violation and observe `reason: "other"` with no `fields` (src/service/handler_refusal.rs:48-53).
