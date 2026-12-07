Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 9296c6d95769e7cd94dedc2f2b7f8b30cc133ea5

# The addressed-ARN grammar bounds ApprovalTeamArn/SessionArn in BYTES, although the same module states a modelled @length counts CHARACTERS and its two sibling grammars count characters

_Filed: 2026-12-06T19:53:28Z_
_Operation: GetApprovalTeam | Class: validation_

> _Note: this issue was identified against the code base at commit `9296c6d95769e7cd94dedc2f2b7f8b30cc133ea5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`addressed_arn` is the one place every ARN-valued input member of this service is judged, and the module states that each grammar "reproduces its member's own modelled `@pattern` and `@length`". Two of the three length bounds in that module are measured in CHARACTERS (`is_qualified_policy_arn`, `is_unqualified_policy_arn`, `is_idc_instance_arn` all use `arn.chars().count()`), and the constant they use carries an explicit statement of the unit: "counted in CHARACTERS, the unit a modelled `@length` measures a string in".

The third bound — `MAX_ADDRESSED_ARN`, the `@length(max: 2048)` of `ApprovalTeamArn` and `SessionArn` — is applied with `arn.len()`, i.e. in BYTES (`is_approval_team_arn`, `is_session_arn`). The comment on `MAX_POLICY_REFERENCE` justifies the inconsistency with the claim that the policy members are the only ones "whose pattern admits a character outside ASCII at all (in the partition), so they are where the unit is observable" — but that claim is false for the addressed ARNs: `ApprovalTeamArn`'s and `SessionArn`'s own pattern puts `aws(-[^:]+)?` in the partition position, `[^:]` admits any character but a colon, and the crate's `is_arn_partition` deliberately reproduces that (`strip_prefix("aws-").is_some_and(|suffix| !suffix.is_empty())` — any non-empty suffix, multibyte included). So the unit IS observable on these members too.

This matters because the member's modelled `@length` is no longer enforced anywhere else: each of these input members carries `skip_validation`, which "drops this member's constraint traits alone", so the grammar function's own bound is the whole length rule for the request. An ARN whose partition carries non-ASCII characters and which is inside `@length(max: 2048)` in characters but over 2048 bytes is therefore refused 400 `ValidationException` "Invalid Resource Arn" instead of being resolved (403 for a foreign account, 404 for an ARN nothing is stored under) — the grammar is stricter than the pattern and length the model declares, which is exactly what the module says cannot happen ("so what this service accepts cannot drift from what the model declares").

The same two functions back every ARN-addressed operation of this crate (`GetApprovalTeam`, `UpdateApprovalTeam`, `StartActiveApprovalTeamDeletion`, `StartApprovalTeamBaseline`, `DeleteInactiveApprovalTeamVersion`, `ListSessions` through `screen_approval_team_arn`; `GetSession` and `CancelSession` through `screen_session_arn`), so one divergence reaches eight operations.

## Evidence

The bound that is measured in bytes — services/service-com-amazonaws-mpa-awsfluffycoreservice/src/state/addressed_arn.rs:38-43:
```
/// Longest ARN a member that ADDRESSES one of this service's own resources may carry:
/// `ApprovalTeamArn` and `SessionArn` are both `@length(min: 20, max: 2048)`
/// (`smithy_query(query="shape",shape="ApprovalTeamArn,SessionArn")`). The lower bound
/// needs no check of its own: the shortest value either pattern admits
/// (`arn:aws:mpa:<region>:<12 digits>:approval-team/<id>`) is already past 20 characters.
const MAX_ADDRESSED_ARN: usize = 2048;
```
and its two uses — addressed_arn.rs:114-117:
```
pub fn is_approval_team_arn(arn: &str) -> bool {
    arn.len() <= MAX_ADDRESSED_ARN && is_service_resource_arn(arn, APPROVAL_TEAM_RESOURCE)
}
```
addressed_arn.rs:127-131:
```
pub fn is_session_arn(arn: &str) -> bool {
    if arn.len() > MAX_ADDRESSED_ARN {
        return false;
    }
```

The unit the SAME module states, and the claim that justifies using it only for the policy members — addressed_arn.rs:45-51:
```
/// Longest ARN a policy-valued member may carry: `UnqualifiedPolicyArn` and
/// `QualifiedPolicyArn` are both `@length(max: 1224)`
/// (`smithy_query(query="shape",shape="UnqualifiedPolicyArn,QualifiedPolicyArn")`), counted
/// in CHARACTERS, the unit a modelled `@length` measures a string in — these are the policy
/// members whose pattern admits a character outside ASCII at all (in the partition), so
/// they are where the unit is observable.
const MAX_POLICY_REFERENCE: usize = 1224;
```
and the sibling grammars that honour it — addressed_arn.rs:169-171, 194-196, 208-211:
```
pub fn is_qualified_policy_arn(arn: &str) -> bool {
    if arn.chars().count() > MAX_POLICY_REFERENCE {
```
```
pub fn is_unqualified_policy_arn(arn: &str) -> bool {
    arn.chars().count() <= MAX_POLICY_REFERENCE && is_policy_arn(arn)
```
```
pub fn is_idc_instance_arn(arn: &str) -> bool {
    if arn.chars().count() > MAX_IDC_INSTANCE_ARN {
```

Why the "only the policy members" claim is wrong — the partition of an addressed ARN admits any non-colon character, by the member's own pattern (`^arn:aws(-[^:]+)?:mpa:[a-z0-9-]{1,20}:[0-9]{12}:approval-team/[a-zA-Z0-9._-]+$`, quoted in addressed_arn.rs:104-107) and by the crate's reproduction of it — services/service-com-amazonaws-mpa-awsfluffycoreservice/src/state.rs:4391-4398:
```
/// Whether `partition` fits the `aws(-[^:]+)?` partition segment this service's ARN
/// patterns declare: the `aws` partition, or one of its suffixed partitions.
fn is_arn_partition(partition: &str) -> bool {
    partition == "aws"
        || partition
            .strip_prefix("aws-")
            .is_some_and(|suffix| !suffix.is_empty())
}
```

The rule the module says these grammars keep — addressed_arn.rs:28-30:
```
//! Each grammar below reproduces its member's own modelled `@pattern` and `@length`, named
//! on the function, so what this service accepts cannot drift from what the model
//! declares.
```

That the handler's bound is the ONLY length rule left for the member — services/service-com-amazonaws-mpa-awsfluffycoreservice/src/ops/types/get_approval_team_types.rs:14-22:
```
// `skip_validation = ["Arn"]`: `Arn` targets `ApprovalTeamArn`, whose `@pattern` is this
// service's approval-team ARN grammar. A value outside it is the malformed-ARN class the
// operation raises as the modelled `ValidationException`, for the reason
// `crate::state::addressed_arn` states; `skip_validation` drops this member's constraint
// traits alone.
#[smithy_macros::smithy(
    shape = "com.amazonaws.mpa#GetApprovalTeamRequest",
    skip_validation = ["Arn"]
)]
```
(the same `skip_validation` on `SessionArn` in cancel_session_types.rs:23 and get_session_types.rs:19, and on `Arn` in update_approval_team_types.rs:19, start_approval_team_baseline_types.rs:19, start_active_approval_team_deletion_types.rs:18, delete_inactive_approval_team_version_types.rs:19, list_sessions_types.rs:21).

The handler that reaches it — services/service-com-amazonaws-mpa-awsfluffycoreservice/src/ops/get_approval_team.rs:196-205 (`screen_approval_team_arn(Self::NAME, &input.arn)` mapping `ResourceArnRefusal::Invalid` onto `ValidationException`).

Test coverage: tests/all/identity_source_arn_addressing.rs and tests/all/session_arn_nondisclosure.rs pin the ARN-grammar refusals, and session_arn_nondisclosure.rs:261 covers "a value past" the bound — but no row in the suite carries a non-ASCII partition, so nothing pins the unit for these two grammars; the policy grammars' character counting is the only place the crate records the unit.

## Steps to Reproduce

1. Build an approval-team ARN whose partition carries multibyte characters and which is inside the member's modelled `@length(max: 2048)` counted in characters but over 2048 BYTES: `arn:aws-` + 1000 × 'é' + `:mpa:us-east-1:<caller account>:approval-team/t` — 1051 characters, 2051 bytes.
2. GET /approval-teams/{that ARN} (GetApprovalTeam).
3. Observe 400 `ValidationException` with `Message` "Invalid Resource Arn": `is_approval_team_arn` refused it on `arn.len() <= MAX_ADDRESSED_ARN` (bytes) at src/state/addressed_arn.rs:116, although the member's `@pattern` admits the partition (`aws(-[^:]+)?`, reproduced by `is_arn_partition` at src/state.rs:4393) and its `@length(max: 2048)` admits 1051 characters — so the answer should have come from the lookup (403 for another account's ARN, 404 for an ARN nothing is stored under).
4. Send the same shape of value to a policy-valued member for the contrast: GET /policy-versions/{`arn:` + 60 × 'é' + `:mpa:::aws:policy/IdentityCenter/MPAApprovalTeamPolicy/$DEFAULT`} — `is_qualified_policy_arn` counts the same bound in characters (src/state/addressed_arn.rs:170) and the request is resolved against the catalog rather than refused as malformed.
5. Repeat step 1-3 with a session ARN against GET /sessions/{SessionArn} (CancelSession and GetSession share `is_session_arn`, src/state/addressed_arn.rs:129).
