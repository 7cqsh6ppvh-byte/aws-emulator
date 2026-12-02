Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigateway__dynamodb__iam__lambda.e2e-debug-api-gateway-iam-authorization-lifecycle
Issue-Key: apigateway__dynamodb__iam__lambda.e2e-debug-api-gateway-iam-authorization-lifecycle|_reap_log_group#9|Timeout|return
Issue-Commit: 1346a049102c9f5e6b96624a0603c99f45b0d532

# apigateway__dynamodb__iam__lambda: the API Gateway IAM-authorization debug lifecycle reaches no verdict — the deploy/solve sequence never completes inside the check's budget

> _Note: this issue was identified against the code base at commit `1346a049102c9f5e6b96624a0603c99f45b0d532`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetResources

## Description
Cause 1 of 1: the end-to-end API Gateway AWS_IAM authorization lifecycle never completes — the check runs out of its whole 60 s budget without reaching any assertion, so neither the method's authorizationType reading nor the signed invoke of the deployed stage nor the IAM role/policy inspection that follows it is ever graded. The suite does not report this check as ALREADY FILED or OWNED.
Failing check ids for this cause: apigateway__dynamodb__iam__lambda.e2e-debug-api-gateway-iam-authorization-lifecycle.
AWS: recorded behavior only — the execute-api data plane is not in the API Gateway control-plane Smithy model; the modeled calls in the trajectory are apigateway GetResources and GetMethod and iam ListRoles, ListRolePolicies, GetRolePolicy and GetRole, each of which answers 200 promptly. The recording shows the lifecycle running to completion: the deploy phase creates the table, function, role, REST API with an AWS_IAM-authorized method and a deployed stage; GetResources returns the resource whose path carries resourceMethods, GetMethod reports authorizationType AWS_IAM, a SigV4-signed request to the stage URL is answered with a status line, headers and body, and the IAM reads resolve the role, its inline policies and its ARN. Every phase (deploy, setup, solve, cleanup, destroy) terminates.
Emulator: no phase of the lifecycle produces its result inside the budget; the replay reports only 'Error: Check timed out after 60.0s', with no status, error code or body from any step. Nothing is refused — the sequence simply never finishes, so the check records no verdict.
Why: a client driving this ordinary flow (discover the resource and method, sign a request for execute-api, then inspect the backing role when it is denied) hangs until its own socket or job timeout instead of being told the method's authorization type and the outcome of the signed invoke; the entire AWS_IAM-authorization diagnosis path is unobservable against the emulator.
Fix: the API Gateway execute-api data-plane request path (deployed stage resolution, SigV4 verification at the stage and the integration invoke) together with the latency of the control-plane calls the lifecycle issues before it — whichever of them fails to answer is what consumes the budget.
Related open issues on this same service surface that the suite does NOT report as owning this check, so this cause is filed here and should be closed together with them: 20261108T011128Z-apigateway-dynamodb-iam-lambda-3-net-new-causes.md (its Cause 1 is a signed AWS_PROXY stage GET that never answers) and 20261126T140244Z-apigateway-dynamodb-lambda-logs-reopens-the-http-api-apiendpoint-is-still-unreachable.md.
Traces: the failing check id above, as the example.

## Evidence
Expected: the five phases (deploy, setup, solve, cleanup, destroy) each complete; GetResources returns the resource path with resourceMethods, GetMethod reports authorizationType AWS_IAM, the SigV4-signed request to the stage URL returns a status/headers/body, and ListRoles/ListRolePolicies/GetRolePolicy/GetRole resolve the backing role and its inline policy.
Actual: no step completes within the budget — the replay records only 'Error: Check timed out after 60.0s' for apigateway__dynamodb__iam__lambda.e2e-debug-api-gateway-iam-authorization-lifecycle. No HTTP status, error code or message was produced by any step, so there is no diverging code or wording to quote; the divergence is the absence of a response.

## Steps to Reproduce
1. Deploy the lifecycle's estate: a DynamoDB table, a Lambda function reading it, an IAM role with an inline policy for that table, a REST API whose method has authorizationType=AWS_IAM wired to the function, and a deployed stage.
2. Call apigateway GetResources for the API and pick the item whose path starts with the parent path and has resourceMethods; call GetMethod for that resource and the supported method.
3. SigV4-sign a request for service execute-api against the deployed stage URL and send it.
4. Call iam ListRoles, then ListRolePolicies / GetRolePolicy / GetRole for the backing role.
5. Observe that the sequence does not finish: the check is killed at its 60 s budget with no verdict. Or replay the check id in trace_ids.
