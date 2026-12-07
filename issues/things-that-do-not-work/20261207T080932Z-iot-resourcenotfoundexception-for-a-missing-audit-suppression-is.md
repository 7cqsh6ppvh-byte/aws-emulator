Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: iot.audit-suppression-lifecycle
Issue-Shape-Id: com.amazonaws.iot#AWSIotService
Issue-Key: iot.audit-suppression-lifecycle|run#21|AssertionError|assert code == ("ResourceNotFoundException", missing), (
Issue-Commit: f3ca6262302a0105639d6a7f22156381316aad66

# iot: ResourceNotFoundException for a missing audit suppression is worded as a generic "Resource checkName=... was not found" instead of AWS's "Audit Suppression with CheckName=... and ResourceIdentifier=... does not exist"

> _Note: this issue was identified against the code base at commit `f3ca6262302a0105639d6a7f22156381316aad66`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeAuditSuppression

## Description
Cause 1 of 1: the Device Defender audit-suppression family reports a not-found suppression with a message of the wrong shape — it names only the check name and drops the resourceIdentifier half of the record's identity, and its fixed text is not AWS's sentence. Failing check ids: iot.audit-suppression-lifecycle.

AWS: DescribeAuditSuppression (Smithy: input checkName (AuditCheckName) required + resourceIdentifier (ResourceIdentifier) required; errors InternalFailureException 500, InvalidRequestException 400, ResourceNotFoundException 404, ThrottlingException 400; http POST /audit/suppressions/describe). A suppression is identified by the PAIR (checkName, resourceIdentifier), so when the account holds no suppression for that pair AWS answers HTTP 404 / ResourceNotFoundException with a message that names BOTH halves of that pair. Recorded behavior: the message's fixed text is `Audit Suppression with CheckName=` … ` and ResourceIdentifier=` … ` does not exist`; its variable parts are the request's checkName and the request's resourceIdentifier rendered as its compact JSON object (e.g. the deviceCertificateId member and its value, taken from the request, not from any one run). UpdateAuditSuppression (Smithy: same required pair, same four modeled errors, http PATCH /audit/suppressions/update) refuses a deleted suppression with the identical code and the identical message.

Emulator: after a successful DeleteAuditSuppression, DescribeAuditSuppression on the same pair does return ResourceNotFoundException, but with the message `Resource checkName=DEVICE_CERTIFICATE_EXPIRING_CHECK was not found` — i.e. the generic single-key wording, with the checkName as the only variable part and the resourceIdentifier never mentioned. The replay compared `('ResourceNotFoundException', 'Resource checkName=DEVICE_CERTIFICATE_EXPIRING_CHECK was not found')` against the expected `('ResourceNotFoundException', 'Audit Suppression with CheckName=DEVICE_CERTIFICATE_EXPIRING_CHECK and ResourceIdentifier={"deviceCertificateId":"<certId>"} does not exist')` and failed. UpdateAuditSuppression on the deleted pair is served from the same shared message helper, so it diverges identically (the check aborts at the describe assertion before reaching it).

Why: a client cannot tell WHICH suppression was missing. Because a suppression's identity is the (checkName, resourceIdentifier) pair, a caller that manages many suppressions under one audit check — the normal case, one per noncompliant device certificate — gets back a message that is the same for every one of them, so error logs and operator-facing surfaces that quote or parse the message cannot attribute the failure to a resource. Any client asserting on, or regex-matching, AWS's documented sentence (its fixed text, or the ResourceIdentifier it embeds) sees a non-match and treats a correctly-classified 404 as an unknown failure.

Fix: the shared not-found message builder for this family — `crate::state::missing_audit_suppression_message`, which today takes only the check name — must take the whole `AuditSuppressionKey` (checkName plus resourceIdentifier) and render AWS's sentence, with the resourceIdentifier serialized as its compact JSON object. Every call site in the audit-suppression family must pass the full key so Describe, Update and Delete all speak the same sentence; the status (404) and the error code (ResourceNotFoundException) are already right and must not change.

Traces: iot.audit-suppression-lifecycle — CreateAuditSuppression -> Describe -> Update -> List -> Delete, then DescribeAuditSuppression and UpdateAuditSuppression on the deleted pair.

## Evidence
Check iot.audit-suppression-lifecycle, assertion at check_iot_audit_suppression_lifecycle.py:115.

Expected (AWS): code `ResourceNotFoundException`, HTTP 404, message `Audit Suppression with CheckName=<checkName> and ResourceIdentifier={"deviceCertificateId":"<certificateId>"} does not exist` — fixed text `Audit Suppression with CheckName=`, ` and ResourceIdentifier=`, ` does not exist`; variable parts: the request's checkName and the request's resourceIdentifier as compact JSON.

Actual (emulator): code `ResourceNotFoundException` (correct) with message `Resource checkName=DEVICE_CERTIFICATE_EXPIRING_CHECK was not found` — generic wording, resourceIdentifier absent.

Replay output:
  AssertionError: expected ResourceNotFoundException for the deleted suppression, got ('ResourceNotFoundException', 'Resource checkName=DEVICE_CERTIFICATE_EXPIRING_CHECK was not found')

Source of the divergence: services/service-com-amazonaws-iot-awsiotservice/src/ops/describe_audit_suppression.rs:186-194 and services/service-com-amazonaws-iot-awsiotservice/src/ops/update_audit_suppression.rs:205-213 both build the message with `crate::state::missing_audit_suppression_message(&key.check_name)`, which is given only the check name and therefore cannot name the resourceIdentifier.

## Steps to Reproduce
1. iot.create_keys_and_certificate(setAsActive=True) -> certificateId.
2. iot.create_audit_suppression(checkName='DEVICE_CERTIFICATE_EXPIRING_CHECK', resourceIdentifier={'deviceCertificateId': <certificateId>}, clientRequestToken=<unique>, suppressIndefinitely=True, description='probe suppression').
3. iot.delete_audit_suppression(checkName='DEVICE_CERTIFICATE_EXPIRING_CHECK', resourceIdentifier={'deviceCertificateId': <certificateId>}).
4. iot.describe_audit_suppression(checkName='DEVICE_CERTIFICATE_EXPIRING_CHECK', resourceIdentifier={'deviceCertificateId': <certificateId>}) -> observe ResourceNotFoundException whose Message is 'Resource checkName=DEVICE_CERTIFICATE_EXPIRING_CHECK was not found' instead of 'Audit Suppression with CheckName=DEVICE_CERTIFICATE_EXPIRING_CHECK and ResourceIdentifier={"deviceCertificateId":"<certificateId>"} does not exist'.
5. iot.update_audit_suppression(checkName=..., resourceIdentifier=..., suppressIndefinitely=True, description='post-delete mutation') -> same wrong message from the same helper.
