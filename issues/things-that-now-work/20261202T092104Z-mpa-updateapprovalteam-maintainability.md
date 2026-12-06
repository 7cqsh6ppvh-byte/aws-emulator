Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: c32cf2450c685c106d91316b5fb000a72e4073c0

# The unsatisfiable M-of-N rule (the comparison and its sentence) is written out twice, once per write path, although its two neighbouring approver-list rules live once in state.rs

_Filed: 2026-12-02T09:21:04Z_
_Operation: UpdateApprovalTeam | Class: maintainability_

> _Note: this issue was identified against the code base at commit `c32cf2450c685c106d91316b5fb000a72e4073c0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The rule "an `MofN` strategy may not ask for more approvals (M) than the team has approvers (N)" is implemented twice in this crate's own code: once in `CreateApprovalTeam::handle` and once in `UpdateApprovalTeam::handle`. Each copy carries its own comparison and its own verbatim-identical message string, so the two can drift in either the comparison or the wording.

The crate already states the opposite convention for the two rules checked in the very same block of both handlers: `crate::state::repeated_identity` and `crate::state::malformed_approver_identity_source` live once in `state.rs`, each documented "Both write paths that take an approver list raise this one refusal, so neither can word it differently". The same pattern is applied to every other rule shared by two write paths — `tag_write_breach`, `create_tags_refusal`, `session_ceiling_refusal`, `deletion_schedule`. M-of-N is the one shared approver-list rule left in the handlers, and `UpdateApprovalTeam`'s own header calls it "the same unsatisfiable combination `CreateApprovalTeam` refuses".

A fix is a predicate in `state.rs` (M, N) -> `Option<ValidationException>` that both handlers lift into their own `ValidationException`, exactly as they already lift `repeated_identity`. Both responses and every existing test stay byte-identical: the message text is already the same in the two copies.

## Evidence

Copy 1 — services/service-com-amazonaws-mpa-awsfluffycoreservice/src/ops/create_approval_team.rs:391-400:
```
        if approval_strategy.min_approvals_required() > approver_count {
            return Err(CreateApprovalTeamErrorModeled::ValidationException(ValidationException {
                message: format!(
                    "ApprovalStrategy.MofN.MinApprovalsRequired ({}) must not exceed the number \
                     of Approvers ({approver_count}).",
                    approval_strategy.min_approvals_required()
                ),
            })
            .into());
        }
```

Copy 2 — services/service-com-amazonaws-mpa-awsfluffycoreservice/src/ops/update_approval_team.rs:353-366:
```
        // M of N is checked against the set the update PRODUCES, not the one it replaces.
        let resulting_count = i32::try_from(requested_approver_count).unwrap_or(i32::MAX);
        let resulting_min = new_strategy
            .unwrap_or(current_strategy)
            .min_approvals_required();
        if resulting_min > resulting_count {
            return Err(UpdateApprovalTeamErrorModeled::ValidationException(ValidationException {
                message: format!(
                    "ApprovalStrategy.MofN.MinApprovalsRequired ({resulting_min}) must not exceed \
                     the number of Approvers ({resulting_count})."
                ),
            })
            .into());
        }
```

The crate's own convention for a rule both write paths hold — services/service-com-amazonaws-mpa-awsfluffycoreservice/src/state.rs:4126-4130:
```
/// `PrimaryIdentitySourceArn` alone is
/// `@length(max: 1000)`, the whole bound of the message it goes into. Both write paths
/// that take an approver list raise this one refusal, so neither can word — or overrun —
/// it differently.
#[must_use]
pub fn repeated_identity<'a, I>(approvers: I) -> Option<ValidationException>
```
and state.rs:4161-4165:
```
/// grammar. Both write paths that take an approver list raise this one refusal, so neither
/// can word it differently.
#[must_use]
pub fn malformed_approver_identity_source<'a, I>(source_arns: I) -> Option<ValidationException>
```
both of which are called immediately beside the two duplicated M-of-N checks (create_approval_team.rs:375-390, update_approval_team.rs:317-335).

That it is ONE rule across the two paths — update_approval_team.rs:37-40:
```
//! * An `MofN` strategy asking for more approvals (M) than the team will have approvers
//!   (N) earns `ValidationException` (400) — the same unsatisfiable combination
//!   `CreateApprovalTeam` refuses, checked against the approver set the update produces.
```

Tests that cover both copies and must stay unchanged: tests/all/approval_team_lifecycle.rs:809-882 `m_of_n_must_not_exceed_the_approver_count` ("An `MofN` strategy that asks for more approvals (M) than the team has approvers (N) can never be satisfied, so it is refused — at create and at update alike", asserting 400 + `ValidationException` on create and on both update shapes), and tests/all/refused_write_mints_nothing.rs:178-215, whose rows drive the same refusal on `CreateApprovalTeam` and `UpdateApprovalTeam`.

## Steps to Reproduce

1. Read services/service-com-amazonaws-mpa-awsfluffycoreservice/src/ops/create_approval_team.rs:391-400 and services/service-com-amazonaws-mpa-awsfluffycoreservice/src/ops/update_approval_team.rs:353-366: the same comparison and the same message string appear in both.
2. Read state.rs:4126-4173: the two neighbouring approver-list refusals of those same handlers live once, each documented as the one refusal both write paths raise.
3. Change the sentence in one copy only — tests/all/approval_team_lifecycle.rs still passes (it asserts status and error code, not the text), so the two paths can word one rule two ways undetected.
