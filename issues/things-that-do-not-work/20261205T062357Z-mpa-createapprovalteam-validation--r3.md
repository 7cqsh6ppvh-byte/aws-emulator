Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: d6cf9141118f12b650e1dbf461947a0eb9941ac4

# An approver's PrimaryIdentitySourceArn is screened only for the ARN KIND, so a team is stored carrying a reference no identity source can ever exist under — the state the screen's own doc says it prevents

_Filed: 2026-12-05T06:23:57Z_
_Operation: CreateApprovalTeam | Class: validation_

> _Note: this issue was identified against the code base at commit `d6cf9141118f12b650e1dbf461947a0eb9941ac4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Both write paths that take an `Approvers` list screen `PrimaryIdentitySourceArn` through `crate::state::malformed_approver_identity_source`, which applies `is_identity_source_arn` — the ARN-kind grammar ALONE, documented as having "no claim about the form of its resource id". The crate's own predicate for "this value ADDRESSES an identity source of this service" is `addresses_identity_source` (= kind grammar AND `is_identity_source_id`), and that is the helper the two handlers ADDRESSED BY an identity source's ARN apply (`GetIdentitySource`, `DeleteIdentitySource`, via `screen_identity_source_arn`).

So `arn:aws:mpa:us-east-1:<caller account>:identity-source/bogus` is accepted as the identity source an approver authenticates through and stored on the team, although:

* `is_identity_source_id`'s own doc says such a value "is not an id this service could ever have issued" and that an otherwise well-formed identity-source ARN carrying one "addresses no identity source";
* the very same ARN, handed to `GetIdentitySource` or `DeleteIdentitySource`, is refused 400 `ValidationException` "Invalid IdentitySourceArn." — so `GetApprovalTeam` and `GetSession` publish an approver whose identity source the identity-source reads say is not an identity-source ARN at all;
* `team_arn_using_identity_source` can never match it, which is exactly the outcome `malformed_approver_identity_source`'s doc states the refusal exists to prevent.

The defect is the missing id-namespace half of a screen the crate already implements and already applies elsewhere, not a new rule: the fix is to screen the member with the existing `addresses_identity_source` instead of the bare kind grammar. (Note: this is a different gap from the fixed CreateApprovalTeam validation issues, which covered `Policies` resolution against the catalog and the reserved `aws:` tag namespace.)

## Evidence

The screen, and what its own doc claims it achieves — src/state.rs:4209-4234:
```
/// The refusal an `Approvers` list earns when an approver's `PrimaryIdentitySourceArn` is
/// not the ARN of an identity source ([`is_identity_source_arn`]) ...
/// a value that is not an ARN this service could have minted for an identity source
/// addresses no identity source at all, and the store would otherwise keep — and later
/// report, from `GetApprovalTeam` and `GetSession` — an identity source reference that
/// resolves to nothing and that
/// [`ComAmazonawsMpaAwsfluffycoreserviceState::team_arn_using_identity_source`] can never
/// match.
pub fn malformed_approver_identity_source<'a, I>(source_arns: I) -> Option<ValidationException>
...
        .any(|arn| !is_identity_source_arn(arn))
```
What `is_identity_source_arn` actually decides — src/state.rs:2582-2595:
```
/// Whether `arn` is an ARN of this service's identity-source resource
/// ([`is_service_resource_arn`] for [`IDENTITY_SOURCE_RESOURCE`]) — the GRAMMAR an
/// `IdentitySourceArn` takes, with no claim about the form of its resource id.
```
The crate's own statement that such a value addresses nothing — src/state.rs:2597-2610:
```
/// An identity-source id is MINTED BY THIS SERVICE (nothing in any request names one), so
/// a value outside this form is not an id this service could ever have issued: an
/// otherwise well-formed identity-source ARN carrying one (a bare UUID, a word, a dotted
/// name) addresses no identity source and is refused as malformed rather than looked up.
pub fn is_identity_source_id(id: &str) -> bool {
    id.strip_prefix(IDENTITY_SOURCE_ID_PREFIX).is_some_and(...)
```
The existing helper the sibling handlers apply — src/state.rs:2612-2625 and src/state.rs:2664-2677:
```
pub fn addresses_identity_source(arn: &str) -> bool {
    is_identity_source_arn(arn) && arn_resource_id(arn).is_some_and(is_identity_source_id)
}
...
pub fn screen_identity_source_arn(action: &str, arn: &str) -> Result<(), IdentitySourceArnRefusal> {
    if !is_identity_source_arn(arn) { ... Invalid ... }
    authorize_resource_arn(action, arn)...;
    if !addresses_identity_source(arn) { ... Invalid ... }
```
applied at src/ops/get_identity_source.rs:222 and src/ops/delete_identity_source.rs:253.
The handler's own claim about what it stores — src/ops/create_approval_team.rs:33-37:
```
//! * An approver whose `PrimaryIdentitySourceArn` is not an identity source's ARN
//!   ([`crate::state::malformed_approver_identity_source`]) earns the malformed-ARN
//!   refusal ... and no team is ever stored carrying an approver whose
//!   identity source reference addresses nothing.
```
and the call site, src/ops/create_approval_team.rs:296-303 (the same screen in src/ops/update_approval_team.rs:266-274). Note the contrast inside the SAME handler: the other reference kind is resolved against the store and refused when it resolves to nothing — src/ops/create_approval_team.rs:429-433 `state.unattachable_policy_reference(...)`.
Test coverage today: tests/all/approver_identity_source_arn.rs and tests/all/identity_source_id_form.rs pin the two screens separately; no test asserts that an approver reference must be an ARN this service could have minted.

## Steps to Reproduce

1. CreateApprovalTeam with an approver whose `PrimaryIdentitySourceArn` is `arn:aws:mpa:us-east-1:<caller account>:identity-source/bogus` (ARN kind valid, resource id outside the `ids-<digits>` namespace this service mints).
2. Observe 200: the team is stored and `GetApprovalTeam` reports that value as the approver's `PrimaryIdentitySourceArn`.
3. Call GetIdentitySource with the very same ARN: 400 `ValidationException` "Invalid IdentitySourceArn." — the stored reference addresses no identity source, the state `malformed_approver_identity_source`'s doc (state.rs:4216-4221) says the screen prevents.
4. Compare src/state.rs:4232 (`!is_identity_source_arn(arn)`) with src/state.rs:2623-2625 (`addresses_identity_source`), the predicate the two identity-source-addressed handlers apply.
