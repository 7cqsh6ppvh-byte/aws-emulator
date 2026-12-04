Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: d1ac9ac18235b57d7473e41eff07f377bd0e10b1

# The 402 quota refusal reports resourceId of the account but resourceType of the email contact, so its two @required identity members describe different resources

_Filed: 2026-12-04T09:39:12Z_
_Operation: CreateEmailContact | Class: error-response_

> _Note: this issue was identified against the code base at commit `d1ac9ac18235b57d7473e41eff07f377bd0e10b1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`CreateEmailContact` is the only operation that can answer the modelled `ServiceQuotaExceededException` (HTTP 402). The model documents its two identity members as two halves of ONE identity: `resourceId` is "The ID of the resource that exceeds the service quota" and `resourceType` is "The type of the resource that exceeds the service quota" — the same resource in both sentences.

The builder in `crate::state` fills them from two different resources: `resourceId` is the ACCOUNT id, and `resourceType` is `CONTACT_RESOURCE_TYPE` (`"emailcontact"`), the type of the contact. The comment immediately above the builder states the rule the crate holds itself to — "Every member the model marks `@required` carries the identity its documentation names" — and then reasons explicitly that the resource that exceeds the quota is the ACCOUNT, "rather than a contact that does not exist". Under that very rule the sibling member has to report the type of the resource `resourceId` names; instead it reports the type of the resource the same comment says does not exist. The wire body therefore pairs the id of one resource with the type of another, so a client that reads `resourceType` to interpret `resourceId` is told the account id is an `emailcontact`.

This is distinct from the already-fixed `CreateEmailContact` 402 issue, which was about the ceiling, `quotaCode` and an EMPTY `resourceId`; `resourceType` was never examined against the `resourceId` the fix introduced.

## Evidence

Smithy (`smithy_query(query="shape",shape="ServiceQuotaExceededException")`):
  `resourceId` — "<p>The ID of the resource that exceeds the service quota.</p>"
  `resourceType` — "<p>The type of the resource that exceeds the service quota.</p>"
(both `@required`; the shape itself is documented "Request would cause a service quota to be exceeded").

Crate's own stated rule, services/.../src/state.rs:465-469 (doc of `email_contacts_quota_exceeded`):
  "Every member the model marks `@required` carries the identity its documentation names. The quota counts the email contacts of ONE account and the refused create stored nothing, so `resourceId` — \"the ID of the resource that exceeds the service quota\" — names the account whose holding exceeds it rather than a contact that does not exist"

The code under that comment, services/.../src/state.rs:479-480:
  `resource_id: ::engine::emulator_account_id().to_string(),`
  `resource_type: CONTACT_RESOURCE_TYPE.to_string(),`
with services/.../src/state.rs:48-50:
  "/// The resource type this service's error shapes report in `resourceType`: the
   /// resource word of the modelled `EmailContactArn` pattern.
   pub const CONTACT_RESOURCE_TYPE: &str = \"emailcontact\";"

Call site: services/.../src/ops/create_email_contact.rs:201-206 — `if held >= crate::state::MAX_EMAIL_CONTACTS { return Err(...ServiceQuotaExceededException(crate::state::email_contacts_quota_exceeded(held))...) }`.

Test coverage pinning the current pair, services/.../tests/all/email_contact_quota_refusal.rs:11-16 (module doc) — "with every `@required` member carrying the identity its documentation names, `resourceId` the account whose holding exceeds the quota" — and lines 41-43 / 102-112:
  `const PUBLISHED_RESOURCE_TYPE: &str = "emailcontact";`
  `assert_eq!(resource_id, ACCOUNT, "...resourceId must name the account the quota counts for...")`
  `assert_eq!(resource_type, PUBLISHED_RESOURCE_TYPE, ...)`
The stated reason of that test is the same rule quoted above, and the modelled sentence for `resourceType` contradicts it for that member: the type it asserts is not the type of the resource `resourceId` names.

## Steps to Reproduce

1. Start the emulator and call CreateEmailContact with distinct name/emailAddress pairs until the account holds the published per-account email-contact quota (crate::state::MAX_EMAIL_CONTACTS).
2. Call CreateEmailContact once more; the refusal is HTTP 402 ServiceQuotaExceededException.
3. Inspect the body: `resourceId` is the emulator account id (12 digits) while `resourceType` is "emailcontact".
4. Compare against the model: both members are documented as describing "the resource that exceeds the service quota" — one resource — so the body names the id of the account and the type of a contact.
