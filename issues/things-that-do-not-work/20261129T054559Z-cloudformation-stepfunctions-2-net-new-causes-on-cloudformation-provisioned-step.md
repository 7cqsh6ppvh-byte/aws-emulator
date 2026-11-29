Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__stepfunctions.cfn-state-machine-version-and-alias-round-trip-and-removed-on-stack-delete cloudformation__stepfunctions.deploy-cfn-state-machine-version-retarget-replaces-version cloudformation__stepfunctions.deploy-cfn-getatt-of-write-only-definition-rejected-while-read-only-arn-resolves
Issue-Key: sfn|DescribeStateMachine|StateMachineDoesNotExist
Issue-Key: cloudformation__stepfunctions.deploy-cfn-state-machine-version-retarget-replaces-version|run#26|AssertionError|assert got == want, f"describing the replaced version gave {got!r}, expected {want!r}"
Issue-Key: cloudformation__stepfunctions.deploy-cfn-getatt-of-write-only-definition-rejected-while-read-only-arn-resolves|run#30|AssertionError|assert "Requested attribute Definition" in reason and "readonly property" in reason, (
Issue-Commit: 631d3efe0a51cfb245a792593992c203bf9758fd

# 2 net-new causes on CloudFormation-provisioned Step Functions: version-ARN not-found wording, and the write-only Definition rollback reason

> _Note: this issue was identified against the code base at commit `631d3efe0a51cfb245a792593992c203bf9758fd`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeStateMachine

## Description
Cause 1 of 2: DescribeStateMachine against a state-machine VERSION ARN that no longer exists answers with the plain state-machine wording.
AWS: Smithy (sfn): DescribeStateMachine declares error StateMachineDoesNotExist (client, HTTP 400) whose only member is a free-form message, so the text is recorded behavior only. The recordings show that for a qualified version ARN (…:stateMachine:<name>:<version>) the message is "State Machine Version Does Not Exist: '<arn>'" — fixed text "State Machine Version Does Not Exist: " with the requested ARN quoted — while an unqualified ARN yields "State Machine Does Not Exist: '<arn>'".
Emulator: returns code StateMachineDoesNotExist with "State Machine Does Not Exist: '<version arn>'" for the version ARN, i.e. the unqualified wording with a version ARN in it. Seen both after the owning stack is deleted and after a version is replaced by a retarget update.
Why: a client that distinguishes "the machine is gone" from "this version is gone" by the message (the error code is identical) cannot tell which happened, so alias/version cleanup checks and rollback logic key off the wrong condition.
Fix: the DescribeStateMachine handler's not-found branch in the Step Functions service — it must select the version wording when the requested ARN is qualified with a version.
Failing checks: cloudformation__stepfunctions.cfn-state-machine-version-and-alias-round-trip-and-removed-on-stack-delete, cloudformation__stepfunctions.deploy-cfn-state-machine-version-retarget-replaces-version.

Cause 2 of 2: the rollback reason for Fn::GetAtt of the write-only Definition attribute omits the clause naming it as not a readable (readonly) property.
AWS: reading AWS::StepFunctions::StateMachine's write-only Definition with Fn::GetAtt fails the stack, and the ROLLBACK_IN_PROGRESS/failure reason names both the attribute ("Requested attribute Definition") and that it is not a readonly property — recorded behavior only: the recording requires both the attribute name and the "readonly property" clause in the reason text, with the attribute name and resource type taken from the template.
Emulator: the reason is only 'Requested attribute Definition does not exist in schema for AWS::StepFunctions::StateMachine. Rollback requested by user.' — the "readonly property" clause is absent, so the refusal reads as an unknown attribute rather than an unreadable one.
Why: a client debugging a template cannot distinguish "I misspelled the attribute" from "this attribute is write-only and can never be read", and reason-matching deployment gates on write-only GetAtt misuse never match.
Fix: the CloudFormation GetAtt resolution/validation path for write-only (create/update-only) properties — the failure-reason text it records.
Failing check: cloudformation__stepfunctions.deploy-cfn-getatt-of-write-only-definition-rejected-while-read-only-arn-resolves.

## Evidence
Cause 1 — cfn-state-machine-version-and-alias-round-trip-and-removed-on-stack-delete: expected ('StateMachineDoesNotExist', "State Machine Version Does Not Exist: 'arn:aws:states:<region>:<account>:stateMachine:<name>:1'"), got ('StateMachineDoesNotExist', "State Machine Does Not Exist: 'arn:aws:states:<region>:<account>:stateMachine:<name>:1'"). deploy-cfn-state-machine-version-retarget-replaces-version: describing the replaced version gave ('StateMachineDoesNotExist', "State Machine Does Not Exist: '...:<name>-Left-...:1'"), expected ("StateMachineDoesNotExist", "State Machine Version Does Not Exist: '...:1'").

Cause 2 — deploy-cfn-getatt-of-write-only-definition-rejected-while-read-only-arn-resolves: AssertionError: the rollback reason does not name the unreadable Definition attribute: 'Requested attribute Definition does not exist in schema for AWS::StepFunctions::StateMachine. Rollback requested by user.' (the reason must contain both "Requested attribute Definition" and "readonly property").

## Steps to Reproduce
Cause 1: deploy a stack with AWS::StepFunctions::StateMachine + StateMachineVersion, note the version ARN, delete the stack (or update the version to retarget/replace it), then call DescribeStateMachine with the old version ARN — compare the Error.Message to "State Machine Version Does Not Exist: '<arn>'".
Cause 2: CreateStack with a template whose Outputs contain {"Fn::GetAtt": ["Machine", "Definition"]}; wait for ROLLBACK_COMPLETE and read the stack's failure reason.
