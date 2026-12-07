Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: e56a1a699b4ce562f7a6524b7be9669669f7b12d

# The four safety-rule operations skip the cross-account ARN authorization gate every other ARN-taking operation of this crate applies

_Filed: 2026-12-07T07:13:34Z_
_Operation: CreateSafetyRule | Class: error-response_

> _Note: this issue was identified against the code base at commit `e56a1a699b4ce562f7a6524b7be9669669f7b12d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state` states one rule for caller-supplied ARNs: every operation that takes one runs `read_resource_arn` first, which checks the ARN's FORM and then whether it names another account, lifting the second case into that operation's own `AccessDeniedException` (403). Five operations whose modelled error list omits `AccessDeniedException` widen it in through `extra_errors` precisely so they do not answer that class differently from the rest of the surface.

The four safety-rule operations do neither. `CreateSafetyRule` calls only `read_arn_format`; `DescribeSafetyRule`, `DeleteSafetyRule` and `UpdateSafetyRule` call only `read_arn_naming`, which (state.rs:1304-1310) is `read_arn_format` plus a resource-kind check and never reaches `authorize_resource_arn`. None of the four carries `extra_errors = ["AccessDeniedException"]`.

So a well-formed ARN naming ANOTHER account is not refused on these four paths: `DescribeSafetyRule`/`DeleteSafetyRule` fall through to the store lookup and answer `ResourceNotFoundException` (404), and `CreateSafetyRule` answers `ValidationException` (400) saying the foreign control panel "does not exist" — the exact leak the shared gate exists to prevent ("a caller who may not act on another account's resource never learns from the answer whether one is stored under it").

## Evidence

The crate's statement of the rule — `src/state.rs:1379-1382`:
```
/// resource never learns from the answer whether one is stored under it. Every operation
/// that takes a caller-supplied ARN of this service's resources asks here first, through
/// [`read_resource_arn`], with its own modelled name as `action`, and lifts the payload
/// into its own `AccessDeniedException` (403).
```

The precedent for an operation whose error list omits the shape — `src/ops/list_associated_route53_health_checks.rs:109-113`:
```
    // Widened in through `extra_errors`: this SERVICE models the shape, and every
    // operation of it that takes a caller-supplied resource ARN refuses one naming ANOTHER
    // account with it (`crate::state::read_resource_arn`). This operation's own error list
    // omits it, so it is widened in here rather than letting this one ARN-addressed read
    // answer that class differently from the rest of the surface.
```
(`grep extra_errors src/ops` finds it in `list_associated_route53_health_checks.rs`, `untag_resource.rs`, `get_resource_policy.rs`, `list_tags_for_resource.rs`, `tag_resource.rs` — and in none of the four safety-rule handlers.)

The four handlers that skip it:
* `src/ops/create_safety_rule.rs:227-230`:
```
        crate::state::read_arn_format(&panel_arn).map_err(invalid)?;
        for referenced in controls.referenced() {
            crate::state::read_arn_format(referenced).map_err(invalid)?;
        }
```
* `src/ops/describe_safety_rule.rs:145-148`, `src/ops/delete_safety_rule.rs:140-143`, `src/ops/update_safety_rule.rs:190-193` — all `crate::state::read_arn_naming(<arn>, &[crate::state::ResourceKind::SafetyRule])`.

And `read_arn_naming` carries no authorization stage — `src/state.rs:1304-1310`:
```
pub fn read_arn_naming(arn: &str, addressed: &[ResourceKind]) -> Result<(), String> {
    read_arn_format(arn)?;
    if ResourceKind::of(arn).is_some_and(|kind| addressed.contains(&kind)) {
        return Ok(());
    }
    Err(malformed_arn_message(arn))
}
```
whereas every other ARN-addressed handler uses `read_resource_arn_naming`, `src/state.rs:1365-1372`:
```
pub fn read_resource_arn_naming(
    action: &str,
    arn: &str,
    addressed: &[ResourceKind],
) -> Result<(), ArnRefused> {
    read_arn_naming(arn, addressed).map_err(ArnRefused::Malformed)?;
    authorize_resource_arn(action, arn).map_err(ArnRefused::Denied)
}
```

Test coverage: `tests/all/cross_account_authorization.rs:5-19` states the rule — "every operation that takes a caller-supplied ARN for one of this service's resources decides authorization from the REQUEST alone... The tables span what that rule generalises over: every implemented operation that carries such an ARN" — and its `cases_for` table (lines 94-228) lists 15 rows covering `ListSafetyRules` but none of `CreateSafetyRule`/`DescribeSafetyRule`/`UpdateSafetyRule`/`DeleteSafetyRule`. No handler doc states a reason for the exemption.

## Steps to Reproduce

1. Create a cluster and read its default control panel ARN, then swap the account segment of a safety-rule ARN of this emulator's account for a foreign one, e.g. `arn:aws:route53-recovery-control::123456789012:controlpanel/<id>/safetyrule/<id>`.
2. `GET /safetyrule/<foreign arn>` -> observe `ResourceNotFoundException` (404). Expected, by the rule quoted above: `AccessDeniedException` (403), as `GET /controlpanel/<same foreign account>` answers via `read_resource_arn_naming`.
3. `DELETE /safetyrule/<foreign arn>` and `PUT /safetyrule` with `{"AssertionRuleUpdate":{"SafetyRuleArn":"<foreign arn>","Name":"x","WaitPeriodMs":5000}}` -> same 404 instead of 403.
4. `POST /safetyrule` with an `AssertionRule` whose `ControlPanelArn` is `arn:aws:route53-recovery-control::123456789012:controlpanel/<id>` -> observe `ValidationException` 400 "Control Panel ... does not exist." instead of the 403 `CreateControlPanel`/`CreateRoutingControl` answer for a foreign-account parent ARN.
