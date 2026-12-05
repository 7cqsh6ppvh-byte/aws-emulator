Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigatewayv2__logs.update-stage-access-log-to-a-log-group-that-does-not-exist-is-rejected
Issue-Key: apigatewayv2__logs.update-stage-access-log-to-a-log-group-that-does-not-exist-is-rejected|run#16|AssertionError|assert (code, shown) == ("NotFoundException", want), (
Issue-Commit: acf5d0e1e206c59f6f96a4de047371a1ef0e957a

# apigatewayv2 UpdateStage: the NotFoundException for an access-log destination log group that does not exist carries the wrong message

> _Note: this issue was identified against the code base at commit `acf5d0e1e206c59f6f96a4de047371a1ef0e957a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateStage

## Description
One cause.

Cause 1 of 1: UpdateStage's refusal of AccessLogSettings whose DestinationArn names a CloudWatch Logs log group that does not exist returns the right error code with a message that is not the one AWS words for that refusal. Failing check: apigatewayv2__logs.update-stage-access-log-to-a-log-group-that-does-not-exist-is-rejected.

AWS:      UpdateStage (Smithy: apigatewayv2 UpdateStage, PATCH /v2/apis/{ApiId}/stages/{StageName}, modelled errors BadRequestException 400, ConflictException 409, NotFoundException 404, TooManyRequestsException 429; input member AccessLogSettings -> AccessLogSettings.DestinationArn) refuses access logging aimed at a log group that does not exist with HTTP 404 / error code NotFoundException. The model does not state the message, so this is recorded behavior: the message is the sentence "Cannot enable logging. LogDestination: <logGroupName> does not exist" followed by the usual parenthesised SDK trailer " (Service: ...; Status Code: 404; Request ID: ...)". Fixed text of that message: "Cannot enable logging. LogDestination: " and " does not exist"; the one variable part is the log-group name taken from the request's DestinationArn (the trailer's service/status/request-id are per-run values and are not part of the requirement). The refusal is also total: the stage keeps no AccessLogSettings and no log group is created by the refused call.

Emulator: answers NotFoundException (code correct) with the message "The specified log group does not exist." — a different sentence entirely: it does not begin with "Cannot enable logging. LogDestination: ", it does not name the log group from the request, and it does not end with " does not exist".

Why:      A client (or a CDK/CloudFormation-style wrapper, or any operator tooling) that matches on AWS's refusal sentence — or that parses the log-group name out of it to report which destination is missing — sees an unrecognised message and cannot distinguish 'destination missing' from any other NotFoundException on UpdateStage. The error is also indistinguishable from the emulator's other not-found messages, so automated remediation (create the group, retry) does not trigger.

Fix:      the apigatewayv2 UpdateStage handler's access-log destination validation and the NotFoundException message it builds (the message template must carry the request's log-group name), not the error classification, which is already correct.

Related but distinct open issue: 20261202T193036Z-apigatewayv2-iam-logs-sts-apigatewayv2-updatestage-s-log-delivery-permission-refusal-omits.md covers UpdateStage's refusal when the delivery PERMISSIONS are missing (its missing "Insufficient permissions to enable logging." sentence); this cause is the different refusal where the destination group is absent altogether.

Traces:   apigatewayv2__logs.update-stage-access-log-to-a-log-group-that-does-not-exist-is-rejected.

## Evidence
Expected (AWS): code "NotFoundException", message sentence "Cannot enable logging. LogDestination: <logGroupName> does not exist" (the check normalises the group name to "<group>" and compares "Cannot enable logging. LogDestination: <group> does not exist"), HTTP 404; then GetStage reports no AccessLogSettings and DescribeLogGroups still finds no such group.

Actual (emulator): ('NotFoundException', 'The specified log group does not exist.')

Assertion from the replay:
  File "check_apigatewayv2__logs_update_stage_access_log_to_a_log_group_that_does_not_exist_is_rejected.py", line 112, in run
    assert (code, shown) == ("NotFoundException", want)
  AssertionError: a destination log group that does not exist gave ('NotFoundException', 'The specified log group does not exist.')

## Steps to Reproduce
1. CreateApi (ProtocolType=HTTP), CreateIntegration (HTTP_PROXY), CreateRoute ($default, AuthorizationType=AWS_IAM), CreateStage ($default), CreateDeployment.
2. Do NOT create the log group. Call UpdateStage(ApiId=<id>, StageName="$default", AccessLogSettings={DestinationArn: "arn:aws:logs:<region>:<account>:log-group:/sim2real/xsvc/apigw-absent-<n>", Format: <json format>}).
3. Observe the ClientError: AWS gives code NotFoundException with message "Cannot enable logging. LogDestination: /sim2real/xsvc/apigw-absent-<n> does not exist (Service: ...)"; the emulator gives "The specified log group does not exist."
4. Replay check apigatewayv2__logs.update-stage-access-log-to-a-log-group-that-does-not-exist-is-rejected to confirm the fix (the same check then goes on to create the group and assert the identical call succeeds and records land).
