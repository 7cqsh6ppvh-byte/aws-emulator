Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 9c3205a4b5e7c61bb8459eba284af287efd1c5ac

# DeletePolicy removes the resource policy of a soft-deleted CA that PutPolicy, TagCertificateAuthority and UntagCertificateAuthority all refuse to write to

_Filed: 2026-12-05T10:03:22Z_
_Operation: DeletePolicy | Class: validation_

> _Note: this issue was identified against the code base at commit `9c3205a4b5e7c61bb8459eba284af287efd1c5ac`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Three sibling handlers of this crate implement one rule: while a private CA is in DELETED (soft-deleted, waiting out its restoration window), nothing it holds is writable, and the attempt answers the modelled `InvalidStateException` with `crate::state::DELETED_INVALID_STATE_MESSAGE`. `PutPolicy` states that rule FOR THE POLICY explicitly, naming the tag set as its precedent. `DeletePolicy` — which models the same `InvalidStateException`, acts on the same member of the same record, and is the other half of the same policy pair — skips the check entirely and unconditionally executes `record.resource_policy.take()`.

The result is an asymmetry that loses state the caller cannot put back: during the restoration window a caller may DELETE the CA's resource policy (the cross-account share) but may not re-attach it, because `PutPolicy` on the same CA in the same window is refused. A `RestoreCertificateAuthority` then brings the CA back without the policy it carried when it was deleted. Every other write pair in the crate is symmetric — Tag/Untag both gate on `is_deleted()`, and CreateCertificateAuthorityAssociation/DeleteCertificateAuthorityAssociation both gate on it — so the policy pair is the only one where one side enforces the rule and the other breaks it.

## Evidence

The rule, stated by the sibling that writes the same field — `services/service-com-amazonaws-acmpca-acmprivateca/src/ops/put_policy.rs:228-241`:

```
        // A deleted CA is waiting to be restored or permanently deleted: what it holds is
        // not writable in that status, which is what the modelled `InvalidStateException`
        // answers, as it does for the CA's tag set (`TagCertificateAuthority`). There is
        // no gate on the statuses before that: ...
        if record.is_deleted() {
            return Err(PutPolicyErrorModeled::InvalidStateException(
                InvalidStateException {
                    message: Some(crate::state::DELETED_INVALID_STATE_MESSAGE.to_string()),
                },
            )
            .into());
        }
```

The same check in the tag pair — `src/ops/tag_certificate_authority.rs:229-239` ("A deleted CA is waiting to be restored or permanently deleted: its tag set is not writable in that status, which is what the modelled `InvalidStateException` answers.") and `src/ops/untag_certificate_authority.rs:220-230` (same comment, same refusal).

The side that breaks it — `src/ops/delete_policy.rs:221-231`, which resolves the record and writes with no status gate at all:

```
        let Some(record) = state.certificate_authority_mut(&arn, ::std::time::SystemTime::now())
        else {
            return Err(ca_not_found());
        };
        ...
        record.resource_policy.take();
```

DeletePolicy models the very error the siblings answer with (`OPERATIONS.md:91`: "**Errors:** ... `InvalidStateException (HTTP 400)` ..."), so no error shape is missing.

Test coverage: `tests/all/certificate_authority_tags.rs:733` (`a_deleted_ca_refuses_a_tag_write`, "been DELETED is the one status that refuses the write") pins the rule for the tag pair. The DeletePolicy tests cover only CREATING and PENDING_CERTIFICATE — `tests/all/resource_policy.rs:617-666` (`a_ca_without_its_certificate_resolves_for_the_policy_operations`, rows `("CREATING CA", ...)` and `("PENDING_CERTIFICATE CA", ...)`) — so no existing test pins DeletePolicy's behaviour against a DELETED CA.

## Steps to Reproduce

1. CreateCertificateAuthority, wait for it to settle, GetCertificateAuthorityCsr / IssueCertificate under the root template / ImportCertificateAuthorityCertificate so the CA is ACTIVE
2. PutPolicy on the CA with a valid resource-based policy; GetPolicy returns it
3. UpdateCertificateAuthority with Status=DISABLED, then DeleteCertificateAuthority with PermanentDeletionTimeInDays=30 — the CA is now DELETED inside its restoration window
4. Call PutPolicy on the same ARN: refused with InvalidStateException / DELETED_INVALID_STATE_MESSAGE (put_policy.rs:234)
5. Call DeletePolicy on the same ARN: answers 200 and the policy is gone (delete_policy.rs:231)
6. RestoreCertificateAuthority, then GetPolicy: ResourceNotFoundException — the policy the CA carried when it was deleted was removed in a window in which no write was supposed to be accepted
