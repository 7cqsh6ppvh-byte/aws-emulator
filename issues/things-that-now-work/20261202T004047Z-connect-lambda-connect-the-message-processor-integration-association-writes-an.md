Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: connect__lambda.message-processor-association-grants-the-instance-invoke-on-its-function
Issue-Key: connect__lambda.message-processor-association-grants-the-instance-invoke-on-its-function|_poll#16|Timeout|time.sleep(2)
Issue-Commit: d33f9669607e6bbf12c37aad8245eaf7bc4a56ae

# connect: the MESSAGE_PROCESSOR integration association writes an incomplete Lambda resource-policy grant — one statement (lambda:InvokeFunction) with no AWS:SourceAccount condition, where AWS writes two scoped statements, so the check never reaches a verdict (times out at 60s)

> _Note: this issue was identified against the code base at commit `d33f9669607e6bbf12c37aad8245eaf7bc4a56ae`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateIntegrationAssociation

## Description
Cause 1 of 1: the grant Amazon Connect writes on the integration's Lambda function when a function is associated to an instance (here as IntegrationType=MESSAGE_PROCESSOR) is incomplete in two inseparable ways — the number of statements, and the condition each statement is scoped by. Both live in the one cross-service hop, so they are one cause with two facets; a fix must close both, plus the matching revoke on removal.

AWS: the Connect Smithy model is silent on the resource policy — CreateIntegrationAssociation only models InstanceId/IntegrationArn/IntegrationType in and IntegrationAssociationId/IntegrationAssociationArn out, with DuplicateResourceException 409, InvalidRequestException 400, ResourceNotFoundException 404, ThrottlingException 429, InternalServiceException 500. So this is recorded behavior only, as the behavioral check records it against real AWS: after the association is created, the function's own resource-based policy (lambda GetPolicy) carries exactly TWO statements whose Principal.Service is connect.amazonaws.com, with Action values lambda:InvokeFunction and lambda:GetFunctionConfiguration; each has Effect=Allow, Resource = the function's ARN, and Condition = {"StringEquals": {"AWS:SourceAccount": <the caller's account id>}, "ArnLike": {"AWS:SourceArn": <the associated instance's ARN>}}. The account id and the instance ARN are VALUES taken from the request/caller and from the instance being associated — only the condition-operator keys (StringEquals/AWS:SourceAccount, ArnLike/AWS:SourceArn), the two action names, Effect=Allow and the principal connect.amazonaws.com are fixed. Deleting the association removes both statements again, leaving no connect.amazonaws.com statement behind.

Emulator: exactly ONE statement is written, and it is under-scoped.
- services/service-com-amazonaws-connect-amazonconnectservice/src/state/integration_target.rs declares a single action constant INVOKE_FUNCTION_ACTION = "lambda:InvokeFunction" and grant_instance_invoke() issues a single lambda AddPermission with .action(INVOKE_FUNCTION_ACTION), .principal("connect.amazonaws.com"), .source_arn(instance_arn) and NO .source_account(...). There is no second AddPermission for lambda:GetFunctionConfiguration anywhere.
- create_integration_association.rs calls that helper once per association (the Held branch of state::function_answer), so a successful MESSAGE_PROCESSOR association leaves the function's policy with one connect.amazonaws.com statement whose Condition is {"ArnLike": {"AWS:SourceArn": <instance arn>}} and no AWS:SourceAccount key at all.
- Consequence in replay: the check polls lambda GetPolicy for at least two connect.amazonaws.com statements with a 60 s budget. That predicate can never become true, so the poll burns the whole budget and the check is killed — reported as "Check timed out after 60.0s". The timeout is not a slow emulator, it is an unsatisfiable postcondition: the association succeeds, is listed under MESSAGE_PROCESSOR, and the policy simply stays at one statement. The later assertions (per-statement Condition, and the revoke-leaves-nothing poll after DeleteIntegrationAssociation) are never reached, which is why the condition facet shows in the code and not in an assertion message.
- Removal side of the same cause: revoke_instance_invoke() issues a single RemovePermission for the association id as the statement id. Once two statements exist they must both be taken back on DeleteIntegrationAssociation (and on the compensating revoke when the record fails to store), or the association's grant outlives the association.

Why: a client that associates a function as a Connect MESSAGE_PROCESSOR and then inspects or relies on the function's resource policy gets the wrong answer twice. It sees no lambda:GetFunctionConfiguration grant, so tooling that audits or reproduces Connect's grant (IaC drift detection, least-privilege review, a policy-diffing test) reports a policy real AWS never produces, and code paths that depend on Connect being able to read the function's configuration are modelled as denied. And because the one statement carries no AWS:SourceAccount condition, the emulated grant is BROADER than AWS's: it admits any source ARN match without confirming the account, so a confused-deputy test that should pass against AWS's scoping passes vacuously here. Any check or client that waits for the grant to appear in AWS's shape hangs until its own budget expires rather than failing fast.

Fix: the cross-service grant half of the integration target, i.e. the Connect crate's state::integration_target module (grant_instance_invoke / revoke_instance_invoke) and the Held branch of CreateIntegrationAssociation's handler that drives it, together with the delete path that undoes it. The grant must write both modelled actions, scope each with the caller's account as well as the instance ARN, and the revoke must remove every statement the grant wrote. Nothing is wrong on the Lambda side: lambda AddPermission/RemovePermission/GetPolicy are implemented and faithfully store what Connect asks of them — they are asked for too little.

Note: open issue 20261201T231516Z-connect-lambda-connect-createintegrationassociation-naming-an-absent-lambda-function-is.md covers only the wording of the ResourceNotFoundException for an ABSENT function on this same operation; it does not touch the grant written for a function that IS held, so it does not cover this.

Traces: connect__lambda.message-processor-association-grants-the-instance-invoke-on-its-function.

## Evidence
Failing check: connect__lambda.message-processor-association-grants-the-instance-invoke-on-its-function
Verdict: [mismatch] — "Error: Check timed out after 60.0s"

Expected (AWS, as the check asserts after CreateIntegrationAssociation(IntegrationType=MESSAGE_PROCESSOR, IntegrationArn=<function arn>) succeeds):
  lambda GetPolicy(FunctionName=<fn>) -> Policy whose Statement list contains TWO entries with Principal.Service == "connect.amazonaws.com":
    sorted(Action) == ["lambda:GetFunctionConfiguration", "lambda:InvokeFunction"]
  and for each of those statements:
    Effect    == "Allow"
    Resource  == <the function's ARN>
    Condition == {"StringEquals": {"AWS:SourceAccount": <caller account id>},
                  "ArnLike":      {"AWS:SourceArn": <associated instance's ARN>}}
  and after DeleteIntegrationAssociation, no connect.amazonaws.com statement remains.

Actual (emulator):
  CreateIntegrationAssociation returns 200 with an IntegrationAssociationId, and ListIntegrationAssociations(IntegrationType=MESSAGE_PROCESSOR) lists it with the right IntegrationArn — but the function's policy holds exactly ONE connect.amazonaws.com statement:
    Action    == "lambda:InvokeFunction"   (no lambda:GetFunctionConfiguration statement is ever written)
    Condition == {"ArnLike": {"AWS:SourceArn": <instance arn>}}   (no AWS:SourceAccount / StringEquals key)
  so the check's poll for len(statements) >= 2 can never be satisfied; it consumes its 60 s budget and the check is killed before it can assert the per-statement Condition or the post-delete revocation.

Code the behavior comes from (citations only):
  services/service-com-amazonaws-connect-amazonconnectservice/src/state/integration_target.rs:32
    pub const INVOKE_FUNCTION_ACTION: &str = "lambda:InvokeFunction";   // the only action constant in the crate
  services/service-com-amazonaws-connect-amazonconnectservice/src/state/integration_target.rs:121-144
    grant_instance_invoke(): ONE add_permission() call — .action(INVOKE_FUNCTION_ACTION).principal(CONNECT_SERVICE_PRINCIPAL).source_arn(instance_arn), with no .source_account(..) and no second grant.
  services/service-com-amazonaws-connect-amazonconnectservice/src/state/integration_target.rs:153-172
    revoke_instance_invoke(): ONE remove_permission() call keyed on the association id as statement id.
  services/service-com-amazonaws-connect-amazonconnectservice/src/ops/create_integration_association.rs:283-310
    the FunctionAnswer::Held branch invokes that single-statement grant once and treats its success as the whole grant.

Lambda's own side is implemented and not at fault: services/service-com-amazonaws-lambda-awsgirapiservice/src/ops/add_permission.rs has a real handler (validates Qualifier and Principal, resolves the function, stores the statement).

## Steps to Reproduce
1. Create an IAM role assumable by lambda.amazonaws.com, attach AWSLambdaBasicExecutionRole, and create a python3.13 Lambda function with it; wait for the function to go Active.
2. connect CreateInstance(IdentityManagementType=CONNECT_MANAGED, InstanceAlias=<unique>, InboundCallsEnabled=false, OutboundCallsEnabled=false) and poll DescribeInstance until InstanceStatus == ACTIVE. Keep the instance's Id and Arn.
3. lambda GetPolicy(FunctionName=<fn>) — confirm there is no connect.amazonaws.com statement yet (ResourceNotFoundException or an empty match is fine).
4. connect CreateIntegrationAssociation(InstanceId=<id>, IntegrationType="MESSAGE_PROCESSOR", IntegrationArn=<function arn>). It answers 200.
5. connect ListIntegrationAssociations(InstanceId=<id>, IntegrationType="MESSAGE_PROCESSOR") — the association is listed with the function's ARN, so the association itself was stored.
6. lambda GetPolicy(FunctionName=<fn>) and select the statements whose Principal.Service == "connect.amazonaws.com". Observe exactly ONE statement, Action "lambda:InvokeFunction", Condition {"ArnLike": {"AWS:SourceArn": <instance arn>}}. AWS returns two statements (adding "lambda:GetFunctionConfiguration"), each with Condition {"StringEquals": {"AWS:SourceAccount": <account>}, "ArnLike": {"AWS:SourceArn": <instance arn>}}. Polling for the second statement never succeeds — this is what exhausts the check's 60 s budget.
7. connect DeleteIntegrationAssociation(InstanceId=<id>, IntegrationAssociationId=<id from step 4>), then lambda GetPolicy again: once two statements are written, both must be gone; today only the single InvokeFunction statement id is removed.
