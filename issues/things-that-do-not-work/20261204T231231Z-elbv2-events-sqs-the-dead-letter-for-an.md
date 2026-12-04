Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: elbv2__events__sqs.xsvc-elbv2-1-unpermitted-queue-target-routes-event-to-dead-letter-queue
Issue-Key: elbv2__events__sqs.xsvc-elbv2-1-unpermitted-queue-target-routes-event-to-dead-letter-queue|run#21|AssertionError|assert attrs.get("ERROR_CODE") == "NO_PERMISSIONS", (
Issue-Commit: 2e4bbdf68910a1d093c7e9356a1e509e4df98fb0

# elbv2__events__sqs: the dead letter for an SQS target whose queue policy authorizes events.amazonaws.com nothing is stamped ERROR_CODE=NO_RESOURCE / SQS NonExistentQueue, not NO_PERMISSIONS

> _Note: this issue was identified against the code base at commit `2e4bbdf68910a1d093c7e9356a1e509e4df98fb0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutEvents

## Description
One net-new root cause, grounded in one failing check the suite lists under `elbv2__events__sqs`.

Cause 1 of 1: when an EventBridge rule has an SQS target whose resource policy grants events.amazonaws.com nothing, the dead letter EventBridge writes to the target's DeadLetterConfig queue is classified as a MISSING RESOURCE instead of a PERMISSION failure. Failing check: elbv2__events__sqs.xsvc-elbv2-1-unpermitted-queue-target-routes-event-to-dead-letter-queue.

AWS: EventBridge assumes no role for an SQS target — the send is authorized solely by the destination queue's resource policy — and the dead letter records why the delivery failed. Smithy (eventbridge): `Target$DeadLetterConfig` / `DeadLetterConfig$Arn` — "Configuration details of the Amazon SQS queue for EventBridge to use as a dead-letter queue (DLQ)" (doc points at eb-rule-event-delivery.html#eb-rule-dlq). The dead-letter message attributes themselves are NOT modelled, so their values are recorded behavior only. This recording requires, for a target queue that exists but authorizes the service nothing: ERROR_CODE = the fixed token `NO_PERMISSIONS` (the permission class; `NO_RESOURCE` is the class AWS uses for a target that does not exist), ERROR_MESSAGE = the refusal the target service returned for the unauthorized send, and RULE_ARN / TARGET_ARN = the failing delivery's rule and target ARNs taken from state (per-run values, not part of the requirement). The check's own repair leg proves the queue existed throughout: after SetQueueAttributes grants that rule `sqs:SendMessage`, the same call's event is delivered to the same queue. Smithy (sqs) SendMessage models QueueDoesNotExist with awsQueryError code `AWS.SimpleQueueService.NonExistentQueue` and httpError 400 — i.e. the not-found class — so attributing this failure to that error code reports a queue that is not missing as missing.

Emulator: the dead letter arrives and RULE_ARN / TARGET_ARN are correct, but the attributes carry ERROR_CODE `NO_RESOURCE` and ERROR_MESSAGE `The specified queue does not exist or you do not have access to it. (Service: AmazonSQS; Status Code: 400; Error Code: AWS.SimpleQueueService.NonExistentQueue; Request ID: <id>; Proxy: null)` — in that sentence every word plus the parenthesised Service / Status Code / Error Code / Proxy fields are fixed text and only `<id>` is a per-run request id. Observed attribute set: {'RULE_ARN': <rule arn>, 'TARGET_ARN': <unpermitted queue arn>, 'ERROR_CODE': 'NO_RESOURCE', 'ERROR_MESSAGE': the sentence above}.

Why: ERROR_CODE and ERROR_MESSAGE are the only fields that tell an operator or an automated redrive tool why a delivery failed. A consumer that branches on `NO_PERMISSIONS` — the signal for "grant the queue policy" — never fires, and one that branches on `NO_RESOURCE` is sent to recreate a queue that exists and is correctly addressed, so triage, alarming and redrive all take the wrong branch for the commonest EventBridge→SQS misconfiguration.

CONFLICT a fixer must resolve before changing anything (do NOT flip the classifier globally): two open issues require the OPPOSITE pair for other checks of the same misconfiguration — `20261127T024328Z-events-an-sqs-target-whose-queue-policy-does.md` and `20261115T165311Z-events-the-eventbridge-sqs-target-dead-letter-error.md` state that AWS answers ERROR_CODE `NO_RESOURCE` with exactly the NonExistentQueue sentence the emulator now emits (checks events.queue-policy-deny-and-missing-allow-both-dead-letter-as-no-resource-without-retries and events.deploy-cfn-target-dead-letter-config-captures-undeliverable-events-until-a-stack-update-adds-the-queue-policy), and the emulator now answers that pair unconditionally — which is why this check fails. Neither of those issues carries this check's replay key, so this divergence is open and reported here. Hypothesis (neither the model nor these recordings state it): the classification tracks which refusal the send path actually produced, so a discriminator between these recordings is needed — this check's shape differs in that the event is a CloudTrail-sourced `AWS API Call via CloudTrail` event on the default bus, the unpermitted target carries RetryPolicy {MaximumRetryAttempts: 0, MaximumEventAgeInSeconds: 60} plus DeadLetterConfig, a permitted sibling target on the same rule receives the event, and the target queue was created with no resource policy at all. Flipping the single global classifier will simply move the failure to the two checks named above.

Fix: EventBridge's target-delivery failure path that classifies a failed send and fills the dead-letter ERROR_CODE / ERROR_MESSAGE attributes, together with the SQS SendMessage authorization refusal it records (the EventBridge rule-target delivery component and SQS's SendMessage authorization check, not the DLQ transport — RULE_ARN, TARGET_ARN, the body and the dead-letter itself are already right).

Traces: elbv2__events__sqs.xsvc-elbv2-1-unpermitted-queue-target-routes-event-to-dead-letter-queue (assertion at check line 353).

## Evidence
Failing check elbv2__events__sqs.xsvc-elbv2-1-unpermitted-queue-target-routes-event-to-dead-letter-queue, line 353:
  assert attrs.get("ERROR_CODE") == "NO_PERMISSIONS", (...)
  AssertionError: DLQ ERROR_CODE: expected 'NO_PERMISSIONS', actual 'NO_RESOURCE' (all: {'RULE_ARN': 'arn:aws:events:<region>:<account>:rule/<rule name>', 'ERROR_MESSAGE': 'The specified queue does not exist or you do not have access to it. (Service: AmazonSQS; Status Code: 400; Error Code: AWS.SimpleQueueService.NonExistentQueue; Request ID: <id>; Proxy: null)', 'TARGET_ARN': 'arn:aws:sqs:<region>:<account>:<unpermitted queue>', 'ERROR_CODE': 'NO_RESOURCE'})
(the rule ARN, queue ARNs and Request ID shown are per-run values; the recorded run had rule/sim2real-xsvc-elb-rule-<id> and queue sim2real-xsvc-elb-noperm-<id>)

Expected dead-letter message attributes for a rule target queue that exists and whose policy grants events.amazonaws.com nothing:
  ERROR_CODE    = 'NO_PERMISSIONS'  (fixed token)
  ERROR_MESSAGE = the refusal the unauthorized sqs:SendMessage produced
  RULE_ARN / TARGET_ARN = the failing rule's and target's ARNs from state
Actual:
  ERROR_CODE    = 'NO_RESOURCE'
  ERROR_MESSAGE = 'The specified queue does not exist or you do not have access to it. (Service: AmazonSQS; Status Code: 400; Error Code: AWS.SimpleQueueService.NonExistentQueue; Request ID: <id>; Proxy: null)'  (all fixed text except the per-run Request ID)
  RULE_ARN / TARGET_ARN = correct

The queue is not missing: the check's final leg grants the queue policy and the same CreateTargetGroup event is then delivered to that very queue, and the earlier assertions on TARGET_ARN and RULE_ARN passed.

Smithy (sqs) SendMessage errors: InvalidAddress(404), InvalidMessageContents(400), InvalidSecurity(403), the KMS.* family, QueueDoesNotExist(400, awsQueryError 'AWS.SimpleQueueService.NonExistentQueue'), RequestThrottled(403), UnsupportedOperation(400).
Smithy (eventbridge) DeadLetterConfig$Arn: "The ARN of the SQS queue specified as the target for the dead-letter queue." The DLQ message attributes are unmodelled — recorded behavior only.

## Steps to Reproduce
1. Start a CloudTrail trail for the account so management events reach EventBridge, and prove the channel live with an unrelated control event (the check uses sqs:TagQueue through its own rule/queue).
2. CreateQueue three times: `noperm` (the rule target, deliberately left with NO resource policy), `dlq` and `permitted`; grant `dlq` and `permitted` a policy allowing the rule's ARN to sqs:SendMessage.
3. PutRule on the default bus with pattern {"source": ["aws.elasticloadbalancing"], "detail-type": ["AWS API Call via CloudTrail"], "detail": {"eventSource": ["elasticloadbalancing.amazonaws.com"], "eventName": ["CreateTargetGroup"]}}; PutTargets with two targets: {Id: noperm, Arn: <noperm queue arn>, DeadLetterConfig: {Arn: <dlq arn>}, RetryPolicy: {MaximumRetryAttempts: 0, MaximumEventAgeInSeconds: 60}} and {Id: permitted, Arn: <permitted queue arn>}.
4. elbv2 CreateTargetGroup so the CloudTrail event is published; confirm the permitted sibling target receives it.
5. ReceiveMessage the DLQ with MessageAttributeNames=['All'] and read the dead letter's message attributes.
   Expected: ERROR_CODE='NO_PERMISSIONS' with the unauthorized-send refusal in ERROR_MESSAGE, and RULE_ARN/TARGET_ARN naming the rule and the unpermitted target.
   Emulator: ERROR_CODE='NO_RESOURCE' with 'The specified queue does not exist or you do not have access to it. (Service: AmazonSQS; Status Code: 400; Error Code: AWS.SimpleQueueService.NonExistentQueue; Request ID: <id>; Proxy: null)'.
6. Confirm the unpermitted queue itself received nothing, then SetQueueAttributes granting the rule sqs:SendMessage and re-issue CreateTargetGroup — the same queue now receives the event, proving it existed and was addressed correctly all along.
