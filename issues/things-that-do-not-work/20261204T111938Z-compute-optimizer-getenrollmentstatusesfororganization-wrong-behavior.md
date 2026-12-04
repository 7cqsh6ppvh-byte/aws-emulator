Issue-Severity: HIGH
Issue-Gap-Class: wrong-behavior
Issue-Commit: 60931c481eb2241f9e70bcc94c771b95a7c55e67

# The organization member-account store is populated by no code path, so every organization-facing surface can only refuse

_Filed: 2026-12-04T11:19:38Z_
_Operation: GetEnrollmentStatusesForOrganization | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `60931c481eb2241f9e70bcc94c771b95a7c55e67`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::OrganizationMemberStore` is the record every organization-facing surface of this crate is decided from, and in a running emulator it is ALWAYS EMPTY: it is constructed once as `OrganizationMemberStore::default()` and `OrganizationMemberStore::insert` is called from no handler and from no state helper — only from the test suites, which reach into the store directly. Because `manages_an_organization()` is defined as `!self.organization_members.is_empty()`, every surface gated on it answers the refusal branch unconditionally, for every request, in every state:

* `GetEnrollmentStatusesForOrganization` always answers 400 `InvalidParameterValueException` with `NOT_A_MANAGEMENT_ACCOUNT_MESSAGE`; the whole reporting path below that gate (`organization_enrollment_statuses`, `account_enrollment_matches_filters`, `offset_page`) is unreachable over the wire.
* `UpdateEnrollmentStatus` with `includeMemberAccounts=true` is always refused by `include_member_accounts_rejection`, so `organization_members.enroll_all(...)` can never run.
* The shared export admission refuses `includeMemberAccounts=true` for all nine `Export*Recommendations` operations by the same gate.
* `PutRecommendationPreferences`/`DeleteRecommendationPreferences` can never accept an `Organization` scope (`organization_scope_rejection`).
* `answers_for_account` can never admit any account but the emulator's own, so every reader's `accountIds` naming a member account is refused with `CROSS_ACCOUNT_MESSAGE`, and `GetEnrollmentStatus` can only ever report `memberAccountsEnrolled=false` and `numberOfMemberAccountsOptedIn=0`.

This contradicts the crate's own statement of where member accounts come from and the crate's own pattern for foreign-service resources: every other resource this service reports is PROJECTED from the owning service's store at read time (EC2 instances/volumes, ECS services, RDS databases, Lambda functions, the S3 destination bucket), each with a declared dependency in Cargo.toml. The member-account list is declared to be AWS Organizations' own record — and the repo holds that emulator (`services/service-com-amazonaws-organizations-awsorganizationsv20161128/Cargo.toml`) — but this crate neither depends on it nor reads it anywhere, so the store it says that service fills is filled by nobody.

## Evidence

The declared source of truth, state.rs:19-23:
```
//! The ORGANIZATION's member accounts live here
//! too ([`OrganizationMemberStore`]): AWS Organizations records which accounts an
//! organization holds, so no operation of this API creates one, while an
//! `UpdateEnrollmentStatus` call that includes them writes their enrollment — which
//! `GetEnrollmentStatusesForOrganization` reports and `GetEnrollmentStatus` counts over.
```
The store is only ever created empty — services/.../src/state.rs:3952:
```
            organization_members: OrganizationMemberStore::default(),
```
and `insert` is reached from no production code. `grep -n 'organization_members' src/` yields exactly: state.rs:3903 (field), 3952 (default), 4279 (`!self.organization_members.is_empty()`), 4301, 4349, 4372, 4382 (reads) and ops/update_enrollment_status.rs:249 (`enroll_all`). Every `insert(MemberAccountEnrollment...)` call site is under `tests/` (tests/all/harness.rs:1054, tests/all/organization_enrollment_statuses.rs:68, tests/all/shared_paging_rules.rs:1322-1323, tests/all/cross_account_resource_arns.rs:561-562).

The gate, state.rs:4278-4280:
```
    pub fn manages_an_organization(&self) -> bool {
        !self.organization_members.is_empty()
    }
```
and the unconditional refusal it produces, ops/get_enrollment_statuses_for_organization.rs:247-249:
```
        if !guard.manages_an_organization() {
            return Err(not_a_management_account());
        }
```
(same gate at ops/update_enrollment_status.rs:219, state.rs:4315-4321 `include_member_accounts_rejection`, state.rs:4339-4344 `organization_scope_rejection`, state.rs:4300-4302 `answers_for_account`).

The in-crate pattern this surface departs from — state.rs:3880-3890:
```
// Compute Optimizer analyses the workload it OBSERVES on an instance, so no operation of
// this API creates an instance or an analysis of one — and an instance is a resource the
// account owns in ANOTHER service, so none is seeded here either: the instances a read
// reports are projected from the Amazon EC2 inventory that holds them and the utilization
// published for them when the read asks for them (`ec2_inventory::analysed_instances`),
// exactly as the volume, database, function and Amazon ECS service analyses are.
```
with the six declared foreign-store dependencies at Cargo.toml:28-53 (ECS, RDS, CloudWatch, Lambda, CloudWatch Logs, S3, EC2) — and no AWS Organizations dependency, although `services/service-com-amazonaws-organizations-awsorganizationsv20161128/Cargo.toml` exists in this repo.

Test coverage: tests/all/organization_enrollment_statuses.rs reaches 200 responses only because it writes members itself — its own header, lines 9-11: "WHICH accounts an organization holds is recorded by AWS Organizations, and no operation of THIS API creates one, so the fixtures below record member accounts into the store the way that service would". No test covers the wire-only path, and none states a reason for the store staying empty for a real client.

## Steps to Reproduce

1. Start the emulator and (optionally) create an AWS Organizations organization with member accounts through the AWS Organizations emulator in the same process.
2. Call `UpdateEnrollmentStatus` with `status=Active`.
3. Call `GetEnrollmentStatusesForOrganization` with no filters: expected one row per member account of the organization; actual 400 InvalidParameterValueException "You can't get enrollment statuses for member accounts of an organization. ..." — `manages_an_organization()` is false because `organization_members` is empty and nothing ever inserts into it.
4. Call `UpdateEnrollmentStatus` with `status=Active, includeMemberAccounts=true`: always 400 InvalidParameterValueException, so `enroll_all` never runs.
5. Call `ExportEC2InstanceRecommendations` with `includeMemberAccounts=true`, and `PutRecommendationPreferences` with `scope={name:Organization,value:ALL_ACCOUNTS}`: both always 400 by the same gate.
6. Call `GetEnrollmentStatus`: `memberAccountsEnrolled` is false and `numberOfMemberAccountsOptedIn` is 0 whatever the Organizations emulator holds.
