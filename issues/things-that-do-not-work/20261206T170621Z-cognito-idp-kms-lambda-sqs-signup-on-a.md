Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cognito-idp__kms__lambda__sqs.confirm-sign-up-verified-email-alias-taken-rejected
Issue-Key: cognito-idp__kms__lambda__sqs.confirm-sign-up-verified-email-alias-taken-rejected|_code_for#30|AssertionError|raise AssertionError(f"no {source} code for the new user arrived; deliveries seen {seen!r}")
Issue-Commit: aab79f2c97be2a468af0fe1ebf562cb983288037

# cognito-idp__kms__lambda__sqs: SignUp on a pool with a CustomEmailSender trigger never invokes the trigger, so no confirmation code is ever produced and the verified-email-alias refusal chain is unreachable

> _Note: this issue was identified against the code base at commit `aab79f2c97be2a468af0fe1ebf562cb983288037`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SignUp

## Description
One net-new root cause under the service heading cognito-idp__kms__lambda__sqs. This failing check was reported by the replay suite WITHOUT an owning issue and WITHOUT an unimplemented-stub attribution, so it is filed here.

Cause 1 of 1: a user pool whose LambdaConfig declares a CustomEmailSender trigger does not invoke that Lambda when a user signs up (or when ResendConfirmationCode is called), so the encrypted confirmation code Cognito is required to hand the sender is never produced and no real code exists for any downstream call.

AWS: Smithy (com.amazonaws.cognitoidentityprovider) models UserPoolType/CreateUserPool LambdaConfig as LambdaConfigType with member CustomEmailSender -> CustomEmailLambdaVersionConfigType {LambdaVersion (@required, enum, must be V1_0), LambdaArn (@required, @length 20..2048)} and a sibling KMSKeyID (@required for a custom sender) documented as the KMS key "Amazon Cognito uses ... to encrypt codes and temporary passwords". CustomEmailSender is documented as "The configuration of a custom email sender Lambda trigger. This trigger routes ALL email notifications from a user pool to a Lambda function that delivers the message using custom logic." Consequently, with such a trigger configured, every operation that would otherwise send an email code instead invokes the configured function synchronously, with an event carrying `triggerSource` = `CustomEmailSender_SignUp` for SignUp and `CustomEmailSender_ResendCode` for ResendConfirmationCode, `userName` = the signing-up user, and `request.code` = the code encrypted under LambdaConfig.KMSKeyID as an AWS Encryption SDK message (so kms:Decrypt of the aws-kms-wrapped data key, with the message's own encryption context, yields the plaintext 6-digit numeric code). The modeled errors that the rest of the scenario depends on are AliasExistsException (message "An account with the email already exists.") for a ConfirmSignUp whose email is another user's verified alias, and ExpiredCodeException (message "Invalid code provided, please request a code again.") for reusing a code a refused confirmation already spent.

Emulator: verdict `mismatch`. The trigger is never invoked at all: `AssertionError: no CustomEmailSender_SignUp code for the new user arrived; deliveries seen []` (check line 155, reached from the sign_up helper at line 329). The pool was created with LambdaConfig {CustomEmailSender: {LambdaVersion: 'V1_0', LambdaArn: <fn>}, KMSKeyID: <key arn>} and lambda:AddPermission granted cognito-idp.amazonaws.com; CreateUserPool, CreateUserPoolClient and SignUp all answered 200, and the queue the sender function forwards each code to stayed EMPTY for the whole delivery budget — the empty `deliveries seen []` list means not a single invocation of any trigger source reached the function. Because no real code is obtainable, nothing downstream was graded: the AliasExistsException refusal and its message, the no-op on both users' attributes after that refusal, the ExpiredCodeException on reusing the spent code, and the ForceAliasCreation retry that must move the email alias to the new user and flip the previous holder's email_verified to "false".

Why: the custom email sender is the documented way to take delivery of Cognito's codes (it is required for any pool that must not use Cognito's own mailer). A client that configures it gets a 200 from CreateUserPool and a 200 from SignUp and then nothing: no invocation, no code, no error anywhere — so users can never be confirmed and the whole sign-up/confirm lifecycle is dead while every API call looks successful. It also makes the email-alias rules (one verified email per pool, an unforced ConfirmSignUp refused with AliasExistsException, a forced one transferring the alias) unreachable, since each of them needs a real code.

Fix: the cognito-idp service crate's user-pool trigger dispatch — the SignUp and ResendConfirmationCode handlers must, when LambdaConfig.CustomEmailSender is set, generate the confirmation code, encrypt it under LambdaConfig.KMSKeyID as an AWS Encryption SDK message, and invoke the configured LambdaArn with the V1_0 custom-sender event ({triggerSource, userPoolId, userName, request:{code, ...}}) instead of delivering the message itself.

ALREADY-OPEN, NOT ATTRIBUTED TO THIS CHECK: 20261025T062108Z-cognito-idp-two-causes-verifyuserattribute-answers-501-notimplemented.md, 20261025T182751Z-cognito-idp-kms-lambda-sqs-the-email-otp.md and 20261029T175759Z-cognito-idp-kms-lambda-sqs-three-more-real.md describe the same never-invoked CustomEmailSender trigger for SIBLING checks; none carries this check's replay key, so it is filed here against its own signature. A fixer closing this cause should close those together.

Traces: cognito-idp__kms__lambda__sqs.confirm-sign-up-verified-email-alias-taken-rejected

## Evidence
Cause 1 — cognito-idp__kms__lambda__sqs.confirm-sign-up-verified-email-alias-taken-rejected

Setup (per the check): a KMS customer managed key; an SQS queue; a Python Lambda whose handler forwards {source: event['triggerSource'], user: event['userName'], code: event['request']['code']} to that queue and returns the event; an execution role allowing sqs:SendMessage; lambda:AddPermission for principal cognito-idp.amazonaws.com. A user pool created with UserPoolTier LITE, AliasAttributes ['email'], AutoVerifiedAttributes ['email'] and LambdaConfig {CustomEmailSender: {LambdaVersion: 'V1_0', LambdaArn: <fn arn>}, KMSKeyID: <key arn>}; one app client.

Expected (AWS): each cognito-idp:SignUp invokes the configured function with triggerSource 'CustomEmailSender_SignUp'; the forwarded request.code is an AWS Encryption SDK message whose aws-kms-wrapped data key kms:Decrypt opens with the message's own encryption context, and the decrypted plaintext is a 6-digit numeric code. Then: ConfirmSignUp(code, ForceAliasCreation=False) for a user whose email is unclaimed answers 200 and leaves UserStatus CONFIRMED with the email usable as an alias; the same unforced call for a user whose email is another user's VERIFIED alias is refused ('AliasExistsException', 'An account with the email already exists.') and changes neither user (refused user stays UNCONFIRMED with email_verified != 'true'; the owner keeps email + email_verified 'true'); re-using that same code even with ForceAliasCreation=True is refused ('ExpiredCodeException', 'Invalid code provided, please request a code again.'); ResendConfirmationCode produces a fresh code via triggerSource 'CustomEmailSender_ResendCode', and ConfirmSignUp with it and ForceAliasCreation=True answers 200, leaves the new user CONFIRMED, moves the email alias to the new user and sets the previous holder's email_verified to 'false'.

Actual (emulator): verdict mismatch, with
  AssertionError: no CustomEmailSender_SignUp code for the new user arrived; deliveries seen []
raised at check line 155 from the sign_up helper at line 329. The deliveries list is EMPTY — no message of any trigger source ever reached the sender's queue — so the trigger was not invoked, not invoked with a wrong payload. No error was returned by any call: CreateUserPool, CreateUserPoolClient, AddPermission and SignUp all succeeded.

What this establishes and does not: it establishes that no CustomEmailSender invocation occurs for SignUp on a pool that declares one. It does not localise whether ResendConfirmationCode would invoke it, nor grade any of the alias/expired-code assertions, which were never reached. Generated pool/user/queue/function names, the key ARN, the simulator email addresses and the code's digits are per-run values and are not part of the requirement; the invocation itself, the triggerSource token, the KMS-encrypted request.code, and the AliasExistsException / ExpiredCodeException codes and their exact messages are.

## Steps to Reproduce
1. kms:CreateKey -> note the key ARN.
2. sqs:CreateQueue -> note the URL and ARN.
3. iam:CreateRole trusted by lambda.amazonaws.com with an inline Allow of sqs:SendMessage on that queue; lambda:CreateFunction (python runtime) whose handler sends {source: event['triggerSource'], user: event['userName'], code: event['request']['code']} to the queue and returns the event; wait for the function to be Active.
4. lambda:AddPermission(FunctionName=<fn>, Principal='cognito-idp.amazonaws.com', Action='lambda:InvokeFunction').
5. cognito-idp:CreateUserPool(UserPoolTier='LITE', AliasAttributes=['email'], AutoVerifiedAttributes=['email'], LambdaConfig={'CustomEmailSender': {'LambdaVersion': 'V1_0', 'LambdaArn': <fn arn>}, 'KMSKeyID': <key arn>}); cognito-idp:CreateUserPoolClient.
6. cognito-idp:SignUp(ClientId=<client>, Username=<u1>, Password=..., UserAttributes=[{'Name':'email','Value':<addr1>}]).
7. Long-poll the queue from step 2.
   Expect: one message with source == 'CustomEmailSender_SignUp', user == <u1>, and code an AWS Encryption SDK message that kms:Decrypt (on its aws-kms-wrapped data key, using the message's encryption context) opens to a 6-digit numeric string.
   Observe: the queue stays empty for the whole wait; the check reports `deliveries seen []`.
8. Once (7) works: sign up <u1>/<addr1> and confirm it unforced (expect CONFIRMED and <addr1> usable as an alias for <u1>); sign up <u2> with the SAME <addr1> and ConfirmSignUp(code, ForceAliasCreation=False) -> expect ('AliasExistsException', 'An account with the email already exists.'), <u2> still UNCONFIRMED, <u1> unchanged; retry that code with ForceAliasCreation=True -> expect ('ExpiredCodeException', 'Invalid code provided, please request a code again.'); ResendConfirmationCode(<u2>) -> expect a fresh code with triggerSource 'CustomEmailSender_ResendCode'; ConfirmSignUp(fresh, ForceAliasCreation=True) -> expect <u2> CONFIRMED, <addr1> now resolving to <u2>, and <u1>'s email_verified == 'false'.
Replay the check id in trace_ids to confirm a fix.
