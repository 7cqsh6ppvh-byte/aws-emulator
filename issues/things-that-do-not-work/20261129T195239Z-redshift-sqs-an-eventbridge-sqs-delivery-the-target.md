Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: redshift__sqs.cfn-deploy-redshift-sqs-queue-policy-negative redshift__sqs.sqs-dead-letter-queue-captures-failed-eventbridge-delivery-positive
Issue-Key: redshift__sqs.cfn-deploy-redshift-sqs-queue-policy-negative|run#13|AssertionError|assert error_code == "NO_PERMISSIONS", f"unexpected DLQ error code: {error_code!r}"
Issue-Key: redshift__sqs.sqs-dead-letter-queue-captures-failed-eventbridge-delivery-positive|run#17|AssertionError|assert error_code == "NO_PERMISSIONS", (
Issue-Commit: 3ed6e73ad0f66bad827d2809553532a68891edfa

# redshift__sqs: an EventBridge→SQS delivery the target queue's resource policy does not authorize is dead-lettered with ERROR_CODE=NO_RESOURCE instead of NO_PERMISSIONS

> _Note: this issue was identified against the code base at commit `3ed6e73ad0f66bad827d2809553532a68891edfa`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutEvents

## Description
One net-new root cause, grounded in the two failing checks the suite lists under `redshift__sqs` that are not already owned by an open issue.

Cause 1 of 1: when an EventBridge rule's SQS target refuses the delivery because the destination queue's resource policy does not authorize that rule (no policy at all, or an Allow for events.amazonaws.com whose ArnEquals aws:SourceArn condition names a DIFFERENT rule), the dead letter the target's DeadLetterConfig queue receives carries the message attribute ERROR_CODE='NO_RESOURCE'. Both of these recordings require the fixed token 'NO_PERMISSIONS' on that attribute. Failing checks: redshift__sqs.cfn-deploy-redshift-sqs-queue-policy-negative and redshift__sqs.sqs-dead-letter-queue-captures-failed-eventbridge-delivery-positive.

AWS: recorded behavior only — EventBridge's dead-letter message attributes (ERROR_CODE, ERROR_MESSAGE, RULE_ARN, TARGET_ARN) are not in any Smithy model, and nothing in the eventbridge or sqs model constrains their values. What these two recordings show is: the event IS dead-lettered exactly once to the target's DeadLetterConfig queue, the dead letter's body is the original event envelope (so body.detail still carries the request's own detail payload), RULE_ARN is the failing rule's ARN from state, TARGET_ARN the refusing queue's ARN from state, and ERROR_CODE is the fixed token `NO_PERMISSIONS` — 'NO_PERMISSIONS' and 'NO_RESOURCE' are both fixed tokens, never values derived from the request. The event must not reach the unauthorized target queue, and once the queue policy is granted for the sending rule's ARN a subsequent matching event must be delivered to that same target (both checks assert this restore arm, proving the queue existed throughout and that only authorization was missing). For reference, Smithy (sqs) SendMessage models no AccessDenied at all: InvalidAddress (404), InvalidMessageContents (400), InvalidSecurity (403), the KMS.* family (400/403), QueueDoesNotExist (httpError 400, awsQueryError code `AWS.SimpleQueueService.NonExistentQueue`), RequestThrottled (403), UnsupportedOperation (400) — so the classifier cannot be derived from a modeled SendMessage error alone and must follow what the delivery path actually observed.

Emulator: the dead letter arrives on the DLQ (count, body token and RULE_ARN all satisfy the checks), but its ERROR_CODE attribute is the token 'NO_RESOURCE'. Both checks stop at that one attribute: `AssertionError: unexpected DLQ error code: 'NO_RESOURCE'` and `AssertionError: expected ERROR_CODE=NO_PERMISSIONS (missing SQS resource policy), got 'NO_RESOURCE'`.

Why: ERROR_CODE is the only field an operator or a redrive tool branches on to decide whether a failed delivery is a missing/renamed target (NO_RESOURCE — nothing to repair but the wiring) or an authorization gap the queue policy can close (NO_PERMISSIONS). A consumer keyed on NO_PERMISSIONS for the commonest EventBridge→SQS misconfiguration never fires, and tooling that counts NO_RESOURCE dead letters as missing targets reports a target that in fact exists and is reachable.

Fix: the EventBridge target-delivery failure path that classifies a failed SQS send and fills the dead-letter ERROR_CODE/ERROR_MESSAGE attributes (not the DLQ write itself — delivery, count, body and RULE_ARN are already right). IMPORTANT for whoever picks this up: do NOT simply flip the token globally. Open issues 20261127T024328Z-events-an-sqs-target-whose-queue-policy-does.md and 20261127T024328Z-cloudwatch-events-sqs-the-dead-letter-for-an.md report the OPPOSITE direction (ERROR_CODE='NO_PERMISSIONS' served where their recordings require 'NO_RESOURCE') for checks under `events` and `cloudwatch__events__sqs`; neither carries either replay key below, so these two instances are net-new and open. Taken together, the corpus requires a discriminator on this path rather than one constant token, and a fix must leave all four checks passing — re-replay the two keys in trace_ids here plus the keys named in those two issues before submitting.

Traces: redshift__sqs.cfn-deploy-redshift-sqs-queue-policy-negative (assertion at check line 55, CloudFormation-deployed rule/queue/QueuePolicy variant where QueueBadPolicy is scoped to RuleGood's ARN) and redshift__sqs.sqs-dead-letter-queue-captures-failed-eventbridge-delivery-positive (assertion at check line 61, API-created rule with a policy-less target queue).

## Evidence
redshift__sqs.cfn-deploy-redshift-sqs-queue-policy-negative, check line 55:
  assert error_code == "NO_PERMISSIONS", f"unexpected DLQ error code: {error_code!r}"
  AssertionError: unexpected DLQ error code: 'NO_RESOURCE'

redshift__sqs.sqs-dead-letter-queue-captures-failed-eventbridge-delivery-positive, check line 61:
  assert error_code == "NO_PERMISSIONS", (...)
  AssertionError: expected ERROR_CODE=NO_PERMISSIONS (missing SQS resource policy), got 'NO_RESOURCE'

Expected dead letter for an EventBridge→SQS delivery the target queue's policy does not authorize:
  ERROR_CODE = 'NO_PERMISSIONS'   (fixed token)
  RULE_ARN   = the failing rule's ARN from state
  TARGET_ARN = the refusing queue's ARN from state
  Body       = the original event envelope (detail still carries the request's payload)
  exactly one dead letter; the unauthorized target queue receives nothing; after SetQueueAttributes/UpdateStack grants events.amazonaws.com sqs:SendMessage with ArnEquals aws:SourceArn = the sending rule's ARN, a new matching event IS delivered to that target.
Actual:
  ERROR_CODE = 'NO_RESOURCE' (everything else above was satisfied up to the assertion; the later arms of both checks were never graded because they stop here).

Two distinct wirings produce it, so it is one classifier and not a template quirk:
  (a) CFN stack with QueueBad + QueueBadPolicy whose only Allow is conditioned on ArnEquals aws:SourceArn = RuleGood's ARN, while RuleBad is the sender;
  (b) API-created rule whose target queue was never given any policy (its DLQ was).

Smithy (sqs) SendMessage errors, for the classifier's reference: InvalidAddress(404), InvalidMessageContents(400), InvalidSecurity(403), KMS.*(400/403), QueueDoesNotExist(400, awsQueryError AWS.SimpleQueueService.NonExistentQueue), RequestThrottled(403), UnsupportedOperation(400) — no AccessDenied is modeled on SendMessage.

## Steps to Reproduce
Variant (b), the smaller one:
1. CreateQueue twice: a DLQ and a target queue. Read both QueueArn values.
2. PutRule an ENABLED rule on a custom pattern, e.g. {"source": ["sim2real.dlqtest"], "detail-type": ["DLQ Capture Test"]}.
3. SetQueueAttributes on the DLQ only, with a Policy allowing Principal {"Service": "events.amazonaws.com"} sqs:SendMessage conditioned on ArnEquals aws:SourceArn = the rule's ARN. Leave the target queue with NO policy.
4. PutTargets the target queue with DeadLetterConfig.Arn = the DLQ ARN and RetryPolicy {MaximumRetryAttempts: 0, MaximumEventAgeInSeconds: 60}.
5. PutEvents one matching entry carrying a unique token in Detail.
6. ReceiveMessage the DLQ with MessageAttributeNames=['All'].
   Expected: one message, Body's detail carrying the token, RULE_ARN = the rule ARN, ERROR_CODE = 'NO_PERMISSIONS'.
   Emulator: the message arrives with ERROR_CODE = 'NO_RESOURCE'.
7. (Also required by the check, never reached) SetQueueAttributes the same policy on the target queue, PutEvents a second matching entry, and ReceiveMessage the TARGET queue — it must now be delivered.

Variant (a): CreateStack with QueueGood/QueueBad/Dlq (AWS::SQS::Queue), RuleGood/RuleBad (AWS::Events::Rule, RuleBad's target carrying DeadLetterConfig.Arn = Dlq), and three AWS::SQS::QueuePolicy resources where QueueBadPolicy's only Allow is conditioned on ArnEquals aws:SourceArn = RuleGood's ARN; PutEvents an entry matching RuleBad, then read the Dlq message's ERROR_CODE. Same divergence.
