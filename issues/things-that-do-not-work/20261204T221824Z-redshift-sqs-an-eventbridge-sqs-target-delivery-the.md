Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: redshift__sqs.sqs-dead-letter-queue-captures-failed-eventbridge-delivery-positive redshift__sqs.cfn-deploy-redshift-sqs-queue-policy-negative
Issue-Key: redshift__sqs.sqs-dead-letter-queue-captures-failed-eventbridge-delivery-positive|run#17|AssertionError|assert error_code == "NO_PERMISSIONS", (
Issue-Key: redshift__sqs.cfn-deploy-redshift-sqs-queue-policy-negative|run#13|AssertionError|assert error_code == "NO_PERMISSIONS", f"unexpected DLQ error code: {error_code!r}"
Issue-Commit: d439c129db06701b62b632cefd3926a964f3ab22

# redshift__sqs: an EventBridge SQS-target delivery the queue's resource policy does not authorize dead-letters with ERROR_CODE='NO_RESOURCE' instead of 'NO_PERMISSIONS'

> _Note: this issue was identified against the code base at commit `d439c129db06701b62b632cefd3926a964f3ab22`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutEvents

## Description
One net-new root cause, grounded in the two failing checks the suite lists under `redshift__sqs` that are not already owned by an open issue.

Cause 1 of 1: when an EventBridge rule target is an SQS queue whose resource policy does not authorize the sending rule, the event IS dead-lettered, but the dead letter's ERROR_CODE message attribute carries the token `NO_RESOURCE` where AWS classifies this failure class `NO_PERMISSIONS`. Failing checks: redshift__sqs.sqs-dead-letter-queue-captures-failed-eventbridge-delivery-positive (target queue created with no Policy attribute at all) and redshift__sqs.cfn-deploy-redshift-sqs-queue-policy-negative (target queue carries an AWS::SQS::QueuePolicy whose ArnEquals aws:SourceArn condition names a DIFFERENT rule's ARN, so the actual sender is unauthorized). Both arms — "no policy" and "policy present but scoped to another SourceArn" — reach the same classifier and both are misclassified identically, so they are one cause.

AWS: EventBridge assumes no role for an SQS target; the send is authorized solely by the destination queue's resource policy, and when the target cannot be written the event goes to the target's DeadLetterConfig queue with EventBridge's failure metadata as SQS message attributes. The dead-letter attributes are NOT part of any Smithy model (neither eventbridge nor sqs models them), so their values are recorded behavior only: for a delivery refused by the destination queue's resource policy the recorded behavior is ERROR_CODE = the fixed token `NO_PERMISSIONS`, with RULE_ARN and TARGET_ARN carrying the failing rule's and target's ARNs taken from state, and the original event as the message Body (its `detail` preserved verbatim). Smithy (sqs) SendMessage models these errors only: InvalidAddress(404), InvalidMessageContents(400), InvalidSecurity(403, awsQueryError InvalidSecurity), the KMS.* family(400/403), QueueDoesNotExist(400, awsQueryError AWS.SimpleQueueService.NonExistentQueue), RequestThrottled(403), UnsupportedOperation(400, awsQueryError AWS.SimpleQueueService.UnsupportedOperation) — cited here because the emulator's `NO_RESOURCE` token is the not-found classification, and the queue in both checks demonstrably exists: the same queue URL is written successfully in the same check once the policy is granted (positive check) or on the correctly-scoped sibling queue in the same stack (negative check). A not-found classification for an existing queue is wrong whichever refusal the send returned.

Emulator: the dead letter arrives on the DLQ with the right Body and RULE_ARN, but ERROR_CODE = 'NO_RESOURCE'. Both checks assert ERROR_CODE == 'NO_PERMISSIONS' and both fail with AssertionError reporting 'NO_RESOURCE'.

Why: ERROR_CODE is the only field that tells an operator or a redrive tool WHY a delivery failed. A consumer that branches on NO_PERMISSIONS — the documented symptom of the commonest EventBridge→SQS misconfiguration, a missing or mis-scoped queue policy — never fires, and one that reads NO_RESOURCE concludes the destination queue was deleted and goes looking for a resource that exists and is healthy. An operator chasing the wrong diagnosis never looks at the queue policy, which is the only broken thing.

Fix: the EventBridge target-delivery failure path that classifies a failed send and fills the dead-letter ERROR_CODE/ERROR_MESSAGE attributes, together with the SQS SendMessage authorization refusal it records. CAUTION — this classifier has flip-flopped: open issue 20261127T024328Z-events-an-sqs-target-whose-queue-policy-does.md (grounded in events.deploy-cfn-target-dead-letter-config-captures-undeliverable-events-until-a-stack-update-adds-the-queue-policy) asserts the OPPOSITE mapping (NO_RESOURCE for a policy-less SQS target), and fixed issues 20261103T130707Z-redshift-sqs-eventbridge-dead-letters-a-delivery-its.md, 20261120T050205Z-redshift-sqs-an-eventbridge-sqs-target-whose-queue.md and 20261120T233445Z-redshift-sqs-an-eventbridge-delivery-an-sqs-target.md each claimed this same NO_RESOURCE→NO_PERMISSIONS direction before. Neither of those open/fixed issues carries either of the two replay keys below, so this instance is reported here. Do not flip the classifier globally in either direction: resolve it so BOTH these redshift__sqs checks and the events check cited above pass, i.e. find the discriminator (which refusal the destination service actually returned for that delivery) rather than hard-coding one token, and re-replay both families.

Traces: redshift__sqs.sqs-dead-letter-queue-captures-failed-eventbridge-delivery-positive (assertion at check line 61) and redshift__sqs.cfn-deploy-redshift-sqs-queue-policy-negative (assertion at check line 55).

## Evidence
redshift__sqs.sqs-dead-letter-queue-captures-failed-eventbridge-delivery-positive, line 61:
  error_code = attrs.get("ERROR_CODE", {}).get("StringValue")
  assert error_code == "NO_PERMISSIONS", (f"expected ERROR_CODE=NO_PERMISSIONS (missing SQS resource policy), got {error_code!r}")
  AssertionError: expected ERROR_CODE=NO_PERMISSIONS (missing SQS resource policy), got 'NO_RESOURCE'

redshift__sqs.cfn-deploy-redshift-sqs-queue-policy-negative, line 55:
  assert error_code == "NO_PERMISSIONS", f"unexpected DLQ error code: {error_code!r}"
  AssertionError: unexpected DLQ error code: 'NO_RESOURCE'

Expected dead-letter message attributes for a delivery the target queue's resource policy does not authorize:
  ERROR_CODE = 'NO_PERMISSIONS'  (fixed token)
  RULE_ARN   = the failing rule's ARN from state
  TARGET_ARN = the failing target's ARN from state
  Body       = the original event envelope, detail preserved verbatim (both checks' Body/RULE_ARN assertions pass today)
Actual:
  ERROR_CODE = 'NO_RESOURCE'

The queue is NOT absent in either arm: in the positive check the identical kind of event is delivered successfully to the SAME queue URL once SetQueueAttributes grants the policy, and in the negative check the correctly-scoped sibling queue in the same stack receives its event. So the not-found classification is wrong independently of which refusal the send carried.

Smithy (sqs) SendMessage modeled errors: InvalidAddress(404), InvalidMessageContents(400), InvalidSecurity(403), KMS.*(400/403), QueueDoesNotExist(400, awsQueryError AWS.SimpleQueueService.NonExistentQueue), RequestThrottled(403), UnsupportedOperation(400). The EventBridge dead-letter attribute names and values are not modeled anywhere — recorded behavior only.

## Steps to Reproduce
Arm A (no queue policy at all):
1. CreateQueue twice: one DLQ and one target queue; leave the target queue with NO Policy attribute.
2. PutRule with an EventPattern matching a custom source, then SetQueueAttributes on the DLQ with a Policy allowing events.amazonaws.com sqs:SendMessage conditioned on ArnEquals aws:SourceArn = the rule ARN.
3. PutTargets with the target queue's ARN, DeadLetterConfig.Arn = the DLQ ARN and RetryPolicy {MaximumRetryAttempts: 0, MaximumEventAgeInSeconds: 60}.
4. PutEvents one entry matching the pattern.
5. ReceiveMessage the DLQ with MessageAttributeNames=['All'].
   Expected: ERROR_CODE='NO_PERMISSIONS', RULE_ARN = the rule's ARN, Body = the original event.
   Emulator: ERROR_CODE='NO_RESOURCE'.
6. SetQueueAttributes on the target queue with the same grant scoped to the rule ARN and PutEvents again — delivery now succeeds to that same queue, proving it existed throughout.

Arm B (policy present but scoped to another rule's SourceArn):
1. CreateStack with two AWS::SQS::Queue targets, a DLQ, and two AWS::Events::Rule resources (one per cluster-id pattern); give the second rule's target DeadLetterConfig = the DLQ, and give that target's queue an AWS::SQS::QueuePolicy whose ArnEquals aws:SourceArn names the FIRST rule's ARN. Wait for CREATE_COMPLETE.
2. PutEvents one entry matching the second rule's pattern.
3. ReceiveMessage the DLQ with MessageAttributeNames=['All'].
   Expected: exactly one dead letter with ERROR_CODE='NO_PERMISSIONS'; nothing on the mis-scoped target queue.
   Emulator: the dead letter arrives with ERROR_CODE='NO_RESOURCE'.
