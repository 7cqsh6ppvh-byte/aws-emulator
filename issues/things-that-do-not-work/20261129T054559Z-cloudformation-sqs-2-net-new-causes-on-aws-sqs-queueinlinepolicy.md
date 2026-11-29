Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__sqs.deploy-queueinlinepolicy-queue-change-moves-the-policy-by-replacement cloudformation__sqs.deploy-stack-policy-denying-replace-rejects-queueinlinepolicy-queue-change cloudformation__sqs.deploy-stack-tag-update-retags-the-queue-and-leaves-its-inline-policy-untouched
Issue-Key: cloudformation__sqs.deploy-queueinlinepolicy-queue-change-moves-the-policy-by-replacement|run#25|AssertionError|assert physical("Grant") == second_url, "the replaced policy's physical id must be the second url"
Issue-Key: cloudformation__sqs.deploy-stack-policy-denying-replace-rejects-queueinlinepolicy-queue-change|run#30|AssertionError|assert physical("Grant") == beta, "the replaced policy's physical id must be Beta's url"
Issue-Key: cloudformation__sqs.deploy-stack-tag-update-retags-the-queue-and-leaves-its-inline-policy-untouched|run#25|AssertionError|assert touched == ["OrdersQueue"], (
Issue-Commit: 631d3efe0a51cfb245a792593992c203bf9758fd

# 2 net-new causes on AWS::SQS::QueueInlinePolicy: replacement keeps the old queue URL as physical id, and tags-only updates emit events for the non-taggable policy

> _Note: this issue was identified against the code base at commit `631d3efe0a51cfb245a792593992c203bf9758fd`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateStack

## Description
Cause 1 of 2: when a QueueInlinePolicy is moved to another queue, the replaced resource's PhysicalResourceId is not the new queue's URL.
AWS: AWS::SQS::QueueInlinePolicy is identified by the queue it is attached to, so changing its Queue property replaces the resource and the new physical id is the NEW queue's URL; DescribeStackResource/ListStackResources report that URL once the update completes. Recorded behavior only (the identity of a CloudFormation resource type is registry metadata, not the SQS Smithy model): both recordings read the policy's PhysicalResourceId back and find the second/target queue's URL.
Emulator: after the replacing update, the policy's PhysicalResourceId still names the original queue, so the resource's identity does not follow the replacement. Seen both on a plain queue swap and on the swap performed with a stack policy that denies Update:Replace (where the attempt must be refused and, after the policy is relaxed, land on the new queue).
Why: clients that resolve the live policy through the stack resource (drift detection, teardown, cross-stack references) address the wrong queue after the move, and nothing points at the policy actually in force.
Failing checks: cloudformation__sqs.deploy-queueinlinepolicy-queue-change-moves-the-policy-by-replacement, cloudformation__sqs.deploy-stack-policy-denying-replace-rejects-queueinlinepolicy-queue-change.
Fix: the AWS::SQS::QueueInlinePolicy resource handler's physical-id assignment on replacement.

Cause 2 of 2: a tags-only stack update produces resource events for the non-taggable inline policy.
AWS: stack tags are applied only to taggable resources; AWS::SQS::QueueInlinePolicy carries no tags, so a tags-only UpdateStack emits per-resource events for the queue alone and leaves the policy untouched — recorded behavior only: the recording shows exactly one touched logical id, the queue.
Emulator: the same update emits resource events for both logical ids (['OrdersPolicy','OrdersQueue']), i.e. it touches a resource no tag can reach.
Why: a client that reads an update's events to learn what actually changed (and tag-propagation audits) sees a spurious change on the policy, and anything re-reading the policy on event will re-read a resource that did not change.
Failing check: cloudformation__sqs.deploy-stack-tag-update-retags-the-queue-and-leaves-its-inline-policy-untouched.
Fix: the tag-propagation step of the CloudFormation update path — the taggability test that decides which resources an update touches.

Note: the open issue 20261127T143715Z-cloudformation-sqs-9-causes-in-cloudformation-s-sqs-resource-surface.md covers other SQS resource-surface causes; these three checks are not listed under it.

## Evidence
Cause 1 — deploy-queueinlinepolicy-queue-change-moves-the-policy-by-replacement: AssertionError: the replaced policy's physical id must be the second url (physical("Grant") != second queue URL). deploy-stack-policy-denying-replace-rejects-queueinlinepolicy-queue-change: AssertionError: the replaced policy's physical id must be Beta's url.

Cause 2 — deploy-stack-tag-update-retags-the-queue-and-leaves-its-inline-policy-untouched: AssertionError: the tags-only update produced resource events for ['OrdersPolicy', 'OrdersQueue']; only the queue is taggable.

## Steps to Reproduce
Cause 1: deploy a stack with two AWS::SQS::Queue resources and one AWS::SQS::QueueInlinePolicy pointing at the first; UpdateStack so the policy's Queue is the second queue; after UPDATE_COMPLETE call DescribeStackResource for the policy and compare PhysicalResourceId with the second queue's URL. Repeat with a stack policy denying Update:Replace (the first attempt must be refused).
Cause 2: deploy a queue plus an AWS::SQS::QueueInlinePolicy, then UpdateStack with the same template body and one changed stack tag; list the per-resource events of that update — only the queue should appear.
