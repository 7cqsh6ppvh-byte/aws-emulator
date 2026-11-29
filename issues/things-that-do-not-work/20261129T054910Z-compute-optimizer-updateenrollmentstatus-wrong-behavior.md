Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: db42f3a031ccadcda00facca864bbbbde911a00e

# A second call with includeMemberAccounts=false records member accounts as not enrolled while every member account stays enrolled and keeps being counted

_Filed: 2026-11-29T05:49:10Z_
_Operation: UpdateEnrollmentStatus | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `db42f3a031ccadcda00facca864bbbbde911a00e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`UpdateEnrollmentStatus` stores `includeMemberAccounts` verbatim as the account's `memberAccountsEnrolled` flag, but only ACTS on it when it is true: `guard.organization_members.enroll_all(..)` is called under `if input.include_member_accounts`, and the handler's own comment says "a call that does not leaves their enrollment exactly as it was".

So for a management account the two facts drift apart. After `{"status":"Active","includeMemberAccounts":true}` every member account is enrolled Active. A following `{"status":"Active","includeMemberAccounts":false}` overwrites `member_accounts_enrolled` with false and leaves every member record Active. `GetEnrollmentStatus` then answers ONE body that contradicts itself — `memberAccountsEnrolled: false` beside `numberOfMemberAccountsOptedIn: N` with N > 0 — and `GetEnrollmentStatusesForOrganization` still reports every member account as Active. The flag is not an echo of the last request: the model documents it as a statement about the members ("Confirms the enrollment status of member accounts of the organization"), and the sibling member of the very same output IS derived from the member records, with the reader's comment claiming the two cannot disagree.

## Evidence

Model (smithy_query query="doc" shape="GetEnrollmentStatusResponse" member="memberAccountsEnrolled"): "Confirms the enrollment status of member accounts of the organization, if the account is a management account of an organization." — a statement about the member accounts, not about what the last request carried. The sibling member (same shape, member="numberOfMemberAccountsOptedIn"): "The count of organization member accounts that are opted in to the service, if your account is an organization management account."

The write echoes the request flag while acting on it only when true — services/service-com-amazonaws-computeoptimizer-computeoptimizerservice/src/ops/update_enrollment_status.rs:231-247:
```
        let enrollment = &mut guard.enrollment;
        enrollment.status = input.status.clone();
        enrollment.member_accounts_enrolled = input.include_member_accounts;
...
        // `includeMemberAccounts` "Indicates whether to enroll member accounts of the
        // organization", so a call that includes them writes this status to every member
        // account the organization holds as well; a call that does not leaves their
        // enrollment exactly as it was.
        if input.include_member_accounts {
            guard.organization_members.enroll_all(&status, now);
        }
```
The reader publishes both in one body, and its comment states they cannot disagree — src/ops/get_enrollment_status.rs:179-192:
```
        // "The count of organization member accounts that are opted in to the service":
        // counted over the member accounts themselves, so this count and the rows
        // `GetEnrollmentStatusesForOrganization` reports cannot disagree.
        let number_of_member_accounts_opted_in = guard.member_accounts_opted_in(now);
...
            member_accounts_enrolled: enrollment.member_accounts_enrolled,
```
The member records are untouched by the second call, so they stay Active and keep being counted — src/state.rs:470-472 and :4125-4131:
```
    pub fn is_opted_in_at(&self, now: f64) -> bool {
        self.status_at(now) == STATUS_ACTIVE
    }
```
```
    pub fn member_accounts_opted_in(&self, now: f64) -> i32 {
        let opted_in = self
            .organization_members
            .iter_in_order()
            .filter(|member| member.is_opted_in_at(now))
```
Test coverage: tests/all/include_member_accounts.rs pins only the single-call cases — :260-265 ("a call that asks for no member accounts records none as enrolled") and :306-309 ("an honoured call records the member accounts as enrolled") — and tests/all/enrollment_and_preferences.rs:113-114 only pins the read-back of one write. No test exercises an includeMemberAccounts=true call followed by an includeMemberAccounts=false one, so nothing pins the contradictory body.

## Steps to Reproduce

1. Start the emulator and record an organization with at least one member account, so `manages_an_organization()` is true.
2. Call UpdateEnrollmentStatus with {"status":"Active","includeMemberAccounts":true}.
3. Wait past MEMBER_ENROLLMENT_DELAY and call GetEnrollmentStatusesForOrganization: every member account reports Active. GetEnrollmentStatus reports memberAccountsEnrolled=true and numberOfMemberAccountsOptedIn=N.
4. Call UpdateEnrollmentStatus again with {"status":"Active","includeMemberAccounts":false}.
5. Call GetEnrollmentStatus: the same body now reports memberAccountsEnrolled=false and numberOfMemberAccountsOptedIn=N (N>0) — the response simultaneously confirms the member accounts are not enrolled and counts N of them as opted in.
6. Call GetEnrollmentStatusesForOrganization: every member account is still Active, so the flag contradicts the rows too.
