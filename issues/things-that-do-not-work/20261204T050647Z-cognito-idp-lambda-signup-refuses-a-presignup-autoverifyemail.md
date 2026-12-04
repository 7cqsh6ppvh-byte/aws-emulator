Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cognito-idp__lambda.pre-sign-up-auto-verify-email-without-email-rejected
Issue-Key: cognito-idp__lambda.pre-sign-up-auto-verify-email-without-email-rejected|run#18|AssertionError|assert error["Code"] == "InvalidLambdaResponseException", (
Issue-Commit: f3f781280ad34fb1e04245a1ded3d55c983ff50d

# cognito-idp__lambda: SignUp refuses a PreSignUp autoVerifyEmail reply with no email as InvalidParameterException instead of InvalidLambdaResponseException

> _Note: this issue was identified against the code base at commit `f3f781280ad34fb1e04245a1ded3d55c983ff50d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SignUp

## Description
Cause 1 of 1: SignUp misclassifies an inapplicable PreSignUp trigger reply as a caller error.

AWS: Smithy (com.amazonaws.cognitoidentityprovider) models both InvalidLambdaResponseException and InvalidParameterException on SignUp (both errorKind client, HTTP 400). InvalidLambdaResponseException is documented as "This exception is thrown when Amazon Cognito encounters an invalid Lambda response." When the pool's PreSignUp trigger answers response.autoVerifyEmail = true but the SignUp request carried no email attribute, the recording shows AWS refuses SignUp with InvalidLambdaResponseException and the message "Email auto verified was set to true, but no email was provided during signup." That message is entirely fixed text: it carries no name, id, value or limit from the request or from emulator state. Two further requirements the recording establishes for the same refusal: the refused SignUp creates nothing, so a following AdminGetUser for that username answers UserNotFoundException with "User does not exist."; and re-sending the identical SignUp with only an email attribute added is accepted, auto-confirmed (UserStatus CONFIRMED) and has email_verified = "true". The positive control — the same trigger reply for a sign-up that DOES carry an email — already passes against the emulator, so the trigger itself is being invoked and its autoConfirmUser/autoVerifyEmail answers are being applied; only the no-email branch diverges.

Emulator: answers InvalidParameterException with 'Cannot auto verify an attribute that is not set'. Both the error code and the message diverge from AWS; the HTTP status (400) matches.

Why: the error CLASS is the defect, not merely the wording. InvalidLambdaResponseException tells the caller that the pool's own Lambda trigger returned something Cognito could not apply — an operator- or configuration-side fault, fixed in the trigger's code. InvalidParameterException tells the caller its own request was malformed. A client that retries caller errors, alarms on trigger-reply errors, or routes the two to different owners takes the wrong action; and SDK error-type dispatch (catch InvalidLambdaResponseException) never enters the branch at all, so trigger misconfiguration is silently reported as user input error. The message is also emulator-authored, so text matching fails too.

Fix: the PreSignUp trigger-reply handling in the cognito-idp SignUp handler — the step that validates the trigger's response.autoVerifyEmail/autoVerifyPhone answers against the attributes actually submitted must raise InvalidLambdaResponseException carrying AWS's fixed message, instead of falling through to the request-validation error path.

Traces: cognito-idp__lambda.pre-sign-up-auto-verify-email-without-email-rejected

No open issue carries this replay key. The same defect also surfaces under the cognito-idp service heading (check cognito-idp.sign-up-rejects-auto-verify-email-for-a-user-without-an-email), filed separately because an issue carries a single service token; see the companion cognito-idp issue filed in this same pass.

## Evidence
Check: cognito-idp__lambda.pre-sign-up-auto-verify-email-without-email-rejected

SignUp(ClientId=<client>, Username='bare-<unique>', Password=<password>) with NO UserAttributes, against a pool whose PreSignUp trigger returns:
    event["response"]["autoConfirmUser"] = True
    event["response"]["autoVerifyEmail"] = True

  Expected: Code 'InvalidLambdaResponseException', Message 'Email auto verified was set to true, but no email was provided during signup.' (HTTP 400)
  Actual:   {'Code': 'InvalidParameterException', 'Message': 'Cannot auto verify an attribute that is not set'} (HTTP 400)

  AssertionError: SignUp with autoVerifyEmail and no email was refused with {'Message': 'Cannot auto verify an attribute that is not set', 'Code': 'InvalidParameterException'}

Message parts: the expected message is 100% fixed text — no request or state value appears in it. The divergence is therefore both the error code (wrong class) and the whole message body.

Positive control in the same check PASSES: SignUp with UserAttributes=[{'Name':'email','Value':'success@simulator.amazonses.com'}] yields UserStatus 'CONFIRMED' and email_verified 'true', confirming the PreSignUp trigger runs and its answers are applied.

Smithy grounding: SignUp errors include {shape: InvalidLambdaResponseException, errorKind: client, httpError: 400} AND {shape: InvalidParameterException, errorKind: client, httpError: 400}. InvalidLambdaResponseException doc: "This exception is thrown when Amazon Cognito encounters an invalid Lambda response."

## Steps to Reproduce
Replay cognito-idp__lambda.pre-sign-up-auto-verify-email-without-email-rejected.

1. Create an IAM role Lambda can assume, and a Lambda function whose handler is:
     def handler(event, context):
         event["response"]["autoConfirmUser"] = True
         event["response"]["autoVerifyEmail"] = True
         return event
   Wait for the function to become Active.
2. CreateUserPool; lambda AddPermission(FunctionName=<fn>, StatementId='cognito-pre-sign-up', Action='lambda:InvokeFunction', Principal='cognito-idp.amazonaws.com', SourceArn=<pool Arn>); UpdateUserPool(UserPoolId, LambdaConfig={'PreSignUp': <fn arn>}).
3. CreateUserPoolClient(ClientName='verify-client', ExplicitAuthFlows=['ALLOW_USER_PASSWORD_AUTH','ALLOW_REFRESH_TOKEN_AUTH']).
4. Control: SignUp(ClientId, Username='mailed-<unique>', Password=<pw>, UserAttributes=[{'Name':'email','Value':'success@simulator.amazonses.com'}]). AdminGetUser must report UserStatus 'CONFIRMED' and email_verified 'true'.
5. The divergence: SignUp(ClientId, Username='bare-<unique>', Password=<pw>) with no UserAttributes. Expect the call to be refused with error code InvalidLambdaResponseException and message 'Email auto verified was set to true, but no email was provided during signup.'; the emulator instead answers InvalidParameterException 'Cannot auto verify an attribute that is not set'.
6. AdminGetUser(UserPoolId, Username='bare-<unique>') must answer UserNotFoundException 'User does not exist.' (no user left behind).
7. InitiateAuth USER_PASSWORD_AUTH for the control user, then GetUser with the returned AccessToken, must resolve to that username.
