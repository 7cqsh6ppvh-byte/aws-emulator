Issue-Source: trace-sweep-divergence
Issue-Trace: osis-pipeline-crud-error-paths
Issue-Step: task#3
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: osis-pipeline-crud-error-paths
Issue-Shape-Id: com.amazonaws.osis#AmazonOpenSearchIngestionService
Issue-Key: osis|CreatePipeline|4xx->2xx|$.message
Issue-Key: osis|CreatePipeline|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: osis|CreatePipeline|4xx->2xx|status
Issue-Key: osis|ListPipelines|2xx->4xx|$.Pipelines
Issue-Key: osis|ListPipelines|2xx->4xx|status
Issue-Commit: 1f566d0168cede49c6c05a2d3bac6c1260f786ee

# osis pipeline error paths diverge: CreatePipeline accepts a configuration naming an unassumable role, and ListPipelines refuses an empty-account listing

> _Note: this issue was identified against the code base at commit `1f566d0168cede49c6c05a2d3bac6c1260f786ee`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreatePipeline

## Description
Two causes in the osis pipeline error-path lifecycle. They share one fault surface: the error paths of the pipeline collection — a create that must be refused is accepted, and the listing of an account that holds no pipeline is refused.

Cause 1 of 2: CreatePipeline does not refuse a PipelineConfigurationBody whose sts_role_arn names a role the account does not hold (fixture osis-pipeline-crud-error-paths, step task#3).
AWS: Smithy model com.amazonaws.osis#CreatePipeline (POST /2022-01-01/osis/createPipeline) models ValidationException (HTTP 400, "An exception for missing or invalid input fields") and PipelineConfigurationBody is @required, @length(1,100000) — "the pipeline configuration in YAML format". A pipeline reaches its sources and sinks under the role an `aws`/`sts_role_arn` option names; a role the service cannot assume describes a pipeline that can never run, and the recorded response refuses the create with HTTP 400 and the message `pipelineConfigurationBody is invalid with the following errors: [ValidationMessage(message=Unable to assume the STS role <roleArn>. This role must contain a trust relationship with 'osis-pipelines.amazonaws.com'.)]`. Fixed text of that message: the envelope `pipelineConfigurationBody is invalid with the following errors: [` ... `]`, each entry wrapped as `ValidationMessage(message=...)`, and within an entry `Unable to assume the STS role ` ... `. This role must contain a trust relationship with 'osis-pipelines.amazonaws.com'.` The ONLY variable part is the role ARN, copied verbatim from the submitted configuration body (in the recording `arn:aws:iam::000000000000:role/sim2real-osis-absent-role`; that literal value is one run's input, not part of the requirement). A ValidationException is also expected to carry the error type on the wire (x-amzn-errortype).
Emulator: answers HTTP 200 and MINTS the pipeline. The response carries no `message` member and no x-amzn-errortype header, because no error was raised at all. The role check exists but deliberately excludes the absent-role case: the configuration-roles judgement reports a role only when IAM answers that the role it HOLDS has a trust policy excluding the ingestion principal, and treats "this account's IAM holds nothing under this ARN" as establishing nothing. A role that does not exist is equally unassumable, so this carve-out lets the create through.
Why: a client that submits a configuration naming a mis-provisioned or mistyped role is told the pipeline was created. It then polls a pipeline that AWS would never have created, never sees the validation message that tells it which role to fix, and the account is left holding a phantom pipeline — which is exactly what makes Cause 2 observable.
Fix: CreatePipeline's configuration-body validation (the shared per-body judgement that UpdatePipeline and ValidatePipeline also ask), which must treat a role IAM holds no record for as unassumable and report it through the same ValidationMessage envelope, refusing with ValidationException (400) BEFORE any record is minted.
Traces: osis-pipeline-crud-error-paths#task#3. Code context: services/service-com-amazonaws-osis-amazonopensearchingestionservice/src/ops/create_pipeline.rs lines 246-263 (the role gate) and services/service-com-amazonaws-osis-amazonopensearchingestionservice/src/state/configuration_roles.rs lines 12-16 and 163-186 (the absent-role carve-out).

Cause 2 of 2: ListPipelines answers HTTP 400 where AWS answers HTTP 200 with an empty Pipelines list (fixture osis-pipeline-crud-error-paths, step task#11).
AWS: Smithy model com.amazonaws.osis#ListPipelines (GET /2022-01-01/osis/listPipelines) returns Pipelines (PipelineSummaryList) plus NextToken, and models InvalidPaginationTokenException (400) and ValidationException (400). Recorded behavior: the step is answered HTTP 200 with `Pipelines: []` — an account that holds no pipeline has exactly one page, the empty one, and the listing succeeds for the pagination inputs this step carries.
Emulator: answers HTTP 400 with no Pipelines member in the body. Hypothesis: the handler short-circuits to the 200/empty answer only while the store holds no pipeline, and otherwise runs the resume path, which rejects a token it did not mint with InvalidPaginationTokenException (400); the phantom pipeline Cause 1 left in the store takes this request off the empty-account path, so the same listing that AWS answers 200 is refused. Either way the divergence stands on its own: for this recorded request the emulator returns 400 and AWS returns 200 with an empty list, and a listing of this account must not be refused.
Why: a client that lists pipelines to confirm an account is clean, or that drives a CRUD/teardown lifecycle by listing, gets a 400 error instead of a page. A 400 is a terminal client error for the SDKs, so the lifecycle aborts rather than reporting zero pipelines, and the step cannot be retried into success.
Fix: ListPipelines' handler — the pagination/resume path and the empty-page condition in it — so the empty-account answer does not depend on leftover state, together with Cause 1's validation so no unrefused create can seed that state.
Traces: osis-pipeline-crud-error-paths#task#11. Code context: services/service-com-amazonaws-osis-amazonopensearchingestionservice/src/ops/list_pipelines.rs lines 182-208.

Neither cause is covered by an open osis issue: 20261123T050102Z-osis-listpipelineblueprints-... is about the ListPipelineBlueprints catalog, and 20261128T015720Z-osis-getpipeline-publishes-ingestendpointurls-... is about GetPipeline/StopPipeline endpoint URLs.

## Evidence
Replay of trace set simparity-wire-aws-v1 (30 steps, 24 passed, score 80.0%).

Cause 1 — fixture osis-pipeline-crud-error-paths, step task#3, operation CreatePipeline:
  expected status 400, actual status 200
  $.message: missing (expected "pipelineConfigurationBody is invalid with the following errors: [ValidationMessage(message=Unable to assume the STS role arn:aws:iam::000000000000:role/sim2real-osis-absent-role. This role must contain a trust relationship with 'osis-pipelines.amazonaws.com'.)]", got None)
  $headers.x-amzn-errortype: missing (expected '<shaped-not-asserted>', got None)
  divergence_key: service=osis|CreatePipeline|status=400->200|keys=$.message,$headers.x-amzn-errortype,status

Cause 2 — fixture osis-pipeline-crud-error-paths, step task#11, operation ListPipelines:
  expected status 200, actual status 400
  $.Pipelines: missing (expected [], got None)
  divergence_key: service=osis|ListPipelines|status=200->400|keys=$.Pipelines,status

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire fixture corpus (trace set simparity-wire-aws-v1).
2. Cause 1: replay fixture osis-pipeline-crud-error-paths step task#3 — POST /2022-01-01/osis/createPipeline with a PipelineConfigurationBody whose sink `aws` container sets sts_role_arn to an IAM role ARN the account holds no role under. Expect HTTP 400 ValidationException whose message is the pipelineConfigurationBody-invalid envelope wrapping "Unable to assume the STS role <that ARN>. This role must contain a trust relationship with 'osis-pipelines.amazonaws.com'.", with x-amzn-errortype set; the emulator answers HTTP 200 and returns a created Pipeline.
3. Cause 2: replay the same fixture through step task#11 — GET /2022-01-01/osis/listPipelines for an account that holds no pipeline. Expect HTTP 200 with "Pipelines": []; the emulator answers HTTP 400 with no Pipelines member.
