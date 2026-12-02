Issue-Source: trace-sweep-divergence
Issue-Trace: ec2-unsigned-and-presigned-describe-requests
Issue-Step: task#3
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ec2-unsigned-and-presigned-describe-requests ec2-usg-traj-malformed-vs-absent-ids-and-filters-answer-empty ec2-pip-traj-secondary-ip-request-mistakes
Issue-Shape-Id: com.amazonaws.ec2#AmazonEC2
Issue-Key: ec2|DescribeSecurityGroups|4xx->4xx|$.Response.Errors.Error.Code
Issue-Key: ec2|DescribeSecurityGroups|4xx->4xx|$.Response.Errors.Error.Message
Issue-Key: ec2|UnassignPrivateIpAddresses|4xx->4xx|$.Response.Errors.Error.Message
Issue-Commit: 97617084dc08820c199a20ca08f1c2c17ed2605b

# EC2 refusals answer the wrong error code and non-AWS message text on presigned describe and ENI unassign paths

> _Note: this issue was identified against the code base at commit `97617084dc08820c199a20ca08f1c2c17ed2605b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeSecurityGroups

## Description
Two refusal paths diverge: one is classified as an unknown action instead of being dispatched and validated, the other is worded in the emulator's own words. Both replay keys are net-new — the open issues 20261127T205235Z-ec2-unsigned-and-presigned-query-requests-answer-a.md and 20261127T205235Z-ec2-refusal-classifications-and-messages-diverge-on-identifier.md cover neighbouring faults but carry neither step. 2 causes.

Cause 1 of 2: a presigned/unsigned query request is refused as an unknown action instead of being dispatched (fixture ec2-unsigned-and-presigned-describe-requests, step task#3; the same cluster also covers ec2-usg-traj-malformed-vs-absent-ids-and-filters-answer-empty#task#3).
AWS: for the EC2 query protocol the Action is read from the request's query string as well as from a form-encoded body, so a presigned/unsigned GET carrying Action=DescribeSecurityGroups is dispatched to DescribeSecurityGroups and then validated. The recording shows the dispatched outcome: HTTP 400 with the XML error envelope, Code 'InvalidGroupId.Malformed' and Message 'Invalid id: "<group-id>"' — fixed text 'Invalid id: ' followed by the offending GroupId from the request in double quotes (here sg-0123456789abcdef0).
Emulator: HTTP 400 with Code 'InvalidAction' and Message 'unknown action: request is missing the `Action` field' — the action is never resolved, so the group-id validation never runs.
Why: every presigned/unsigned EC2 query request is refused as if it named no operation; a client exercising presigned URLs (or any GET-style query request) can never reach the operation, and the refusal it does get is a different error class (InvalidAction, not an id-validation error), so error handling keyed on InvalidGroupId.Malformed never fires.
Fix: the EC2 query request dispatcher / action resolution (it must read Action from the query string, not only the body) and then DescribeSecurityGroups' group-id validation, which must emit InvalidGroupId.Malformed with the AWS message template.

Cause 2 of 2: UnassignPrivateIpAddresses re-words the primary-IP refusal (fixture ec2-pip-traj-secondary-ip-request-mistakes, step task#7).
AWS: HTTP 400 with the InvalidParameterValue class (the emulator already matches the code) and Message 'Value (<privateIpAddress>) for parameter privateIpAddress is invalid. The primary IP address of an interface cannot be unassigned.' — the fixed text is 'Value (' ... ') for parameter privateIpAddress is invalid. The primary IP address of an interface cannot be unassigned.' and the only variable part is the private IP address taken from the request (here 10.240.1.10). The interface id is not part of the message.
Emulator: Message 'The primary IP address of interface <eni-id> cannot be unassigned' — AWS's 'Value (...) for parameter ... is invalid.' prefix is dropped, the sentence is rewritten, the final period is missing and an interface id from state is substituted for the request's IP value.
Why: a client that matches on the AWS message (or surfaces it to a user) sees text AWS never produces and cannot tell which parameter value was rejected.
Fix: the UnassignPrivateIpAddresses validation path's error message construction.

Traces: cause 1 in Issue-Trace/Issue-Step, cause 2 in trace_ids.

## Evidence
Cause 1 (ec2-unsigned-and-presigned-describe-requests#task#3, status 400 vs 400; cluster also covers ec2-usg-traj-malformed-vs-absent-ids-and-filters-answer-empty#task#3):
$.Response.Errors.Error.Code: expected 'InvalidGroupId.Malformed', got 'InvalidAction'
$.Response.Errors.Error.Message: expected 'Invalid id: "sg-0123456789abcdef0"', got 'unknown action: request is missing the `Action` field'

Cause 2 (ec2-pip-traj-secondary-ip-request-mistakes#task#7, status 400 vs 400):
$.Response.Errors.Error.Message: expected 'Value (10.240.1.10) for parameter privateIpAddress is invalid. The primary IP address of an interface cannot be unassigned.', got 'The primary IP address of interface eni-000000000000000ea cannot be unassigned' (Code matched)

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Replay fixture ec2-unsigned-and-presigned-describe-requests step task#3 — a presigned/unsigned query request naming Action=DescribeSecurityGroups with a GroupId the recording refuses: the emulator answers InvalidAction instead of InvalidGroupId.Malformed.
3. Replay fixture ec2-pip-traj-secondary-ip-request-mistakes step task#7 — UnassignPrivateIpAddresses naming the interface's primary private IP: compare the Message against the recorded 'Value (<ip>) for parameter privateIpAddress is invalid. ...' wording.
