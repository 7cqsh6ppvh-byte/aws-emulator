Issue-Severity: LOW
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation__ssm.cfn-ssm-join-if-importvalue-update-rollback-keeps-old-value
Issue-Key: cloudformation__ssm.cfn-ssm-join-if-importvalue-update-rollback-keeps-old-value|run#21|AssertionError|assert matching, (
Issue-Commit: 942181de7d28992bedbad351e1eb241d102d9efd

# cloudformation__ssm: the UPDATE_ROLLBACK_IN_PROGRESS reason for Fn::ImportValue of a missing export is worded with a trailing period ('No export named <name> found.')

> _Note: this issue was identified against the code base at commit `942181de7d28992bedbad351e1eb241d102d9efd`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateStack

## Description
One net-new root cause under the cloudformation__ssm heading, grounded in one failing behavioral check.

Cause 1 of 1: the stack-level rollback reason CloudFormation records when an update selects an Fn::ImportValue of an export that does not exist is worded with a trailing period, so it does not match AWS's text.

AWS: recorded behavior only (Fn::ImportValue resolution and stack-event reasons are template-language/stack-event semantics, not Smithy members on UpdateStack). When an UpdateStack resolves Fn::ImportValue against an export name that no export carries, AWS fails the update and records a DescribeStackEvents entry for the STACK resource itself (LogicalResourceId == the stack name) with ResourceStatus UPDATE_ROLLBACK_IN_PROGRESS and ResourceStatusReason exactly "No export named <export-name> found" — the fixed text is "No export named " and " found", with NO terminating period, and the only variable part is <export-name>, taken verbatim from the request's Fn::ImportValue argument. The stack then settles UPDATE_ROLLBACK_COMPLETE.

Emulator: the status sequence is right (UPDATE_IN_PROGRESS → UPDATE_ROLLBACK_IN_PROGRESS → UPDATE_ROLLBACK_COMPLETE_CLEANUP_IN_PROGRESS → UPDATE_ROLLBACK_COMPLETE) and the export name is interpolated correctly, but the UPDATE_ROLLBACK_IN_PROGRESS event's ResourceStatusReason is emitted as "No export named <export-name> found." — the emulator appends a period that AWS does not write. No other part of the flow diverges on this check: the false-condition create reaches CREATE_COMPLETE, the parameter holds 'a,b', and the Output resolves to 'safe'.

Why: the stack event reason is the only machine-readable diagnosis a client gets for a rollback. Tooling that matches the reason exactly (CDK/CLI rollback classifiers, deployment pipelines that distinguish a missing-export rollback from other update failures, and any assertion on the recorded wording) sees no match and reports the rollback as an unknown cause, even though the emulator detected the right condition.

Fix: the CloudFormation stack-event reason text for an unresolvable Fn::ImportValue — the intrinsic-function/export-resolution error in the cloudformation service crate that is written into the UPDATE_ROLLBACK_IN_PROGRESS event's ResourceStatusReason. Emit the reason without a terminating period.

Related but not the same cause: open issue 20261117T140330Z-cloudformation-ssm-4-net-new-causes-an-unselected.md lists this same check under its Cause 1 (the unselected Fn::If branch being resolved at all, which no longer reproduces — the create now reaches CREATE_COMPLETE and the update rolls back only when the condition is true), and open issue 20261116T042921Z-cloudformation-4-net-new-causes-change-set-operation.md covers a different misworded reason (export-in-use on delete). Neither covers the trailing period on the missing-export reason.

Traces: cloudformation__ssm.cfn-ssm-join-if-importvalue-update-rollback-keeps-old-value.

## Evidence
Behavioral suite, service heading `### cloudformation__ssm`, check cfn-ssm-join-if-importvalue-update-rollback-keeps-old-value (verdict: mismatch).

AssertionError: expected a UPDATE_ROLLBACK_IN_PROGRESS stack event reasoned exactly 'No export named <export-name> found', got [('UPDATE_ROLLBACK_COMPLETE', None), ('UPDATE_ROLLBACK_COMPLETE_CLEANUP_IN_PROGRESS', None), ('UPDATE_ROLLBACK_IN_PROGRESS', 'No export named <export-name> found.'), ('UPDATE_IN_PROGRESS', 'User Initiated'), ('CREATE_COMPLETE', None), ('CREATE_IN_PROGRESS', 'User Initiated')]

Expected ResourceStatusReason (AWS): "No export named <export-name> found"
Actual   ResourceStatusReason (emulator): "No export named <export-name> found."

Fixed text: "No export named " + " found". Variable part: <export-name>, the Fn::ImportValue argument from the request (the suite's generated name 'sim2real-behav-cfnssm-no-such-export-<suffix>' is a per-run value, not part of the requirement). The divergence is the single trailing '.' character.

## Steps to Reproduce
1. Build and boot the emulator from this checkout and replay the behavioral suite.
2. CreateStack with a template that has a parameter UseImport (AllowedValues true/false), a Condition ImportIt = Fn::Equals(Ref UseImport, 'true'), and an AWS::SSM::Parameter of Type StringList whose Value is {"Fn::Join": [",", {"Fn::If": ["ImportIt", ["a","b",{"Fn::ImportValue": "<an export name that does not exist>"}], ["a","b"]]}]}, plus an Output using the same Fn::If. Pass UseImport=false; the stack reaches CREATE_COMPLETE.
3. UpdateStack with the same template and UseImport=true so the importing branch is selected. Poll DescribeStacks until UPDATE_ROLLBACK_COMPLETE.
4. Call DescribeStackEvents and read the event whose LogicalResourceId equals the stack name and whose ResourceStatus is UPDATE_ROLLBACK_IN_PROGRESS. Its ResourceStatusReason is 'No export named <export-name> found.'; AWS records 'No export named <export-name> found' with no trailing period.
5. Re-replay the check listed in trace_ids.
