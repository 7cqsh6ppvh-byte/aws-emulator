Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events__ssm.run-command-target-sends-the-document-to-the-tag-targets-of-its-parameters
Issue-Key: events__ssm.run-command-target-sends-the-document-to-the-tag-targets-of-its-parameters|run#37|Timeout|commands = _commands_for(ssm, doc, since)
Issue-Commit: 222e0aa519229c19c689dd395c29c8a335eed9ec

# events__ssm: an EventBridge rule target naming an SSM document ARN never sends a Run Command, so the tag-targeted fan-out scenario reaches no verdict

> _Note: this issue was identified against the code base at commit `222e0aa519229c19c689dd395c29c8a335eed9ec`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutTargets

## Description
One root cause, filed from one failing behavioral check. The open issue 20261127T115057Z-events-ssm-8-causes-ssm-automation-run-command.md describes this family (its Cause 6) and even lists this check id, but it does NOT carry this check's current replay key (the failure is now the runner killing the check at its cap rather than the earlier assertion), so the check survives unowned and is filed here; whoever fixes that issue should re-replay this check too.

Cause 1 of 1: a rule target whose Arn is an SSM Command document and which carries RunCommandParameters never results in a command being sent. PutTargets accepts the target and ListTargetsByRule stores its RunCommandParameters correctly, but matching events produce no Command at all and nothing is dead-lettered, so the check loops PutEvents + ListCommands until the runner kills it.

AWS: recorded behavior only for the dispatch (EventBridge target behavior, https://docs.aws.amazon.com/eventbridge/latest/userguide/eb-targets.html); the resulting Command is modeled — Smithy (com.amazonaws.ssm#Command) has DocumentName, Targets (list, length 0..5), InstanceIds (list, length 0..50), Parameters (map), Status (CommandStatus) and TargetCount (integer, default 0). When the rule matches, EventBridge assumes the target's RoleArn and calls ssm:SendCommand with the document named by the target Arn, RunCommandParameters.RunCommandTargets as the command's Targets, and the target Input as the document Parameters. ListCommands(Filters=[{key: InvokedAfter, value: <ts>}]) then lists a Command whose DocumentName is the target's document ARN (`arn:aws:ssm:<region>:<account>:document/<name>` — the region, account and document name come from the request), whose Targets is exactly the tag selector the target declared (`[{"Key": "tag:<key>", "Values": ["<value>"]}]`), whose InstanceIds is empty, whose Parameters is the target Input, and whose CommandId is a UUID. A tag selector that matches no managed node still settles: Status "Success" with TargetCount 0.

Emulator: no Command is ever created. The check re-sends the trigger (up to a dozen PutEvents, each accepted with FailedEntryCount 0) and re-reads ListCommands for the document, finds nothing, and the run is killed — `Check timed out after 60.0s`. No invocation is dead-lettered to the configured DeadLetterConfig queue either, so a client gets neither the command nor a failure record.

Why: event-driven Run Command fan-out — the standard way to drive patching, remediation and configuration across a tagged fleet from a schedule or an event — does nothing, silently. Because nothing is dead-lettered, the client cannot even detect that its rule is inert: PutTargets returned FailedEntryCount 0 and ListTargetsByRule reports the wiring, so everything reads as configured while no node is ever asked to run anything.

Fix: the EventBridge target dispatcher for ssm `document/*` ARNs — resolving RunCommandParameters.RunCommandTargets and the target Input into an ssm:SendCommand under the target's RoleArn, settling the resulting Command (Status/TargetCount, including the zero-match case), and dead-lettering an invocation that cannot be dispatched.

Traces: events__ssm.run-command-target-sends-the-document-to-the-tag-targets-of-its-parameters.

## Evidence
Failing check [mismatch]: events__ssm.run-command-target-sends-the-document-to-the-tag-targets-of-its-parameters

Replay output: `Error: Check timed out after 60.0s`

The check had already established the wiring before the loop it dies in:
  - ssm CreateDocument (schemaVersion 2.2, Command, one aws:runShellScript step `echo {{ marker }}`) -> document becomes Active
  - events PutRule on {"source": ["custom.fleetops"], "detail-type": ["patch-wave"]}
  - events PutTargets with Arn=<document ARN>, RoleArn=<role granting ssm:SendCommand>, Input={"marker": ["<marker>"]}, RunCommandParameters={"RunCommandTargets": [{"Key": "tag:<key>", "Values": ["<value>"]}]}, DeadLetterConfig={"Arn": <dlq>} -> FailedEntryCount 0, and ListTargetsByRule reports the RunCommandParameters back unchanged (that assertion passed).

Expected (AWS), after PutEvents(Source="custom.fleetops", DetailType="patch-wave"):
  ListCommands(Filters=[{key:"InvokedAfter", value:<ts>}]) lists one Command with
    DocumentName == the target's document ARN, Targets == [{"Key": "tag:<key>", "Values": ["<value>"]}], InstanceIds == [], Parameters == {"marker": ["<marker>"]}, CommandId a UUID,
  settling to (Status, TargetCount) == ("Success", 0) because the tag matches no node.
Actual (emulator): ListCommands returns no command for that document after up to twelve accepted PutEvents, and ReceiveMessage on the DeadLetterConfig queue yields no dead-lettered invocation; the check is killed at its cap with no command ever observed.

(The document name, tag key/value, marker and account/region in the ARN are per-run values from the request; the requirement is that a command is sent at all, with those members taken from the target.)

## Steps to Reproduce
1. ssm CreateDocument: DocumentType="Command", schemaVersion 2.2, one parameter `marker` (String, allowedPattern ^[a-z0-9-]{1,64}$) and one aws:runShellScript step running `echo {{ marker }}`. Wait until DescribeDocument reports Status "Active".
2. iam CreateRole trusting events.amazonaws.com and PutRolePolicy allowing ssm:SendCommand on the document ARN plus ec2 instance/* and ssm managed-instance/*.
3. sqs CreateQueue for a dead-letter queue and set a policy letting events.amazonaws.com SendMessage to it for the rule ARN.
4. events PutRule with EventPattern {"source": ["custom.fleetops"], "detail-type": ["patch-wave"]}, State ENABLED; events PutTargets with Arn=<document ARN>, RoleArn=<role>, Input={"marker": ["<marker>"]}, RunCommandParameters.RunCommandTargets=[{"Key": "tag:<key>", "Values": ["<value>"]}] (a tag no instance carries), DeadLetterConfig=<dlq arn>.
5. events PutEvents(Source="custom.fleetops", DetailType="patch-wave", Detail={"wave": 1}); then poll ssm ListCommands(Filters=[{key:"InvokedAfter", value:<a timestamp just before>}]) for a command whose DocumentName is the document name or ARN.
6. Observe that no command ever appears and that ReceiveMessage on the dead-letter queue returns nothing; on AWS one command appears and settles Status "Success" with TargetCount 0.

Replay: run_behavioral_suite and re-run check events__ssm.run-command-target-sends-the-document-to-the-tag-targets-of-its-parameters.
