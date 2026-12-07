Issue-Severity: LOW
Issue-Gap-Class: maintainability
Issue-Commit: fa305b9993f2ed6e613a609cfe4d06acf4a57f10

# Consolidate the contradictory statements of whose precondition the console-authorization lookup is

_Filed: 2026-12-06T00:09:24Z_
_Operation: RegisterSlackWorkspaceForOrganization | Class: maintainability_

> _Note: this issue was identified against the code base at commit `fa305b9993f2ed6e613a609cfe4d06acf4a57f10`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

The scope of the Support Center console-authorization precondition (`unauthorized_workspace_not_found`) is stated twice in this crate, and the two statements have already drifted into saying opposite things.

`src/state.rs` (where the rule lives) and the inline comment inside the handler both say the lookup is the precondition of EVERY caller, which is what the code does and what the test suite pins. The `RegisterSlackWorkspaceForOrganization` module doc at the top of the very same handler file says the opposite twice: that the role the caller's organization gives it "decides WHICH precondition the call has to meet", and that "A MEMBER account is exempt ... so that lookup is not its precondition at all".

The code does not do that: `store.unauthorized_workspace_not_found(&input.team_id)` is evaluated and answered with `ResourceNotFoundException` before `account_type` is consulted for anything, so a member account hits the same 404 as the management account. A maintainer reading this operation's own contract header therefore gets the reverse of the rule the handler implements, and either copy can be "fixed" into a behavioural regression against the rule `state.rs` owns. The fix is to leave one statement of the rule (the one `state.rs` owns, which the code and the tests follow) and drop the contradicting copy; no response and no existing test changes.

## Evidence

The copy that contradicts the code — services/service-com-amazonaws-supportapp-supportapp/src/ops/register_slack_workspace_for_organization.rs:12-14 and :26-30:
```
//! request identifies is looked up ahead of the registry write — but the role the
//! caller's organization gives it is read first, because that role decides WHICH
//! precondition the call has to meet.
...
//! nothing is registered. A MEMBER account is exempt — "Member accounts don't need to
//! authorize the Slack workspace manually through the Amazon Web Services Support
//! Center" — so that lookup is not its precondition at all: its call is decided by
//! whether the management account has registered the workspace for the organization (see
//! below).
```

The code under it, same file, lines 298-311 — the lookup runs for every caller, before `account_type` is used at line 316:
```
        let not_found = {
            let store = state.lock();
            store.unauthorized_workspace_not_found(&input.team_id)
        };
        if let Some(message) = not_found {
            return Err(
                RegisterSlackWorkspaceForOrganizationErrorModeled::ResourceNotFoundException(
```

The other copy of the rule, which the code follows — services/service-com-amazonaws-supportapp-supportapp/src/state.rs:483-491:
```
/// That console step is what makes a workspace EXIST for this API, so this is the
/// precondition of EVERY caller, settled — like every other lookup of the resource a
/// request IDENTIFIES — before any further precondition on the CALLING ACCOUNT. The
/// documented exemption "Member accounts don't need to authorize the Slack workspace
/// manually through the Amazon Web Services Support Center" is satisfied by these
/// authorizations being the organization's rather than each account's
```

And the handler's own inline comment, register_slack_workspace_for_organization.rs:286-295, agreeing with `state.rs` and not with its module doc:
```
        // precondition on the calling account, exactly as the operations that act on a
        // stored Slack channel configuration do, and for EVERY caller: a Slack workspace
        ...
        // the Slack workspace manually through the Amazon Web Services Support Center" is
        // satisfied by the authorizations being the ORGANIZATION's rather than each
        // account's — a member account takes no console step of its own — and not by the
        // existence of the workspace going unchecked for it
```

Test coverage that pins the implemented rule (so a consolidation to the `state.rs` wording changes no test): tests/all/member_account_console_step_exemption.rs:333-414 `a_member_account_is_refused_by_what_its_own_call_turns_on` asserts `assert_workspace_not_found` (404) for a member account whenever the console authorization is absent, and tests/all/workspace_existence_before_the_caller_role.rs:262-363 `a_workspace_that_exists_for_nobody_is_the_miss_for_every_caller_role` asserts the same 404 "as a member account".

## Steps to Reproduce

1. Read services/service-com-amazonaws-supportapp-supportapp/src/ops/register_slack_workspace_for_organization.rs:26-30 — the module doc states a member account is exempt from the console-authorization lookup, so "that lookup is not its precondition at all".
2. Read the handler body in the same file at lines 298-311: `store.unauthorized_workspace_not_found(&input.team_id)` is evaluated and answered with `ResourceNotFoundException` before `account_type` is consulted at line 316, i.e. for every caller.
3. Read services/service-com-amazonaws-supportapp-supportapp/src/state.rs:483-491, which states the opposite of the module doc: "this is the precondition of EVERY caller".
4. Observe that tests/all/member_account_console_step_exemption.rs and tests/all/workspace_existence_before_the_caller_role.rs both assert the 404 for a member account, so the module doc is the drifted copy.
