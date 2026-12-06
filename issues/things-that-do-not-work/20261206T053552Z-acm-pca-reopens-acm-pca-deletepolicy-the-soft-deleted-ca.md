Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: acm-pca.delete-policy-after-ca-deleted-invalid-state acm-pca.delete-policy-wrong-ca-state-fails
Issue-Shape-Id: com.amazonaws.acmpca#ACMPrivateCA
Issue-Key: acm-pca|DeletePolicy|InvalidStateException
Issue-Commit: c140204b476c48ce14e025c71a4389ac273b1973

# REOPENS acm-pca DeletePolicy: the soft-deleted-CA gate refuses DeletePolicy with InvalidStateException where AWS succeeds

> _Note: this issue was identified against the code base at commit `c140204b476c48ce14e025c71a4389ac273b1973`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DeletePolicy

## Description
REOPENS 20261204T221819Z-acm-pca-deletepolicy-wrong-behavior.md: its fix left the call refused.

Cause 1 of 1: DeletePolicy is refused on a private CA that is in the DELETED (soft-deleted, inside its restoration window) status. Failing checks: acm-pca.delete-policy-after-ca-deleted-invalid-state, acm-pca.delete-policy-wrong-ca-state-fails.

AWS: DeletePolicy does not gate on the certificate authority's lifecycle status. Smithy (services/service-com-amazonaws-acmpca-acmprivateca/smithy-model): DeletePolicy input is ResourceArn only (@required, @length 5-200, the acm-pca ARN @pattern); its documentation states the operation's only non-existence rule as "If there is no policy attached to the private CA, this action will return successful", and says nothing about the CA's status. InvalidStateException is modelled on DeletePolicy (httpError 400) but the recordings never exercise it for a soft-deleted CA: the recorded behavior is that DeletePolicy against a CA in PENDING_CERTIFICATE, in DELETED (restorable) and in ACTIVE all answer HTTP 200 with an empty body, that GetPolicy afterwards answers 400 ResourceNotFoundException with the message "Could not find policy for specified resource.", that a second DeletePolicy on a CA with no policy is again a 200 no-op, and that RestoreCertificateAuthority then returns the CA to its pre-delete status (DISABLED) with the policy genuinely gone. Only an ARN naming no CA at all is refused there: 400 ResourceNotFoundException "Could not find specified CA". The error-class messages here are fixed text with no variable parts; the ARN in the request selects which CA is resolved, it is not part of any message.

Emulator: DeletePolicy resolves the CA, then refuses whenever the record is soft-deleted, answering 400 InvalidStateException with the message "The certificate authority is in the DELETED state and must be restored to complete this action." Both checks die on exactly that call: botocore.errorfactory.InvalidStateException: An error occurred (InvalidStateException) when calling the DeletePolicy operation: The certificate authority is in the DELETED state and must be restored to complete this action. The gate is unconditional on status, so neither the restorable-window no-op nor the subsequent GetPolicy/RestoreCertificateAuthority sequence is reachable.

Why: a client that detaches a cross-account share while a CA sits in its restoration window — the documented clean-up order, since the policy keeps granting access until it is removed — gets a hard 400 instead of the documented success. Code written against AWS treats InvalidStateException as "wait and retry after restoring", so the caller either loops forever on a CA it intends to leave deleted, or aborts a teardown mid-way. It also makes a documented idempotent delete non-idempotent as a function of unrelated lifecycle state, and it hides the real refusal the operation does have (ResourceNotFoundException "Could not find specified CA" for an ARN naming no CA), which the second check can never reach.

Fix: the DeletePolicy handler's state-gating in services/service-com-amazonaws-acmpca-acmprivateca/src/ops/delete_policy.rs — the is_deleted() refusal added by the earlier "fix" must not gate this operation; DeletePolicy must remain a delete-if-exists write on the resolved CA record whatever its status, with ResourceNotFoundException reserved for an ARN that resolves to no CA. Note that the still-open issue 20261205T100322Z-acm-pca-deletepolicy-validation.md argues the opposite direction (symmetry with PutPolicy/Tag/Untag); the recordings contradict it for DeletePolicy, so that issue must not be closed by re-adding this gate. Whether PutPolicy's own gate matches AWS is not in scope here — only DeletePolicy is exercised by these checks.

Traces: acm-pca.delete-policy-after-ca-deleted-invalid-state (PutPolicy on an ACTIVE CA, disable, delete, then DeletePolicy -> expected 200, got InvalidStateException), acm-pca.delete-policy-wrong-ca-state-fails (PutPolicy/GetPolicy/DeletePolicy on a PENDING_CERTIFICATE CA pass, then DeletePolicy after DeleteCertificateAuthority -> expected 200, got InvalidStateException).

## Evidence
Replayed failures (both [error], acm-pca):

  acm-pca.delete-policy-after-ca-deleted-invalid-state
  acm-pca.delete-policy-wrong-ca-state-fails

Both end at the same call:
  botocore.errorfactory.InvalidStateException: An error occurred (InvalidStateException) when calling the DeletePolicy operation: The certificate authority is in the DELETED state and must be restored to complete this action.

Expected (recorded AWS behavior, per the checks' own assertions):
  - DeletePolicy on a CA in DELETED (restorable) -> HTTP 200, empty body
  - GetPolicy afterwards -> HTTP 400 ResourceNotFoundException, message "Could not find policy for specified resource."
  - RestoreCertificateAuthority -> CA returns to DISABLED; GetPolicy still ResourceNotFoundException "Could not find policy for specified resource."
  - a second DeletePolicy on the policy-less CA -> HTTP 200 (no-op)
  - DeletePolicy on a well-formed ARN naming no CA -> HTTP 400 ResourceNotFoundException, message "Could not find specified CA"

Actual:
  - DeletePolicy on a CA in DELETED -> HTTP 400 InvalidStateException, message "The certificate authority is in the DELETED state and must be restored to complete this action."

Emulator source of the refusal — services/service-com-amazonaws-acmpca-acmprivateca/src/ops/delete_policy.rs:240-247:
        if record.is_deleted() {
            return Err(DeletePolicyErrorModeled::InvalidStateException(
                InvalidStateException {
                    message: Some(crate::state::DELETED_INVALID_STATE_MESSAGE.to_string()),
                },
            )
            .into());
        }
The delete itself (record.resource_policy.take(), delete_policy.rs:254) is correct and unreachable for a soft-deleted CA.

Smithy citation: DeletePolicy input {ResourceArn @required}; errors include InvalidStateException (400) and ResourceNotFoundException (400); operation doc: "Deletes the resource-based policy attached to a private CA... If there is no policy attached to the private CA, this action will return successful." — no CA-status precondition is documented.

## Steps to Reproduce
1. CreateCertificateAuthority (ROOT, RSA_2048/SHA256WITHRSA) and wait for PENDING_CERTIFICATE.
2. PutPolicy on the CA ARN with a valid resource policy; GetPolicy echoes it; DeletePolicy -> 200; GetPolicy -> 400 ResourceNotFoundException "Could not find policy for specified resource." (this part passes).
3. DeleteCertificateAuthority with PermanentDeletionTimeInDays=7 and poll DescribeCertificateAuthority until Status=DELETED.
4. Call DeletePolicy on the same CA ARN.
   Expected: HTTP 200, empty body (delete-if-exists, no status gate).
   Actual: HTTP 400 InvalidStateException "The certificate authority is in the DELETED state and must be restored to complete this action."
5. Variant covering the other check: activate the CA (GetCertificateAuthorityCsr / IssueCertificate with arn:aws:acm-pca:::template/RootCACertificate/V1 / ImportCertificateAuthorityCertificate) so it is ACTIVE, PutPolicy, UpdateCertificateAuthority Status=DISABLED, DeleteCertificateAuthority, wait for DELETED, then DeletePolicy -> same 400 instead of 200; RestoreCertificateAuthority + GetPolicy can never be observed.
6. Also blocked by the same gate: DeletePolicy on a well-formed acm-pca certificate-authority ARN that names no CA should answer 400 ResourceNotFoundException "Could not find specified CA".
