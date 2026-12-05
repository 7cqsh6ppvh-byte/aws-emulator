Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigatewayv2__iam__logs__sts.access-logging-without-log-delivery-permissions-is-rejected
Issue-Key: apigatewayv2__iam__logs__sts.access-logging-without-log-delivery-permissions-is-rejected|run#16|AssertionError|assert (code, shown) == ("BadRequestException", want), (
Issue-Commit: 106aa382fa1749b8cbcd627a4d42538a3294a5e0

# apigatewayv2 UpdateStage's log-delivery permission refusal omits AWS's leading "Insufficient permissions to enable logging." sentence

> _Note: this issue was identified against the code base at commit `106aa382fa1749b8cbcd627a4d42538a3294a5e0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateStage

## Description
REOPENS 20261127T121249Z-apigatewayv2-iam-logs-sts-apigatewayv2-updatestage-enables-access-logging-for-a-caller.md: its fix left the call refused — UpdateStage now does refuse the access-log enablement with 400 BadRequestException as AWS does, but the message it serves is not the message AWS serves, so the same check still fails. This is not a new defect; it is the remaining half of that refusal's contract (the error message), so treat it as that issue's residue rather than filing it again.

This issue carries ONE net-new root cause (Cause 1 of 1), observed on the behavioral corpus simparity-behavioral-aws-v1 under the suite heading `### apigatewayv2__iam__logs__sts`. The failing check was marked neither blocked by an unimplemented scaffold stub nor OWNED by any open issue, so nothing already filed carries its replay key.

=== Cause 1 of 1: the BadRequestException raised when the UpdateStage caller lacks the CloudWatch Logs log-delivery actions carries only the relayed IAM authorization sentence, without API Gateway's own leading sentence ===
Failing check: apigatewayv2__iam__logs__sts.access-logging-without-log-delivery-permissions-is-rejected

AWS: Smithy (services/service-com-amazonaws-apigatewayv2-apigatewayv2/smithy-model/com-amazonaws-apigatewayv2-apigatewayv2.json): UpdateStage is PATCH /v2/apis/{ApiId}/stages/{StageName} (success 200) with required httpLabel members ApiId and StageName and an optional AccessLogSettings member (jsonName accessLogSettings); its modeled errors are BadRequestException (httpError 400), ConflictException (409), NotFoundException (404) and TooManyRequestsException (429). The model states the error class but not the message text, so the wording is recorded behavior only. The recording requires: when the signing principal may PATCH the stage but holds none of the log-delivery actions (logs:CreateLogDelivery, logs:PutResourcePolicy, logs:UpdateLogDelivery, logs:DeleteLogDelivery, logs:CreateLogGroup, logs:DescribeResourcePolicies, logs:GetLogDelivery, logs:ListLogDeliveries), an UpdateStage that sets AccessLogSettings is refused with HTTP 400, error code BadRequestException and message:
  "Insufficient permissions to enable logging. User: <caller> is not authorized to perform: logs:CreateLogDelivery because no identity-based policy allows the logs:CreateLogDelivery action"
Its fixed text is "Insufficient permissions to enable logging. User: ", " is not authorized to perform: ", " because no identity-based policy allows the " and " action"; its variable parts are the caller's own session ARN (taken from the signing credentials) and the denied action name (logs:CreateLogDelivery, the first log-delivery action API Gateway needs). The assumed-role session ARN printed in the replay output is a per-run value filling that template — the account id, the generated role name and the session name are not part of the requirement.

Emulator: the status and the error code are correct (400 BadRequestException), and the authorization sentence is correct, but the leading sentence is missing. It served exactly:
  "User: <caller> is not authorized to perform: logs:CreateLogDelivery because no identity-based policy allows the logs:CreateLogDelivery action"
i.e. it relays the IAM denial sentence verbatim as the whole message instead of prefixing API Gateway's own "Insufficient permissions to enable logging. " sentence.

Why: an HTTP status, an error code and an error message are all requirements. The missing sentence is what tells a client that the refusal came from API Gateway failing to configure log delivery on the caller's behalf, not from a denied apigateway:PATCH — a deployment tool, console or operator that matches or displays that text, or that branches on it to tell a stage-permission problem apart from a logs-permission problem, reads the emulator's message as a plain authorization failure. Text captured against the emulator is not portable back to real AWS. The check aborts on this assertion, so everything it grades afterwards is left unexercised: that the refused AccessLogSettings must NOT be stored on the stage (GetStage must still report none), that the same under-privileged caller may still UpdateStage a Description, and that a caller additionally granted the eight log-delivery actions gets its AccessLogSettings echoed by UpdateStage and persisted for GetStage.

Fix: the apigatewayv2 service crate's UpdateStage handler — specifically the access-log-settings branch that performs the log-delivery permission pre-check and composes the BadRequestException. It must wrap the relayed authorization failure in AWS's fixed sentence rather than returning the authorization message alone. File and line citations belong under Traces, not a patch.

Traces: apigatewayv2__iam__logs__sts.access-logging-without-log-delivery-permissions-is-rejected (assertion at check line 127: `assert (code, shown) == ("BadRequestException", want)`, where the check substitutes its own session ARN with the placeholder `<caller>` before comparing).

## Evidence
One replay of suite simparity-behavioral-aws-v1 against the emulator built from this checkout: 1094/1300 passed (84.2%), 157 mismatched, 49 errored, 0 skipped, 0 unloadable, bootstrap_signal false. The heading `### apigatewayv2__iam__logs__sts` reports 0/1 (0%), and apigatewayv2, iam, logs and sts all answer across the rest of the corpus, so this is a fidelity divergence and not a bootstrap gap.

[mismatch] apigatewayv2__iam__logs__sts.access-logging-without-log-delivery-permissions-is-rejected
  File "check_apigatewayv2__iam__logs__sts_access_logging_without_log_delivery_permissions_is_rejected.py", line 127, in run
    assert (code, shown) == ("BadRequestException", want)
  AssertionError: enabling access logs without the log delivery actions gave
    ('BadRequestException', 'User: arn:aws:sts::<account>:assumed-role/<generated-role-name>/sim2real-stage-caller is not authorized to perform: logs:CreateLogDelivery because no identity-based policy allows the logs:CreateLogDelivery action')

Expected (this recording):
  code    BadRequestException            <- matches
  message "Insufficient permissions to enable logging. User: <caller> is not authorized to perform: logs:CreateLogDelivery because no identity-based policy allows the logs:CreateLogDelivery action"
Observed:
  message "User: <caller> is not authorized to perform: logs:CreateLogDelivery because no identity-based policy allows the logs:CreateLogDelivery action"   <- DIVERGES: the leading "Insufficient permissions to enable logging. " sentence is absent.

The only variable parts of the expected message are the caller's session ARN and the denied action name; the account id, generated role name and session name quoted in the raw output are generated per run and are examples only.

## Steps to Reproduce
1. Build the emulator from this checkout and boot it.
2. logs CreateLogGroup(logGroupName=/<some>/<group>) and keep its log-group ARN.
3. apigatewayv2 CreateApi(Name=<generated>, ProtocolType="HTTP") and CreateStage(ApiId=<id>, StageName="$default").
4. iam CreateRole with a trust policy allowing sts:AssumeRole from arn:aws:iam::<account>:root, then PutRolePolicy granting ONLY: apigateway:GET + apigateway:PATCH on arn:aws:apigateway:<region>::/apis/<api-id>/* and logs:DescribeLogGroups on *. Grant NO logs:CreateLogDelivery / PutResourcePolicy / UpdateLogDelivery / DeleteLogDelivery / CreateLogGroup / DescribeResourcePolicies / GetLogDelivery / ListLogDeliveries.
5. sts AssumeRole into that role and build an apigatewayv2 client from the returned credentials (retry until GetStage succeeds, to let the grant settle).
6. As that session, call UpdateStage(ApiId=<api-id>, StageName="$default", AccessLogSettings={DestinationArn: <log-group ARN>, Format: '{"rid":"$context.requestId","code":"$context.status"}'}).
   Expected (this recording): HTTP 400, error code BadRequestException, message "Insufficient permissions to enable logging. User: <that session's ARN> is not authorized to perform: logs:CreateLogDelivery because no identity-based policy allows the logs:CreateLogDelivery action".
   Observed: HTTP 400 and BadRequestException (both correct), but the message is only "User: <that session's ARN> is not authorized to perform: logs:CreateLogDelivery because no identity-based policy allows the logs:CreateLogDelivery action" — the leading sentence is missing.
7. After fixing the wording, also confirm the rest of the check that currently never runs: GetStage reports no AccessLogSettings after the refusal; the same session may still UpdateStage(Description=...); and a twin session additionally granted the eight log-delivery actions gets AccessLogSettings echoed by UpdateStage and persisted for GetStage.
8. Re-replay apigatewayv2__iam__logs__sts.access-logging-without-log-delivery-permissions-is-rejected.
