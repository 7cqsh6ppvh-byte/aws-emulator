Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 274192022095436fd4404702b193e9b3a4aab4cc

# The malformed-ARN class is decided before the store for Policies but after the 409/402 store refusals for an approver's PrimaryIdentitySourceArn, so one class is answered two ways

_Filed: 2026-12-04T17:21:10Z_
_Operation: CreateApprovalTeam | Class: error-response_

> _Note: this issue was identified against the code base at commit `274192022095436fd4404702b193e9b3a4aab4cc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`CreateApprovalTeam` raises the SAME refusal class — the malformed-ARN class this crate states exactly one sentence for (`crate::state::invalid_arn`, 400 `ValidationException` "Invalid Resource Arn") — at two different points of the handler, on opposite sides of the refusals that depend on STORED state.

* For `Policies` the class is decided from the request alone, before the store is even locked (create_approval_team.rs:263-267), which the comment above it states as the rule: "a reference's FORM is a property of the request alone ... decided before this store is reached".
* For an approver's `PrimaryIdentitySourceArn` — documented by `crate::state::malformed_approver_identity_source` as "the one sentence this service answers the malformed-ARN class with ([`invalid_arn`], 400)", and equally a property of the request alone (it is a pure grammar test, `is_identity_source_arn`) — the same class is decided at create_approval_team.rs:375-382, i.e. AFTER the duplicate-name `ConflictException` (409, :308-316) and after the `ServiceQuotaExceededException` (402, :321-332), both of which are properties of the store rather than of the request.

Consequence on the wire: one and the same "doubly-bad" request is classified by WHICH member carries the malformed ARN. A create that names an existing team name and carries `PrimaryIdentitySourceArn: "not-an-arn"` is answered 409 ConflictException; the same create carrying a malformed `PolicyArn` instead is answered 400 ValidationException "Invalid Resource Arn". The two request-only rules that sit beside the approver grammar (`repeated_identity`, :383-390, and the unsatisfiable M-of-N comparison, :391-400) are behind the same two store refusals, so a duplicate name plus `MinApprovalsRequired` greater than the approver count is also answered 409 instead of the 400 the handler's own doc announces for it.

The sibling create in this crate orders the identical two classes the other way round: `CreateIdentitySource` decides both of its request-only refusals — the absent `IamIdentityCenter` member (create_identity_source.rs:294-304) and the `Region` that names no AWS Region (:314-319) — BEFORE its own store ceiling (:324-335). So the two creates of this crate disagree about whether a request-only refusal precedes a store-state refusal.

Scope of the defect: WHERE the three request-only refusals are raised in `CreateApprovalTeam`, not what they say. Moving them ahead of the name conflict and the store ceiling (beside the `Policies` grammar screen, which already runs there) leaves every refusal's status, code and sentence unchanged.

## Evidence

The rule the handler states for the member whose class IS decided first — services/service-com-amazonaws-mpa-awsfluffycoreservice/src/ops/create_approval_team.rs:255-267:
```
        // `Policies` ATTACHES policies to the team, and a reference's FORM is a property
        // of the request alone: a value that is not a qualified policy reference names no
        // version whatever the catalog holds, so it is the malformed-ARN class this
        // service states one sentence for, decided before this store is reached. The
        // member carries that grammar as an ARN `@pattern`, and the class is raised HERE
        // rather than at the framework's constraint boundary so the sentence reaches the
        // caller on the modelled `ValidationException`'s own `Message` member
        // (`crate::state::addressed_arn`).
        if let Some(refusal) = crate::state::addressed_arn::malformed_policy_reference(
            input.policies.iter().map(|policy| policy.policy_arn.as_str()),
        ) {
            return Err(CreateApprovalTeamErrorModeled::ValidationException(refusal).into());
        }
```

The store-state refusals that are decided next — create_approval_team.rs:308-316 and :321-332:
```
        if state.name_index.contains_key(&input.name) {
            return Err(CreateApprovalTeamErrorModeled::ConflictException(ConflictException {
                message: crate::state::bounded_message(format!(
                    "An approval team named '{}' already exists in this account.",
                    input.name
```
```
        if state.approval_teams.len() >= crate::state::MAX_APPROVAL_TEAMS {
            return Err(CreateApprovalTeamErrorModeled::ServiceQuotaExceededException(
```

The SAME class, decided only afterwards — create_approval_team.rs:370-382:
```
        // `PrimaryIdentitySourceArn` is documented to carry the identity source's ARN and
        // the model gives it no pattern, so the boundary validator passes a value that
        // addresses no identity source: this service's own ARN rule refuses it here,
        // before any approver is invited, so a stored approver's identity source is always
        // one this service could have minted.
        if let Some(malformed) = crate::state::malformed_approver_identity_source(
            input
                .approvers
                .iter()
                .map(|a| a.primary_identity_source_arn.as_str()),
        ) {
            return Err(CreateApprovalTeamErrorModeled::ValidationException(malformed).into());
        }
```
and that it is the very same one-sentence class — src/state.rs:4209-4234 (`malformed_approver_identity_source`):
```
/// It is therefore refused with the one sentence this service answers the
/// malformed-ARN class with ([`invalid_arn`], 400), which names neither the member nor the
/// grammar. Both write paths that take an approver list raise this one refusal, so neither
/// can word it differently.
```
with the service-level statement that it is ONE rule — src/state/addressed_arn.rs:19-23:
```
//! member absent and reads no message. So every member that carries an ARN is taken OFF
//! the boundary — `skip_validation` for that member on its input shape in
//! `crate::ops::types` — and judged here, which also makes the malformed-ARN class ONE
//! rule for the whole service
```

The sibling create, which puts its request-only refusals ahead of its store ceiling — src/ops/create_identity_source.rs:294-304, :314-319, then :324-328:
```
        let Some(parameters) = input.identity_source_parameters.iam_identity_center.as_ref() else {
            return Err(CreateIdentitySourceErrorModeled::ValidationException(
```
```
        if !crate::state::is_aws_region(&parameters.region) {
            return Err(CreateIdentitySourceErrorModeled::ValidationException(
                crate::state::invalid_region("Region", &parameters.region),
```
```
        if state.identity_sources.len() >= crate::state::MAX_IDENTITY_SOURCES {
            return Err(CreateIdentitySourceErrorModeled::ServiceQuotaExceededException(
```

And the ordering principle this crate pins elsewhere for exactly this hazard — src/ops/list_policy_versions.rs:210-213:
```
        // ([`crate::state::page_after_key`]). The order matches this crate's two other
        // listings of ONE named resource's records: the request's own shape (its token)
        // first, then whether the resource exists — so one and the same doubly-bad
        // request is classified the same way across the family.
```

Test coverage: no test sends a doubly-bad create. tests/all/approver_identity_source_arn.rs:269-296 sends each malformed `PrimaryIdentitySourceArn` under a FRESH team name (`format!("refused-team-{row:02}")`), so the 409 never competes with the 400; tests/all/write_path_input_validation.rs:277 exercises the `Policies` rows the same way; the only create 409 assertions use conforming bodies. Raising the three request-only refusals earlier therefore leaves every existing assertion unchanged.

## Steps to Reproduce

1. Record the caller's account as the organization's management account (as tests/all/approval_team_lifecycle.rs does) so CreateApprovalTeam reaches its handler.
2. POST /approval-teams with Name "team-a", one approver carrying a well-formed identity-source ARN, Policies [{"PolicyArn": "arn:aws:mpa:::aws:policy/IdentityCenter/MPAApprovalTeamPolicy/$DEFAULT"}] and ApprovalStrategy MofN MinApprovalsRequired 1 — 200.
3. POST /approval-teams again with Name "team-a" (now a duplicate) and Approvers [{"PrimaryIdentityId":"identity-0001","PrimaryIdentitySourceArn":"not-an-arn"}].
4. Observe 409 ConflictException "An approval team named 'team-a' already exists in this account." — the malformed-ARN class the handler states one sentence for is never reached.
5. Send the same duplicate-name body but with Policies [{"PolicyArn": "not-an-arn"}] and a well-formed approver source: observe 400 ValidationException "Invalid Resource Arn" — the same class, decided before the store is reached (create_approval_team.rs:263-267).
6. Repeat step 3 with a well-formed approver source but ApprovalStrategy MofN MinApprovalsRequired 5 against one approver: 409 again, instead of the 400 create_approval_team.rs:391-400 states for an M-of-N that can never be satisfied.
7. Contrast the sibling create: POST /identity-sources with Region "not-a-region" answers 400 before CreateIdentitySource consults its store ceiling (create_identity_source.rs:314-319 ahead of :324-335).
