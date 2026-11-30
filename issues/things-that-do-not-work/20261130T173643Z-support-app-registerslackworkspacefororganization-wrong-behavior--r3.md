Issue-Severity: HIGH
Issue-Gap-Class: wrong-behavior
Issue-Commit: 3069db1ace9a7ba94176c46f35543ce5e701e748

# Organization membership is read from the raw `organization` slot, so an account that JOINED an organization is told it belongs to none

_Filed: 2026-11-30T17:36:43Z_
_Operation: RegisterSlackWorkspaceForOrganization | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `3069db1ace9a7ba94176c46f35543ce5e701e748`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::caller_account_type` decides the organization-membership precondition of RegisterSlackWorkspaceForOrganization by reading ONE field of the Organizations store — `organization`, the organization the caller CREATED — and returns `Ok(None)` for anything else. The Organizations crate records membership in TWO slots (`organization` for an organization the account manages, `member_organization` for one another account manages) and publishes exactly one accessor for the question supportapp is asking, `caller_organization()`, which reads both.

Consequences:

1. An account that belongs to an organization it JOINED is reported as belonging to none, so the handler answers the modelled ConflictException 409 "Account <id> doesn't belong to an organization in Organizations" (register_slack_workspace_for_organization.rs:317-323) for an account the very store it just read holds a membership for. On the router as mounted today that is the DEFAULT state of the emulated account — the Organizations service seeds `join_member_organization` at mount — so Organizations' own `DescribeOrganization` answers 200 on the same engine while Support App answers 409, and the whole Support App flow (register workspace → create channel configuration, which requires a registered workspace) is unreachable until a client first calls organizations:CreateOrganization.

2. The `ACCOUNT_TYPE_MEMBER` arm, and with it the member-account console-step exemption (register_slack_workspace_for_organization.rs:297) and the documented member-account ConflictException (line 347), can never be reached over the wire: `organization` is written in exactly one place, `create_organization`, which sets `master_account_id` to the emulator's own account, so `organization.master_account_id == caller` whenever that slot is `Some`. The crate's own tests reach the member role only by editing the Organizations store directly (`Emulator::hand_organization_to`).

The defect is the slot that is read, not the refusal: an account that truly belongs to no organization must still draw the 409. Reading the membership through Organizations' own `caller_organization()` (and deriving `management`/`member` from that record's `master_account_id`) keeps every existing row — the cleared-store 409, the CreateOrganization management case, and the handed-over member case — answering exactly as it does today.

## Evidence

This crate's own rule for the value it computes — services/service-com-amazonaws-supportapp-supportapp/src/state.rs:135-146:
```
/// Which `accountType` the calling account holds in its organization, or `Ok(None)` when
/// it belongs to no organization in Organizations.
...
/// whether an account is in an organization, and which account manages that
/// organization, is state the Organizations control plane owns. So it is READ from that
/// store through the one shared engine rather than assumed: `Ok(None)` is exactly the
/// condition the operation's `ConflictException` enumerates
```
The code under that doc — state.rs:165-175 — reads only one of the two membership slots:
```
    let Some(organization) = organizations.organization.as_ref() else {
        return Ok(None);
    };
    let caller = ::engine::emulator_account_id();
    if organization.master_account_id == caller {
        Ok(Some(ACCOUNT_TYPE_MANAGEMENT))
    } else if organizations.accounts.contains_key(caller) {
        Ok(Some(ACCOUNT_TYPE_MEMBER))
    } else {
        Ok(None)
    }
```
The store it reads holds the other slot — services/service-com-amazonaws-organizations-awsorganizationsv20161128/src/state.rs:42-44:
```
    /// The organization this account belongs to as a MEMBER of an organization ANOTHER
    /// account manages, or `None` while it belongs to no such organization.
    pub member_organization: Option<OrganizationRecord>,
```
and publishes the single accessor for this exact question — organizations/src/state.rs:593-604:
```
/// The organization the CALLING account belongs to, or `None` while it belongs to
/// none: the ONE place "is this account in an organization, and which one" is decided,
/// so no two operations can answer it differently.
...
    pub fn caller_organization(&self) -> Option<&OrganizationRecord> {
```
which `DescribeOrganization` answers from (organizations/src/ops/describe_organization.rs:146 `let organization = store.caller_organization().ok_or_else(|| {`), and which is seeded at mount — organizations/src/service.rs:88-89:
```
            if store.organization.is_none() && store.member_organization.is_none() {
                store.join_member_organization(crate::state::DEFAULT_FEATURE_SET);
```
Same-crate sibling rule this path breaks — services/service-com-amazonaws-supportapp-supportapp/src/state/authorization.rs:21-25: the cross-service read for IAM is taken "through the IAM service's OWN accessors (`principal_policies`, `permissions_boundary_document`), where the collection rule itself lives", while the Organizations read reaches past that service's accessor into a raw field.

Why the MEMBER arm is unreachable over the wire: `self.organization` is assigned in one place only (organizations/src/state.rs:488 `self.organization = Some(OrganizationRecord {`) with organizations/src/state.rs:480 `let master_account_id = ::engine::emulator_account_id().to_string();`, and `self.accounts.insert(` appears once (line 521, the management account).

Test coverage: services/service-com-amazonaws-supportapp-supportapp/tests/all/slack_channel_configurations.rs:114-120 acknowledges the default membership and wipes it so the 409 row is reachable — "Mounting the Organizations control plane establishes the organization the emulated account belongs to, so that store is cleared again right after"; tests/all/member_account_console_step_exemption.rs:141-147 reaches the member role only through `Emulator::hand_organization_to`, which edits the Organizations state struct ("there is no wire path to it").

## Steps to Reproduce

1. Boot the emulator with the router that mounts both this service and the Organizations control plane, and send no requests.
2. Call organizations DescribeOrganization: it answers HTTP 200 with an Organization whose MasterAccountId is an account other than the emulated one — the membership `EmulatedService::new` recorded via `join_member_organization` (organizations/src/service.rs:88-89), i.e. the caller is a MEMBER of an organization.
3. Call supportapp RegisterSlackWorkspaceForOrganization with {"teamId":"T012ABCDEFG"} (a workspace CONSOLE_AUTHORIZED_SLACK_WORKSPACES already holds).
4. Observed: HTTP 409 ConflictException "Account <id> doesn't belong to an organization in Organizations. To call the RegisterSlackWorkspaceForOrganization API, your account must be part of an organization in Organizations." — because `caller_account_type` saw `organization == None` and returned `Ok(None)`, although the store it read holds `member_organization`.
5. Call ListSlackWorkspaceConfigurations (empty) and CreateSlackChannelConfiguration for that teamId: 409 missing-workspace, so no Support App channel configuration can be created at all without first calling organizations:CreateOrganization.
6. Confirm the dead arm: with no direct edit of the Organizations store, no sequence of wire calls can make `caller_account_type` return `member`, so the member-account exemption at register_slack_workspace_for_organization.rs:297 and the member conflict at line 347 never execute.
