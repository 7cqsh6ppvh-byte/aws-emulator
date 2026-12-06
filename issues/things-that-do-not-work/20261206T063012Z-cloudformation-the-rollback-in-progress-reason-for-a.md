Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cloudformation.export-blank-value-rejected-rolls-back-and-exports-nothing
Issue-Shape-Id: com.amazonaws.cloudformation#CloudFormation
Issue-Key: cloudformation.export-blank-value-rejected-rolls-back-and-exports-nothing|run#9|AssertionError|assert reasons == [expected], f"{key} export stack rollback reasons {reasons!r}"
Issue-Commit: b258bdb0e16b6177ba9a138fe69d16c468c16da4

# cloudformation: the ROLLBACK_IN_PROGRESS reason for a stack rejected for an empty/whitespace-only exported output uses the wrong message, naming the export instead of the output

> _Note: this issue was identified against the code base at commit `b258bdb0e16b6177ba9a138fe69d16c468c16da4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateStack

## Description
One net-new root cause, grounded in the failing behavioral check the suite lists under the heading `cloudformation`. No open issue carries this check id or this message; the nearest open issue on refusal wording, 20261102T120000Z-cloudformation-two-pre-provision-refusal-wordings-remain-divergent.md, covers pre-provision CreateStack/ValidateTemplate refusals, not the stack-level rollback reason recorded on a stack event.

Cause 1 of 1: when a stack declares an Output with an Export whose Value resolves to an empty or whitespace-only string, CloudFormation refuses the export and rolls the create back, recording a specific reason on the stack's own ROLLBACK_IN_PROGRESS event. The emulator rolls the stack back correctly and lists no export, but records a different reason text.

AWS: recorded behavior only — Smithy (services/service-com-amazonaws-cloudformation-cloudformation) models StackEvent$ResourceStatusReason only as a string. The recording shows the reason on the event whose LogicalResourceId is the stack name and whose ResourceStatus is ROLLBACK_IN_PROGRESS is the fixed template `Cannot export output <OutputLogicalName>.  Exported values must not be empty or whitespace-only.. Rollback requested by user.` — everything outside the angle brackets is fixed text, including the two spaces after `output <name>.` and the doubled period before ` Rollback requested by user.`; the one variable part is the LOGICAL NAME OF THE OUTPUT in the template (here `Shared`), taken from the request's template. The export's own name does not appear in the message at all.

Emulator: the same stack records `Export with name <ExportName> cannot have an empty value. Rollback requested by user.` — a different sentence that identifies the resource by the Export's Name (a run-unique value from the request) instead of by the output's logical name, drops the `Cannot export output …` lead and the `Exported values must not be empty or whitespace-only..` rule sentence. The rest of the check passes: both the empty-value and whitespace-only stacks reach ROLLBACK_COMPLETE, expose no Outputs, and neither export is listed by ListExports, while the non-blank control stack reaches CREATE_COMPLETE and lists its export.

Why: the stack-level rollback reason is the only machine-readable explanation a client gets for why a create was rolled back. Deployment tooling and operators match on this text to tell an export-validation rollback apart from a resource failure, and they use the output's logical name it carries to point at the offending template node. A message that names the export instead of the output, and omits the rule sentence, breaks that attribution and any log/alert matching built on AWS's wording.

Fix: the CloudFormation export-validation path that composes the stack's rollback reason when an Output's Export value is blank (the stack-event reason rendering for the export refusal), not the rollback machinery itself — the status transitions and the ListExports behavior are already correct.

Traces: cloudformation.export-blank-value-rejected-rolls-back-and-exports-nothing.

## Evidence
AssertionError: empty export stack rollback reasons ['Export with name sim2real-behav-expempty-<suffix> cannot have an empty value. Rollback requested by user.']
raised by `assert reasons == [expected]` where `expected = "Cannot export output Shared.  Exported values must not be empty or whitespace-only.. Rollback requested by user."` and `reasons` is every ResourceStatusReason on the events whose LogicalResourceId is the stack name and ResourceStatus is ROLLBACK_IN_PROGRESS.

Fixed text of AWS's message: `Cannot export output ` + <output logical name> + `.  Exported values must not be empty or whitespace-only.. Rollback requested by user.` (two spaces after the output name's period; two periods before ` Rollback`). Variable part: the output's logical name, which is `Shared` in this template. The emulator's message instead interpolates the Export Name (`sim2real-behav-expempty-<suffix>`), a per-run value, and uses entirely different fixed text.

Everything else in the check matched: the empty and whitespace-only stacks both ended ROLLBACK_COMPLETE with no Outputs member, ListExports showed only the control export with value 'sim2real-shared-value', and the control stack's Outputs row was ('Shared', 'sim2real-shared-value', <its export name>).

## Steps to Reproduce
1. Boot the emulator and replay the behavioral suite; the failing check is cloudformation.export-blank-value-rejected-rolls-back-and-exports-nothing under '### cloudformation'.
2. CreateStack three stacks from the template {"Resources": {"Handle": {"Type": "AWS::CloudFormation::WaitConditionHandle"}}, "Outputs": {"Shared": {"Value": <v>, "Export": {"Name": <run-unique export name>}}}} with <v> = "" (empty), "   " (whitespace-only) and "sim2real-shared-value" (control).
3. Poll DescribeStacks by StackId until each leaves every *_IN_PROGRESS state: the two blank stacks reach ROLLBACK_COMPLETE (correct) and the control reaches CREATE_COMPLETE.
4. For each blank stack call DescribeStackEvents (all pages) and collect the ResourceStatusReason of every event with LogicalResourceId == <stack name> and ResourceStatus == "ROLLBACK_IN_PROGRESS".
5. Compare that single reason with AWS's text `Cannot export output Shared.  Exported values must not be empty or whitespace-only.. Rollback requested by user.`; the emulator instead returns `Export with name <export name> cannot have an empty value. Rollback requested by user.`
