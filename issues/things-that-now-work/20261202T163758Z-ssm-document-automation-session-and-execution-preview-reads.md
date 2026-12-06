Issue-Source: trace-sweep-divergence
Issue-Trace: create-document-requires-name-grammar
Issue-Step: task#7
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: create-document-requires-name-grammar ssm-document-requires-version-name-pattern ssm-automation-target-parameter-name-length-bound ssm-resume-session-id-length-bound ssm-start-execution-preview-nonexistent-document
Issue-Shape-Id: com.amazonaws.ssm#AmazonSSM
Issue-Key: ssm|CreateDocument|2xx->2xx|$.DocumentDescription.PlatformTypes
Issue-Key: ssm|DescribeDocument|2xx->2xx|$.Document.PlatformTypes
Issue-Key: ssm|GetAutomationExecution|2xx->2xx|$.AutomationExecution.StepExecutions[*].Action
Issue-Key: ssm|GetAutomationExecution|2xx->2xx|$.AutomationExecution.StepExecutions[*].Inputs
Issue-Key: ssm|GetAutomationExecution|2xx->2xx|$.AutomationExecution.StepExecutions[*].StepName
Issue-Key: ssm|ResumeSession|4xx->4xx|$.message
Issue-Key: ssm|GetExecutionPreview|2xx->2xx|$.StatusCode
Issue-Related: 20261128T211831Z-ssm-read-responses-diverge-from-aws-8-causes.md
Issue-Commit: 816da1061790e9014a4e776652f27c857b23e45c

# SSM document, automation, session and execution-preview reads omit fields AWS returns

> _Note: this issue was identified against the code base at commit `816da1061790e9014a4e776652f27c857b23e45c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateDocument

## Description
This bundle carries FIVE causes, all of one family: an SSM response the emulator builds leaves out something AWS puts on the wire — a member of the response, a step record, or the second half of a validation refusal. A fixer must close all five before submitting.

Cause 1 of 5: CreateDocument's DocumentDescription omits PlatformTypes (and DocumentId).
AWS: Smithy: CreateDocument returns DocumentDescription; DocumentDescription declares PlatformTypes: PlatformTypeList ("the list of operating system (OS) platforms compatible with this SSM document"). Recorded behavior: AWS returns PlatformTypes as an EMPTY LIST for a document type that has no platform (an ApplicationConfigurationSchema/Automation-style document), i.e. the member is present and empty, not absent. The same response also carries a top-level DocumentDescription.DocumentId, which the on-disk model does not declare — recorded behavior only.
Emulator: 200, but both $.DocumentDescription.PlatformTypes and $.DocumentDescription.DocumentId are absent from the body.
Why: a client that reads response.platformTypes to decide whether a document can target a node gets null instead of an empty list and must special-case the emulator; an SDK field that is modeled as a list is normally non-null after a create.
Fix: the CreateDocument handler's DocumentDescription serializer (emit PlatformTypes always, defaulting to the empty list) and the document record in state that should carry an id. NOTE: the DocumentId half alone is already owned by the open issue 20261128T211831Z-ssm-read-responses-diverge-from-aws-8-causes for a DIFFERENT cluster (DocumentId-only); the cluster filed here additionally asserts PlatformTypes and is reported with no owner.
Traces: create-document-requires-name-grammar#task#7 (also create-document-requires-name-grammar#task#9, ssm-document-requires-version-name-pattern#task#7).

Cause 2 of 5: DescribeDocument's Document omits the same two members.
AWS: Smithy: DescribeDocument returns Document: DocumentDescription, with the same PlatformTypes member; recorded behavior shows PlatformTypes present as an empty list and a DocumentId alongside it (model-undeclared, recorded behavior only).
Emulator: 200 with $.Document.PlatformTypes and $.Document.DocumentId both missing.
Why: the read-back of a document does not round-trip what the create returned on AWS, so a client comparing create and describe output sees fields appear and disappear.
Fix: the shared DocumentDescription serializer used by DescribeDocument.
Traces: create-document-requires-name-grammar#task#8 (also create-document-requires-name-grammar#task#10, ssm-document-requires-version-name-pattern#task#8).

Cause 3 of 5: GetAutomationExecution reports the runbook's literal steps instead of the per-target child steps of a rate-controlled automation.
AWS: Smithy: AutomationExecution.StepExecutions: list<StepExecution>; StepExecution.Action is an AutomationActionName (@pattern ^aws:[a-zA-Z]{3,40}$), StepName is the step's name and Inputs are "fully-resolved values passed into the step before execution". Recorded behavior: for an automation started with Targets and a TargetParameterName, the parent execution's StepExecutions are the fan-out steps — Action aws:executeAutomation, StepName equal to the target value, and Inputs carrying the resolved target parameter mapped to that value.
Emulator: 200, but StepExecutions[0] is the runbook's own first step (Action aws:sleep, StepName pauseBriefly) and carries no Inputs at all.
Why: a client inspecting a rate-controlled automation cannot see the per-target child invocations — it cannot tell which targets ran, nor what parameter value each child received — and anything keyed on Action == aws:executeAutomation finds nothing.
Fix: the Automation engine's fan-out for Targets/TargetParameterName, which must record one aws:executeAutomation step per target with resolved Inputs, plus the GetAutomationExecution projection of StepExecutions.
Traces: ssm-automation-target-parameter-name-length-bound#task#5.

Cause 4 of 5: ResumeSession's ValidationException reports only one of the two violations AWS reports.
AWS: Smithy: ResumeSession.SessionId is required with @length min 1, max 96 and NO @pattern in the on-disk model; recorded behavior shows AWS's service-side validation reporting BOTH a length and a pattern violation for an empty session id, as "2 validation errors detected: Value at 'sessionId' failed to satisfy constraint: Member must have length greater than or equal to 1; Value at 'sessionId' failed to satisfy constraint: Member must satisfy regular expression pattern: ^[a-zA-Z0-9-_:+@.=,]{1,105}$". Fixed text: "<n> validation errors detected: ", "Value at '<member>' failed to satisfy constraint: Member must have length greater than or equal to <min>" and "Member must satisfy regular expression pattern: <pattern>"; the variable parts are the count, the member path taken from the request, the bound and the anchored pattern. HTTP 400, no error code change (ValidationException).
Emulator: 400 with "1 validation error detected: Value at 'sessionId' failed to satisfy constraint: Member must have length greater than or equal to 1" — the pattern clause is missing and the count is 1.
Why: a client (or a test) that matches the refusal text, or that reads the clause list to learn the accepted session-id grammar, is told only half the rule.
Fix: ResumeSession's input validation — evaluate the session-id grammar alongside the length bound and render both clauses, anchored, in AWS's order.
Traces: ssm-resume-session-id-length-bound#task#3.

Cause 5 of 5: GetExecutionPreview omits the StatusCode that says the preview failed.
AWS: Smithy: GetExecutionPreview returns ExecutionPreviewId, Status (ExecutionPreviewStatus), StatusMessage and ExecutionPreview — the model declares no StatusCode member, so this is recorded behavior only: when the previewed automation names a document that does not exist, AWS answers 200 with a top-level StatusCode of 'InvalidDocument' (the fixed token identifying the failure class, taken from the document-resolution error rather than from any per-run value).
Emulator: 200 with $.StatusCode absent, so nothing in the body identifies why the preview produced no plan.
Why: a client polling a preview sees a terminal response with no failure token and cannot distinguish "document missing" from an empty-but-valid preview, so it retries or reports success.
Fix: the GetExecutionPreview handler/serializer and the execution-preview record in state, which must retain the resolution failure class and emit it.
Traces: ssm-start-execution-preview-nonexistent-document#task#2.

## Evidence
Replay of simparity-wire-aws-v1 against the emulator built from this checkout (1827 steps, 136 mismatched, 64 clusters):

1) create-document-requires-name-grammar#task#7 — CreateDocument, expected 200 / actual 200: $.DocumentDescription.DocumentId missing (expected a shaped id, got None); $.DocumentDescription.PlatformTypes missing (expected [], got None). Cluster also covers create-document-requires-name-grammar#task#9 and ssm-document-requires-version-name-pattern#task#7. owned_by [].
2) create-document-requires-name-grammar#task#8 — DescribeDocument, 200/200: $.Document.DocumentId missing (expected shaped id, got None); $.Document.PlatformTypes missing (expected [], got None). Cluster also covers create-document-requires-name-grammar#task#10 and ssm-document-requires-version-name-pattern#task#8. owned_by [].
3) ssm-automation-target-parameter-name-length-bound#task#5 — GetAutomationExecution, 200/200: $.AutomationExecution.StepExecutions[0].Action expected 'aws:executeAutomation', got 'aws:sleep'; StepExecutions[0].StepName expected 'alpha', got 'pauseBriefly'; StepExecutions[0].Inputs expected {'RateControlledTargetValueReceivedByEachChildRunAbc': 'alpha'}, got None. owned_by [].
4) ssm-resume-session-id-length-bound#task#3 — ResumeSession, 400/400: $.message expected "2 validation errors detected: Value at 'sessionId' failed to satisfy constraint: Member must have length greater than or equal to 1; Value at 'sessionId' failed to satisfy constraint: Member must satisfy regular expression pattern: ^[a-zA-Z0-9-_:+@.=,]{1,105}$", got "1 validation error detected: Value at 'sessionId' failed to satisfy constraint: Member must have length greater than or equal to 1". owned_by [].
5) ssm-start-execution-preview-nonexistent-document#task#2 — GetExecutionPreview, 200/200: $.StatusCode missing (expected 'InvalidDocument', got None). owned_by [].

None of the five clusters reports a stub_path or an owning issue.

## Steps to Reproduce
1. Clone this branch and boot the emulator built from it.
2. Replay the simparity-wire-aws-v1 wire corpus.
3. Re-run the bundled fixtures/steps: create-document-requires-name-grammar#task#7, create-document-requires-name-grammar#task#8, ssm-automation-target-parameter-name-length-bound#task#5, ssm-resume-session-id-length-bound#task#3, ssm-start-execution-preview-nonexistent-document#task#2.
4. By hand: (a) CreateDocument then DescribeDocument for a document with no platform and inspect PlatformTypes/DocumentId; (b) StartAutomationExecution with Targets + TargetParameterName, then GetAutomationExecution and inspect StepExecutions[0].Action/StepName/Inputs; (c) ResumeSession with SessionId="" and read $.message; (d) StartExecutionPreview naming a document that does not exist, then GetExecutionPreview and look for StatusCode.
