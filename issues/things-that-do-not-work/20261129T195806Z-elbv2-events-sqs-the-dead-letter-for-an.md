Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: elbv2__events__sqs.xsvc-elbv2-1-unpermitted-queue-target-routes-event-to-dead-letter-queue
Issue-Key: elbv2__events__sqs.xsvc-elbv2-1-unpermitted-queue-target-routes-event-to-dead-letter-queue|run#21|AssertionError|assert attrs.get("ERROR_CODE") == "NO_PERMISSIONS", (
Issue-Commit: 1fef46d5cda2585937607d7c6bc451b26531744d

# elbv2__events__sqs: the dead letter for an SQS target whose queue policy grants EventBridge nothing is classified NO_RESOURCE/NonExistentQueue instead of NO_PERMISSIONS (1 cause)

> _Note: this issue was identified against the code base at commit `1fef46d5cda2585937607d7c6bc451b26531744d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutTargets

## Description
One net-new root cause, grounded in the single failing check the suite lists under `elbv2__events__sqs`.

Follow-up to fixed issue 20261115T153528Z-elbv2-events-sqs-an-eventbridge-sqs-target-with.md, which was grounded in this very check: that issue reported an INCOHERENT dead-letter pair (ERROR_CODE='NO_RESOURCE' next to a 403 AccessDenied ERROR_MESSAGE) and asked only that the two attributes be filled from one refusal. The pair is now coherent, but the class chosen is the one AWS does not use for this scenario, so the check still fails on exactly the same assertion. This is not a refusal of the check's own call — every EventBridge/SQS/elbv2 call in the check succeeded — so it is filed as the remaining fidelity gap rather than a reopened refusal.

Cause 1 of 1: when an EventBridge rule target is an SQS queue whose resource policy grants events.amazonaws.com nothing, the dead-letter copy written to that target's DeadLetterConfig queue is stamped ERROR_CODE='NO_RESOURCE' with SQS's not-found sentence as ERROR_MESSAGE, where the recording for this scenario shows ERROR_CODE='NO_PERMISSIONS' with the authorization-refusal sentence. Failing check: elbv2__events__sqs.xsvc-elbv2-1-unpermitted-queue-target-routes-event-to-dead-letter-queue.

AWS: recorded behavior only — EventBridge's dead-letter message attributes are not modelled anywhere. Smithy (services/service-com-amazonaws-eventbridge-awsevents): Target.DeadLetterConfig is documented only as "The DeadLetterConfig that defines the target queue to send dead-letter queue events to" and DeadLetterConfig.Arn as "The ARN of the SQS queue specified as the target for the dead-letter queue"; no shape enumerates ERROR_CODE's tokens, so the tokens are recorded behavior. The recording behind this check shows that an SQS target queue that EXISTS but authorizes events.amazonaws.com for nothing is dead-lettered with ERROR_CODE='NO_PERMISSIONS' — a fixed enumerated token with nothing taken from the request — paired with the authorization-refusal ERROR_MESSAGE sentence in that same class (HTTP 403, error code AccessDenied, naming sqs:SendMessage and the target queue ARN, with the Request ID the only per-call part), alongside RULE_ARN and TARGET_ARN naming the failing delivery's rule and target (values from state) and a body that is the original event verbatim (same `source` and `detail-type`). The invariant AWS keeps in this family is that the code and the message name the SAME class: NO_PERMISSIONS goes with the 403/AccessDenied refusal, NO_RESOURCE goes with SQS's own 'The specified queue does not exist or you do not have access to it. (Service: AmazonSQS; Status Code: 400; Error Code: AWS.SimpleQueueService.NonExistentQueue; Request ID: <id>; Proxy: null)' (all fixed text, Request ID per call). The requirement is the classification rule, not any recorded ARN, queue name, rule name or request id from a single run.

Emulator: the dead letter does arrive on the DeadLetterConfig queue with the correct TARGET_ARN and RULE_ARN (both asserted and matched before the failure), and the code/message pair is now internally consistent — but it is the WRONG class: ERROR_CODE='NO_RESOURCE' with ERROR_MESSAGE='The specified queue does not exist or you do not have access to it. (Service: AmazonSQS; Status Code: 400; Error Code: AWS.SimpleQueueService.NonExistentQueue; Request ID: <id>; Proxy: null)'. The emulator therefore reports a queue that does not exist for a queue it has just created, left policy-less, and which the check then repairs with SetQueueAttributes and successfully delivers to. The check stops on the ERROR_CODE assertion, so the no-leak assertion on the unpermitted queue and the post-repair redelivery leg were not reached in this run.

Why: ERROR_CODE is the only machine-readable field telling an operator or a redrive tool why a delivery failed. A consumer branching on NO_PERMISSIONS to point at the missing AWS::SQS::QueuePolicy — the commonest EventBridge→SQS misconfiguration — never fires, while a consumer branching on NO_RESOURCE deletes a stale target or stops redriving against a queue that in fact exists and is one SetQueueAttributes away from working. Anything that greps ERROR_MESSAGE for the AccessDenied/403 pair to confirm the permission class finds the opposite sentence.

Fix: the EventBridge target-delivery failure classifier that fills the dead-letter ERROR_CODE/ERROR_MESSAGE attributes, together with the SQS SendMessage authorization refusal it consumes — an unauthorized send must surface as the 403 AccessDenied refusal and be classified NO_PERMISSIONS, while a genuinely absent queue must surface as 400 AWS.SimpleQueueService.NonExistentQueue and be classified NO_RESOURCE. CAUTION for the fixer: this classifier has been flipped before and must not be flipped back globally. Three open issues ask for the OPPOSITE direction for OTHER checks and do not carry this check's replay key: 20261127T024328Z-events-an-sqs-target-whose-queue-policy-does.md, 20261127T024328Z-cloudwatch-events-sqs-the-dead-letter-for-an.md and (historically) 20261111T033241Z / 20261114T222509Z. If the two directions are genuinely scenario-dependent, the discriminator must be sought in this scenario's inputs — a CloudTrail-derived 'AWS API Call via CloudTrail' envelope on the default bus (source aws.elasticloadbalancing, detail.eventName CreateTargetGroup), a target with RetryPolicy MaximumRetryAttempts=0/MaximumEventAgeInSeconds=60, and a permitted sibling target on the same rule — and not in the queue-policy evaluation itself; a blanket flip will re-break those checks.

Traces: elbv2__events__sqs.xsvc-elbv2-1-unpermitted-queue-target-routes-event-to-dead-letter-queue (assertion at check line 353).

## Evidence
Failing check elbv2__events__sqs.xsvc-elbv2-1-unpermitted-queue-target-routes-event-to-dead-letter-queue — verdict mismatch, check line 353:
  assert attrs.get("ERROR_CODE") == "NO_PERMISSIONS", (
  AssertionError: DLQ ERROR_CODE: expected 'NO_PERMISSIONS', actual 'NO_RESOURCE' (all: {'ERROR_CODE': 'NO_RESOURCE', 'ERROR_MESSAGE': 'The specified queue does not exist or you do not have access to it. (Service: AmazonSQS; Status Code: 400; Error Code: AWS.SimpleQueueService.NonExistentQueue; Request ID: <id>; Proxy: null)', 'RULE_ARN': 'arn:aws:events:<region>:<acct>:rule/<rule>', 'TARGET_ARN': 'arn:aws:sqs:<region>:<acct>:<noperm queue>'})

Per dead-letter message attribute (ReceiveMessage on the DeadLetterConfig queue with MessageAttributeNames=['All']) for a target queue that exists but whose policy authorizes events.amazonaws.com for nothing:
  expected ERROR_CODE    = 'NO_PERMISSIONS' — fixed enumerated token, nothing from the request
  actual   ERROR_CODE    = 'NO_RESOURCE'
  expected ERROR_MESSAGE = the authorization-refusal sentence of that class: fixed text 'User: events.amazonaws.com is not authorized to perform: sqs:SendMessage on resource: <queue ARN> because no resource-based policy allows the sqs:SendMessage action (Service: AmazonSQS; Status Code: 403; Error Code: AccessDenied; Request ID: <id>; Proxy: null)' — fixed text except the target queue ARN (from state) and the per-call Request ID
  actual   ERROR_MESSAGE = 'The specified queue does not exist or you do not have access to it. (Service: AmazonSQS; Status Code: 400; Error Code: AWS.SimpleQueueService.NonExistentQueue; Request ID: <id>; Proxy: null)' — the NO_RESOURCE-class sentence, i.e. status 400 / AWS.SimpleQueueService.NonExistentQueue where AWS reports 403 / AccessDenied for this scenario
  TARGET_ARN / RULE_ARN: matched (per-run values; the requirement is only that they name the unpermitted target and the rule of the failed delivery)

Everything before the ERROR_CODE attribute matched: the CloudTrail→EventBridge channel was proven live with an unrelated sqs:TagQueue control event, elbv2 CreateTargetGroup was delivered to the rule's PERMITTED sibling target, and a dead-letter copy of the same CreateTargetGroup envelope reached the DLQ with the right TARGET_ARN and RULE_ARN. Queue names, rule name, ARNs, account, region and request id in the quoted attributes are per-run values and are not part of the requirement.

## Steps to Reproduce
1. Create a single-region CloudTrail trail logging management events to an S3 bucket and StartLogging; confirm GetTrailStatus IsLogging is true.
2. CreateQueue three times: a target queue left with NO resource policy, a dead-letter queue, and a permitted sibling queue. SetQueueAttributes a Policy allowing Principal {Service: events.amazonaws.com} sqs:SendMessage (Condition ArnEquals aws:SourceArn = the rule ARN) on the DLQ and the permitted queue ONLY; leave the target queue policy-less.
3. PutRule on the default bus with EventPattern {"source":["aws.elasticloadbalancing"],"detail-type":["AWS API Call via CloudTrail"],"detail":{"eventSource":["elasticloadbalancing.amazonaws.com"],"eventName":["CreateTargetGroup"]}}, State ENABLED.
4. PutTargets with two targets: {Id:'noperm', Arn: the policy-less queue, DeadLetterConfig {Arn: the DLQ}, RetryPolicy {MaximumRetryAttempts: 0, MaximumEventAgeInSeconds: 60}} and {Id:'permitted', Arn: the permitted queue}. FailedEntryCount must be 0.
5. Call elbv2 CreateTargetGroup (Protocol HTTP, Port 80, TargetType instance, in a throwaway VPC) so a CloudTrail-derived event is published.
6. ReceiveMessage on the permitted sibling queue — the CreateTargetGroup envelope arrives (matches today).
7. ReceiveMessage on the DLQ with MessageAttributeNames=['All'].
   Expected: ERROR_CODE='NO_PERMISSIONS' with the 403/AccessDenied ERROR_MESSAGE of that class, TARGET_ARN = the policy-less queue, RULE_ARN = the rule, and a body that is the original event (source aws.elasticloadbalancing, detail-type 'AWS API Call via CloudTrail').
   Emulator: ERROR_CODE='NO_RESOURCE' with SQS's 400 AWS.SimpleQueueService.NonExistentQueue sentence.
8. ReceiveMessage on the policy-less target queue — it must hold nothing.
9. SetQueueAttributes granting that queue events.amazonaws.com sqs:SendMessage for this rule and re-issue CreateTargetGroup — the same queue must now receive the event, proving it existed and was addressed correctly all along and that only the missing permission suppressed delivery (so NO_RESOURCE cannot be the right class).
