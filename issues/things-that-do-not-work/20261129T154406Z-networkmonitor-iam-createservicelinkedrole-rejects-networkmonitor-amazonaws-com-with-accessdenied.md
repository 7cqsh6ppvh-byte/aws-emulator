Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: networkmonitor.missing-iam-permission-create-monitor-rejected
Issue-Shape-Id: com.amazonaws.networkmonitor#NetworkMonitor
Issue-Key: iam|CreateServiceLinkedRole|AccessDenied
Issue-Commit: 1ea36e61deaf4d0e083334cf72bc7ca56bcbe084

# IAM CreateServiceLinkedRole rejects networkmonitor.amazonaws.com with AccessDenied, so no Network Monitor service-linked role can be created

> _Note: this issue was identified against the code base at commit `1ea36e61deaf4d0e083334cf72bc7ca56bcbe084`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateServiceLinkedRole

## Description
Cause 1 of 1: the emulator refuses to create the Network Monitor service-linked role, and refuses it with an error code the operation does not model.

AWS: Smithy (IAM, CreateServiceLinkedRole) models input AWSServiceName (required, groupNameType, @length 1..128, pattern ^[\w+=,.@-]+$), output Role, and exactly four errors: InvalidInputException (awsQueryError InvalidInput, 400), LimitExceededException (LimitExceeded, 409), NoSuchEntityException (NoSuchEntity, 404), ServiceFailureException (ServiceFailure, 500). AccessDenied is NOT a modeled error of this operation. networkmonitor.amazonaws.com is a service principal that supports a service-linked role (AWSServiceRoleForNetworkMonitor), so on real AWS the call returns 200 with the created Role; once that role already exists the same call returns 400 InvalidInput whose fixed text is "Service role name <RoleName> has been taken in this account, please try a different suffix." with the role name supplied from state. For a principal that genuinely has no service-linked role AWS answers 400 InvalidInput, never AccessDenied. In either AWS outcome the caller can proceed: the suite's helper treats success and InvalidInput as "role present".

Emulator: CreateServiceLinkedRole(AWSServiceName="networkmonitor.amazonaws.com") is refused with HTTP error code AccessDenied and the message "networkmonitor.amazonaws.com is not a valid AWS service name (Service Principal)" — fixed text "... is not a valid AWS service name (Service Principal)" with the request's AWSServiceName substituted in front. Neither the code nor the message corresponds to anything the model or AWS produces for this call, and the Network Monitor principal is treated as unknown.

Why: a client that bootstraps Network Monitor the way AWS requires — ensure the service-linked role exists, then CreateMonitor — cannot get past the first call. The refusal is an authorization error, so callers (and SDK retry/error-handling code) read it as a credentials or policy problem in their own account rather than as "this principal is not recognized", and because AccessDenied is unmodeled it cannot be caught through the operation's modeled error set at all. Any IAM-sensitive Network Monitor flow (including the authorization probe this check performs) aborts before it reaches networkmonitor, so NetworkMonitor's own authorization behaviour is unreachable.

Fix: IAM's CreateServiceLinkedRole handler — its service-principal recognition/validation step must accept networkmonitor.amazonaws.com and create AWSServiceRoleForNetworkMonitor in role state, and its error mapping must only emit the operation's modeled errors (InvalidInput/LimitExceeded/NoSuchEntity/ServiceFailure), returning 400 InvalidInput with AWS's "Service role name <RoleName> has been taken in this account, please try a different suffix." when the role already exists, never AccessDenied.

Traces: networkmonitor.missing-iam-permission-create-monitor-rejected (errors on the first call of the check, the _ensure_service_linked_role helper, before any networkmonitor call is made).

## Evidence
Expected (AWS): CreateServiceLinkedRole(AWSServiceName="networkmonitor.amazonaws.com") -> HTTP 200 with the created Role (AWSServiceRoleForNetworkMonitor); or, when the role already exists, HTTP 400 Error.Code=InvalidInput, Message="Service role name AWSServiceRoleForNetworkMonitor has been taken in this account, please try a different suffix." (fixed text, role name from state). Both outcomes let the caller continue.

Actual (emulator): botocore.exceptions.ClientError: An error occurred (AccessDenied) when calling the CreateServiceLinkedRole operation: networkmonitor.amazonaws.com is not a valid AWS service name (Service Principal)

AccessDenied is not among the operation's modeled errors (InvalidInputException/LimitExceededException/NoSuchEntityException/ServiceFailureException), so the call cannot be handled by a client written against the model, and the whole check aborts at this first call.

## Steps to Reproduce
1. Boot the emulator.
2. iam.create_service_linked_role(AWSServiceName="networkmonitor.amazonaws.com").
3. Observe ClientError AccessDenied "networkmonitor.amazonaws.com is not a valid AWS service name (Service Principal)" instead of a 200 with the created Role (or a 400 InvalidInput "Service role name AWSServiceRoleForNetworkMonitor has been taken in this account, please try a different suffix." if it already exists).
4. Replay networkmonitor.missing-iam-permission-create-monitor-rejected: it errors on this call before any networkmonitor operation is exercised.
