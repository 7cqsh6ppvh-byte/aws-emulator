Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 188f6c136b080662f6e68f2ad9dec373f95eaef7

# CreatePermission grants a permission on a soft-deleted CA, breaking the rule is_deleted's own doc states and every sibling write applies

_Filed: 2026-12-05T01:39:19Z_
_Operation: CreatePermission | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `188f6c136b080662f6e68f2ad9dec373f95eaef7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::CertificateAuthorityRecord::is_deleted` documents the crate-wide rule it exists for: a CA that has been deleted and not restored is one where "a write to what it holds is refused with the modelled `InvalidStateException`". `TagCertificateAuthority`, `UntagCertificateAuthority`, `PutPolicy`, `CreateCertificateAuthorityAssociation` and `DeleteCertificateAuthorityAssociation` all apply that gate before writing.

`CreatePermission` writes to what the CA holds — it pushes a `PermissionRecord` onto `record.permissions` — and never calls `is_deleted()`. So a grant is created on a CA that is in `DELETED` inside its restoration window, answered 200, and immediately observable through `ListPermissions`. The operation models `InvalidStateException` (OPERATIONS.md:66) and uses it for nothing.

The handler's comment asserts the opposite of the state module's rule ("every status a CA of this emulator reaches accepts one"), which is the inconsistency: the two sides of this crate state contradictory rules about writes to a deleted CA, and the gate the siblings implement is the one the state module documents. The write also survives the deletion in a way the caller cannot undo symmetrically: `DeletePermission` takes the same ungated path, so a grant made on a deleted CA can be revoked there while `PutPolicy`/`TagCertificateAuthority` on the same CA are refused.

## Evidence

The rule, stated by the helper the siblings call — `services/service-com-amazonaws-acmpca-acmprivateca/src/state.rs:1366-1370`:
```
    /// Whether this CA has been deleted and not restored, so a write to what it holds is
    /// refused with the modelled `InvalidStateException`.
    pub fn is_deleted(&self) -> bool {
        self.status == STATUS_DELETED
    }
```
A sibling write applying it — `src/ops/tag_certificate_authority.rs:229-239`:
```
        // A deleted CA is waiting to be restored or permanently deleted: its tag set is
        // not writable in that status, which is what the modelled `InvalidStateException`
        // answers.
        if record.is_deleted() {
            return Err(TagCertificateAuthorityErrorModeled::InvalidStateException(
                InvalidStateException {
                    message: Some(crate::state::DELETED_INVALID_STATE_MESSAGE.to_string()),
```
`CreatePermission`, writing with no status gate and asserting the contrary rule — `src/ops/create_permission.rs:242-250` and `:283-290`:
```
        // ... A grant is about who may call the CA's issuance actions
        // rather than about the CA's own certificate, so every status a CA of this
        // emulator reaches accepts one; the modelled `InvalidStateException` is reserved
        // for a CA that is no longer there to grant on.
        let Some(record) = state.certificate_authority_mut(&arn, now) else {
            return Err(not_found(crate::state::CA_NOT_FOUND_MESSAGE.to_string()));
        };
```
```
        record.permissions.push(crate::state::PermissionRecord {
            principal: input.principal,
            source_account,
            actions: input.actions,
            created_at: now,
        });

        Ok(CreatePermissionOutput)
```
The same omission in the revocation — `src/ops/delete_permission.rs:210-234` resolves the CA with `certificate_authority_mut` and goes straight to `record.permissions.retain(...)`.
The error it declares and never uses — `OPERATIONS.md:66`: "**Errors:** `InvalidArnException (HTTP 400)`, `InvalidRequestException (HTTP 400)`, `InvalidStateException (HTTP 400)`, ...".
Test coverage: the suite's enumeration of the gated writes lists only three operations and omits the permission operations — `tests/all/refusal_message_text.rs:133-139`:
```
    // The mutations that write to what a CA holds and so are gated on its not being
    // deleted (`is_deleted` in `src/ops/`).
    let mutations = [
        "TagCertificateAuthority",
        "UntagCertificateAuthority",
        "PutPolicy",
    ];
```
and `tests/all/permissions.rs` never calls either permission operation against a DELETED CA (no match for `DELETED` in the file), so nothing pins the current behaviour.

## Steps to Reproduce

1. CreateCertificateAuthority; poll DescribeCertificateAuthority until Status=PENDING_CERTIFICATE
2. DeleteCertificateAuthority (opens the restoration window; DescribeCertificateAuthority reports Status=DELETED)
3. TagCertificateAuthority on the same CA -> InvalidStateException with "The certificate authority is in the DELETED state and must be restored to complete this action."
4. CreatePermission on the same CA with Principal=acm.amazonaws.com and Actions=[IssueCertificate, GetCertificate, ListPermissions] -> 200 empty success
5. ListPermissions on the same CA -> the grant created on the deleted CA is reported
6. DeletePermission on the same CA -> 200, so the deleted CA's permission set is freely writable while its tag set and its policy are not
