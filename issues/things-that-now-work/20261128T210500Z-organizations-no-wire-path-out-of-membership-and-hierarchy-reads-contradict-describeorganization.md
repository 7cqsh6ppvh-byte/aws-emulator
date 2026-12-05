Issue-Severity: MEDIUM
Issue-Gap-Class: fidelity

# organizations: an account cannot leave the organization it belongs to over the wire, and the hierarchy reads tell a member account it belongs to none

_Filed: 2026-11-28T21:05:00Z_
_Operation: DescribeOrganization | Class: fidelity_

Filed while fixing 20261125T155531Z-fms-both-organization-scoped-administrator-checks-are-blocked.md, whose fix made the emulated account a member of an organization another account manages (the state both Firewall Manager organization-scoped checks presuppose). Two consequences of that are gaps of their own, neither of which that fix claims.

## Description

Two causes.

Cause 1 of 2: there is no wire path out of (or into) organization membership, so the standalone-account arm is reachable only in-process.

AWS: an account leaves the organization it belongs to through `LeaveOrganization` (a member account removing itself) or `RemoveAccountFromOrganization` (the management account removing it), and the management account dissolves the organization with `DeleteOrganization`; past any of those the account belongs to no organization and every organization-scoped read answers 404 `AWSOrganizationsNotInUseException`. A client can therefore move an account between the two topologies and observe both.

Emulator: `LeaveOrganization` and `DeleteOrganization` are not even modelled handlers in this crate (`src/ops/SKIPPED_STUBS.md`), and `RemoveAccountFromOrganization` still carries the scaffold header and answers HTTP 501. The membership the control plane records at mount (`src/service.rs`, `EmulatedService::new` -> `crate::state::ComAmazonawsOrganizationsAwsorganizationsv20161128State::join_member_organization`) can therefore be replaced only by `CreateOrganization` — which moves the account to the organization it manages — and cleared only by a test reaching into the store (`clear_membership`, which every suite that needs the standalone arm now calls: `core/router/tests/all/account_standalone_identity_without_an_organization.rs`, `core/router/tests/all/ec2_capacity_manager_organization_scope_needs_an_organization.rs`, `core/router/tests/all/service_quotas_template_organization_gate.rs`, the organizations crate's own `standalone_router`, and the mpa and taxsettings harnesses).

Why: a replaying client cannot reach the standalone topology at all, so the behaviour recorded for an account that belongs to no organization is unobservable over the wire — in particular the account check `account.start-primary-email-update-self-target-denied`, whose precondition is `organizations:DescribeOrganization` answering `AWSOrganizationsNotInUseException`, and the Service Quotas template plane's `NoAvailableOrganizationException` arm. The emulator presents ONE account, so the two topologies cannot both hold on one boot; what is missing is the REQUEST that moves between them.

Fix: implement the membership writers this crate skips — `LeaveOrganization` (the caller leaves the organization it belongs to), `RemoveAccountFromOrganization` and `DeleteOrganization` — against `crate::state`'s membership pair (`organization` / `member_organization`, cleared through `clear_membership`), so a client can put the presented account in either topology and read it back through `DescribeOrganization`. A per-caller membership keyed on the request's credentials would be the fuller answer, but the emulator presents a single account id (`engine::emulator_account_id`), so the wire path is the reachable one.

Cause 2 of 2: the hierarchy reads answer a member account `AWSOrganizationsNotInUseException`, contradicting `DescribeOrganization` on the same boot.

AWS: `ListRoots`, `CreateOrganizationalUnit`, `DescribeOrganizationalUnit`, `ListOrganizationalUnitsForParent` and `DeleteOrganizationalUnit` are operations only the organization's management account (or a delegated administrator) can perform; a member account that calls them is refused `AccessDeniedException`, not `AWSOrganizationsNotInUseException`, whose own documentation states the condition it is for: "Your account isn't a member of an organization. To make this request, you must use the credentials of an account that belongs to an organization."

Emulator: each of those handlers keys its refusal on `store.organization` — the organization this account MANAGES — so with the default membership recorded, `DescribeOrganization` answers 200 for a caller the very next `ListRoots` tells it is a member of no organization. The two answers cannot both be right.

Why: the idiomatic probe reads `DescribeOrganization`, learns it is a member account, and then gets an error code that says the opposite of what it just read; a client branching on `AWSOrganizationsNotInUseException` to decide "not enrolled" is sent down the enrolment path by an account that IS enrolled.

Fix: those five handlers should decide from the caller's membership the way `DescribeOrganization` now does (`crate::state::...::caller_organization`): `AWSOrganizationsNotInUseException` only when the caller belongs to no organization, and the modelled `AccessDeniedException` when it belongs to one it does not manage (each of the five declares that error). The organization-scoped refusal is one rule, so it belongs in one place in `crate::state` beside `NOT_IN_USE_MESSAGE`.

## Evidence

Cause 1: `services/service-com-amazonaws-organizations-awsorganizationsv20161128/src/ops/remove_account_from_organization.rs` carries `//! SCAFFOLDED, NOT IMPLEMENTED:` and answers 501; `src/ops/SKIPPED_STUBS.md` lists the operations with no handler at all; `src/service.rs` `EmulatedService::new` records the default membership; `src/state.rs` `clear_membership` is reachable only in-process.

Cause 2: `services/service-com-amazonaws-organizations-awsorganizationsv20161128/src/ops/list_roots.rs` (and the four OU handlers) refuse on `store.organization.as_ref().ok_or_else(...)` with `crate::state::NOT_IN_USE_MESSAGE`, while `src/ops/describe_organization.rs` answers from `store.caller_organization()`.

## Steps to Reproduce

1. Boot the emulator fresh.
2. Call organizations `DescribeOrganization` with no input -> HTTP 200, `Organization.MasterAccountId` a 12-digit account id other than the caller's.
3. Call organizations `ListRoots` with no input -> HTTP 404 `AWSOrganizationsNotInUseException` "Your account isn't a member of an organization. ...", contradicting step 2. Expected: the modelled `AccessDeniedException` for a member account that is not the management account.
4. Try to reach the standalone topology over the wire: `RemoveAccountFromOrganization{AccountId=<the caller>}` -> HTTP 501; `LeaveOrganization` / `DeleteOrganization` -> no modelled handler. Expected: the account leaves the organization, and step 2 then answers 404 `AWSOrganizationsNotInUseException`.
