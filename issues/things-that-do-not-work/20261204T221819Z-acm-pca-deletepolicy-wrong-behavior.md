Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 20faff6bd10257e194266500839414d91e710e4b

# DeletePolicy writes to a soft-deleted CA, which every sibling write of this crate refuses with InvalidStateException

_Filed: 2026-12-04T22:18:19Z_
_Operation: DeletePolicy | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `20faff6bd10257e194266500839414d91e710e4b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every other operation of this crate that WRITES to what a private CA holds gates on `record.is_deleted()` and answers the modelled `InvalidStateException` with `crate::state::DELETED_INVALID_STATE_MESSAGE`: `PutPolicy`, `TagCertificateAuthority`, `UntagCertificateAuthority`, `CreateCertificateAuthorityAssociation` and even the delete-if-exists `DeleteCertificateAuthorityAssociation`. `DeletePolicy` — which also writes to the CA record (`record.resource_policy.take()`) and also models `InvalidStateException` — has no such gate, so it silently removes the resource-based policy of a CA that is in `DELETED` inside its restoration window and answers success.

The two sides contradict each other directly: `PutPolicy`'s own comment states the rule as a fact about the CA's status ("what it holds is not writable in that status"), and `PutPolicy` therefore cannot put the policy back while the CA is deleted — yet `DeletePolicy` has already taken it away. `RestoreCertificateAuthority` then restores a CA whose policy was destroyed while it was not writable, which is observable state loss that no documented transition made due.

Being delete-if-exists is not the distinguishing property either: `DeleteCertificateAuthorityAssociation` is documented idempotent ("removing an association that does not exist succeeds") and still refuses on a deleted CA before it retains.

## Evidence

The gate the siblings apply — `services/service-com-amazonaws-acmpca-acmprivateca/src/ops/put_policy.rs:228-241`:
```
        // A deleted CA is waiting to be restored or permanently deleted: what it holds is
        // not writable in that status, which is what the modelled `InvalidStateException`
        // answers, as it does for the CA's tag set (`TagCertificateAuthority`). ...
        if record.is_deleted() {
            return Err(PutPolicyErrorModeled::InvalidStateException(
                InvalidStateException {
                    message: Some(crate::state::DELETED_INVALID_STATE_MESSAGE.to_string()),
```
The same gate in the idempotent sibling — `src/ops/delete_certificate_authority_association.rs:196-198`:
```
        if record.is_deleted() {
            return Err(invalid_state(crate::state::DELETED_INVALID_STATE_MESSAGE));
        }
```
And `src/ops/delete_policy.rs:213-231`, which writes with no status gate at all:
```
        // The one thing this operation resolves is the AUTHORITY the ARN names — in
        // whatever lifecycle status it is in, a CA still waiting for its certificate and a
        // soft-deleted one included, because a policy lives on the CA record itself.
        ...
        record.resource_policy.take();

        Ok(DeletePolicyOutput)
```
`DeletePolicy` declares the error it does not use — `OPERATIONS.md:91`: "**Errors:** `ConcurrentModificationException (HTTP 400)`, `InvalidArnException (HTTP 400)`, `InvalidRequestException (HTTP 400)`, `InvalidStateException (HTTP 400)`, ...".

Test coverage: `tests/all/refusal_message_text.rs:133-139` enumerates the gated writes and omits `DeletePolicy`:
```
    // The mutations that write to what a CA holds and so are gated on its not being
    // deleted (`is_deleted` in `src/ops/`).
    let mutations = [
        "TagCertificateAuthority",
        "UntagCertificateAuthority",
        "PutPolicy",
    ];
```
No test in `tests/all/resource_policy*.rs` calls `DeletePolicy` against a `DELETED` CA, so nothing pins the current behaviour.

## Steps to Reproduce

1. CreateCertificateAuthority, wait for it to settle into PENDING_CERTIFICATE
2. PutPolicy on the CA with a valid resource policy; GetPolicy returns it
3. DeleteCertificateAuthority (opens the restoration window; DescribeCertificateAuthority reports Status=DELETED)
4. PutPolicy on the same CA -> InvalidStateException (DELETED_INVALID_STATE_MESSAGE), as the sibling writes do
5. DeletePolicy on the same CA -> 200 empty success, and the policy is gone
6. RestoreCertificateAuthority, then GetPolicy -> ResourceNotFoundException: the policy was destroyed by a write the crate's own rule says the CA could not take
