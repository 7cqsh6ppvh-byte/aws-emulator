Issue-Severity: LOW
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__sns.deploy-sns-topic-inline-policy-adds-no-system-tags-and-stripping-them-rejected
Issue-Key: cloudformation__sns.deploy-sns-topic-inline-policy-adds-no-system-tags-and-stripping-them-rejected|run#29|AssertionError|assert got == want, f"UntagResource of system tag {key!r}: expected {want!r}, got {got!r}"
Issue-Commit: 631d3efe0a51cfb245a792593992c203bf9758fd

# SNS UntagResource refusal of a system tag names the wrong parameter: "Invalid parameter: TagKeys" instead of "Invalid parameter: Tags"

> _Note: this issue was identified against the code base at commit `631d3efe0a51cfb245a792593992c203bf9758fd`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UntagResource

## Description
Cause 1 of 1: the InvalidParameter refusal when an end user tries to remove an aws:cloudformation:* system tag from a topic names TagKeys where AWS names Tags.

AWS: Smithy (sns): UntagResource takes ResourceArn + TagKeys and declares InvalidParameterException (client, HTTP 400, awsQueryError code InvalidParameter). The message text is not modelled — recorded behavior only: the recording shows code InvalidParameter with the fixed text 'Invalid parameter: Tags Reason: Caller is an end user and not allowed to mutate system tags' for every one of the three system keys (aws:cloudformation:stack-name, aws:cloudformation:stack-id, aws:cloudformation:logical-id); the rejected key itself does not appear in the message.

Emulator: answers the same code with 'Invalid parameter: TagKeys Reason: Caller is an end user and not allowed to mutate system tags' — the parameter name in the fixed part of the message is the input member name rather than AWS's "Tags".

Why: clients and policy tests that match the documented refusal text (or extract the offending parameter from it) do not recognise the emulator's message, so a guard that must prove system tags are immutable reads as an unknown failure.

Fix: the SNS UntagResource handler's system-tag guard — the message it renders for InvalidParameter.

Traces: cloudformation__sns.deploy-sns-topic-inline-policy-adds-no-system-tags-and-stripping-them-rejected.

## Evidence
deploy-sns-topic-inline-policy-adds-no-system-tags-and-stripping-them-rejected — AssertionError: UntagResource of system tag 'aws:cloudformation:stack-name': expected ('InvalidParameter', 'Invalid parameter: Tags Reason: Caller is an end user and not allowed to mutate system tags'), got ('InvalidParameter', 'Invalid parameter: TagKeys Reason: Caller is an end user and not allowed to mutate system tags')

## Steps to Reproduce
1. Deploy a stack containing an AWS::SNS::Topic (so the topic carries the aws:cloudformation:* system tags).
2. Call sns UntagResource(ResourceArn=<topic arn>, TagKeys=['aws:cloudformation:stack-name']).
3. Compare Error.Code/Error.Message with ('InvalidParameter', 'Invalid parameter: Tags Reason: Caller is an end user and not allowed to mutate system tags'); repeat for the stack-id and logical-id keys.
