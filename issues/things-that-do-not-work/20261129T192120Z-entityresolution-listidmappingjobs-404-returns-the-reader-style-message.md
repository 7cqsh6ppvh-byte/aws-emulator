Issue-Source: trace-sweep-divergence
Issue-Trace: entityresolution-error-paths-misc
Issue-Step: task#3
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: entityresolution-error-paths-misc
Issue-Shape-Id: com.amazonaws.entityresolution#AWSVeniceService
Issue-Key: entityresolution|ListIdMappingJobs|4xx->4xx|$.message
Issue-Commit: 1fef46d5cda2585937607d7c6bc451b26531744d

# entityresolution: ListIdMappingJobs 404 returns the reader-style message instead of AWS's "Workflow not found."

> _Note: this issue was identified against the code base at commit `1fef46d5cda2585937607d7c6bc451b26531744d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListIdMappingJobs

## Description
One cause.

Cause 1 of 1: ListIdMappingJobs answers the wrong ResourceNotFoundException message when the `workflowName` label names no ID mapping workflow (fixture entityresolution-error-paths-misc, step task#3).

AWS: Smithy (services/service-com-amazonaws-entityresolution-awsveniceservice/smithy-model) models ListIdMappingJobs as GET /idmappingworkflows/{workflowName}/jobs with `workflowName` @httpLabel @required (target EntityNameOrIdMappingWorkflowArn) and declares ResourceNotFoundException (errorKind client, httpError 404, doc "The resource couldn't be found.", single member `message` target ErrorMessage len 1..2048). The model does not state the message text, so for the wording this is recorded behavior only: the recording shows AWS answering HTTP 404 / ResourceNotFoundException with the message `Workflow not found.` — the message is entirely FIXED text for this error class (a sentence spelling the resource `Workflow`, with the trailing period); it has NO variable parts, in particular it does NOT interpolate the requested workflowName or ARN from the request or any value from service state.

Emulator: the same request gets HTTP 404 (correct) but the message `IdMappingWorkflow Not Found` — the reader-style `<ResourceType> Not Found` constant the crate uses for its Get* paths. Replay detail: `$.message: value_mismatch (expected 'Workflow not found.', got 'IdMappingWorkflow Not Found')`. The status (404) and the error shape (ResourceNotFoundException) agree; only the message diverges.

Why: the error message is part of the contract a client sees. A caller that surfaces, logs, matches or asserts on the not-found text for this operation — including SDK/CLI users, test suites and retry/branching logic keyed on the message — reads a different sentence from the emulator than from AWS, so error handling validated against the emulator misbehaves against the real service, and a recorded AWS transcript cannot be replayed against the emulator.

Fix: the ListIdMappingJobs handler's not-found path and the message constant it reads. The operation returns `crate::state::messages::LIST_ID_MAPPING_JOBS_WORKFLOW_NOT_FOUND`, which is defined as the generic reader form rather than this operation's own recorded text; give this operation the fixed text AWS answers, independently of the Get* readers' constants (the module's own doc already warns that these texts are per-operation and must not be shared).

Traces: entityresolution-error-paths-misc#task#3 (ListIdMappingJobs on a workflowName that no ID mapping workflow exists for).

## Evidence
Fixture entityresolution-error-paths-misc, step task#3, operation ListIdMappingJobs, verdict mismatch.
Expected: HTTP 404, ResourceNotFoundException, $.message = "Workflow not found." (fixed text, no request/state values interpolated).
Actual:   HTTP 404, ResourceNotFoundException, $.message = "IdMappingWorkflow Not Found".
Replay detail: "$.message: value_mismatch (expected 'Workflow not found.', got 'IdMappingWorkflow Not Found')".
Source of the emulator value: services/service-com-amazonaws-entityresolution-awsveniceservice/src/ops/list_id_mapping_jobs.rs:212-221 returns ResourceNotFoundException with crate::state::messages::LIST_ID_MAPPING_JOBS_WORKFLOW_NOT_FOUND, defined at services/service-com-amazonaws-entityresolution-awsveniceservice/src/state.rs:1137 as "IdMappingWorkflow Not Found".
Model: ListIdMappingJobs errors include ResourceNotFoundException (client, httpError 404); shape ResourceNotFoundException has only `message` (ErrorMessage, length 1..2048).

## Steps to Reproduce
1. Boot the emulator from this checkout and point an entityresolution client at it.
2. Call ListIdMappingJobs (GET /idmappingworkflows/{workflowName}/jobs) with a workflowName for which no ID mapping workflow has been created.
3. Observe the 404 ResourceNotFoundException body: the emulator's $.message is "IdMappingWorkflow Not Found" where AWS answers "Workflow not found.".
4. Equivalent: replay fixture entityresolution-error-paths-misc, step task#3.
