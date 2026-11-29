Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__sesv2.lambda-sesv2-get-identity-verification-missing-permission-negative
Issue-Key: lambda__sesv2.lambda-sesv2-get-identity-verification-missing-permission-negative|run#22|AssertionError|assert restored_body["verified_for_sending"] == info["VerifiedForSendingStatus"], (
Issue-Commit: 351d2c907a2c3341531f1f53ecd485ad66a3a01f

# lambda__sesv2: GetEmailIdentity answers VerifiedForSendingStatus true to an in-function caller and false to the direct caller for the same freshly created email identity

> _Note: this issue was identified against the code base at commit `351d2c907a2c3341531f1f53ecd485ad66a3a01f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetEmailIdentity

## Description
Cause 1 of 1: one email identity has two different verification statuses depending on which caller reads it.

AWS:      Smithy (com.amazonaws.sesv2#SimpleEmailService_v2): GetEmailIdentityResponse.VerifiedForSendingStatus is a boolean documented "Specifies whether or not the identity is verified. You can only send email from verified email addresses or domains.", alongside VerificationStatus (PENDING/SUCCESS/FAILED/...) and DkimAttributes. A CreateEmailIdentity for an email address leaves the identity UNVERIFIED until its owner follows the verification link, so GetEmailIdentity reports VerificationStatus PENDING with VerifiedForSendingStatus false. GetEmailIdentity is a read of one piece of account state: every authorized caller — the SDK in the test process or boto3 inside a Lambda function running under a role granted ses:GetEmailIdentity — must be answered the same values for the same EmailIdentity at the same moment.

Emulator: the two reads disagree inside one run. The in-function read (boto3 in a python Lambda handler, made after its execution role was granted ses:GetEmailIdentity, which correctly answered AccessDeniedException before the grant) returns VerifiedForSendingStatus true, while the check's direct read of the SAME identity returns IdentityType EMAIL_ADDRESS, VerificationStatus PENDING, DkimAttributes.Status NOT_STARTED and VerifiedForSendingStatus false. Which of the two is the emulator's intended answer is not observable from the replay, but they cannot both be right: a freshly created, unverified email identity must read PENDING / false everywhere.

Why:      a client that gates sending on VerifiedForSendingStatus gets contradictory answers depending on where its code runs: in-Lambda it believes the address may send (and goes on to a SendEmail that real SES would refuse for an unverified identity), while its control-plane dashboard or deployment check reading the same identity says PENDING. Any workflow that polls for verification from inside a function sees it already satisfied and never waits.

Fix:      GetEmailIdentity's read of the shared email-identity state — one identity must resolve to one verification record for all callers (and a newly created email identity must resolve to VerificationStatus PENDING / VerifiedForSendingStatus false) rather than depending on the credential or call path the request arrives on.

Traces:   lambda__sesv2.lambda-sesv2-get-identity-verification-missing-permission-negative (the denial half of this check passes; it is the restored-grant comparison that diverges).

## Evidence
Failing check (verdict mismatch) lambda__sesv2.lambda-sesv2-get-identity-verification-missing-permission-negative:

  File "check_lambda__sesv2_lambda_sesv2_get_identity_verification_missing_permission_negative.py", line 78, in run
    assert restored_body["verified_for_sending"] == info["VerifiedForSendingStatus"], (
  AssertionError: the now-permitted call must report the same verification status as the direct read; got {'ok': True, 'verified_for_sending': True} vs {'IdentityType': 'EMAIL_ADDRESS', 'FeedbackForwardingStatus': True, 'VerifiedForSendingStatus': False, 'DkimAttributes': {'SigningEnabled': False, 'Status': 'NOT_STARTED', 'SigningAttributesOrigin': 'AWS_SES', 'NextSigningKeyLength': 'RSA_1024_BIT'}, 'MailFromAttributes': {'BehaviorOnMxFailure': 'USE_DEFAULT_VALUE'}, 'Policies': {}, 'Tags': [], 'VerificationStatus': 'PENDING', 'VerificationInfo': {}}

Expected (AWS): both GetEmailIdentity reads of the one just-created email identity report the same VerifiedForSendingStatus (false, with VerificationStatus PENDING, since the address has not been verified).
Actual (emulator): the in-function read reports verified_for_sending=True; the direct read reports VerifiedForSendingStatus=False / VerificationStatus='PENDING'. (The identity name is a per-run value; the divergence is the disagreement itself.)

## Steps to Reproduce
1. Build and boot the emulator from this checkout.
2. sesv2 CreateEmailIdentity --email-identity <name>@example.com (do not verify it).
3. Create a Lambda execution role with NO ses permissions and a python function whose handler calls sesv2 GetEmailIdentity(EmailIdentity=event["identity"]) and returns {"ok": True, "verified_for_sending": resp["VerifiedForSendingStatus"]} or {"ok": False, "error_code": <code>}.
4. Invoke it: the answer must be ok=False with error_code AccessDeniedException and no verification status (the emulator gets this right).
5. sesv2 GetEmailIdentity for the same identity with the test's own credentials and note VerifiedForSendingStatus / VerificationStatus.
6. iam PutRolePolicy granting ses:GetEmailIdentity on * to the SAME role, re-invoke the IDENTICAL function, and compare its verified_for_sending with the value from step 5: against AWS they are equal (both false, PENDING); against the emulator the function reports True while the direct read reports False.
7. Or replay the check id in trace_ids.
