Issue-Source: trace-sweep-divergence
Issue-Trace: sagemaker-lineage-query-deleted-context-refused
Issue-Step: task#8
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: sagemaker-lineage-query-deleted-context-refused
Issue-Shape-Id: com.amazonaws.sagemaker#SageMaker
Issue-Key: sagemaker|QueryLineage|4xx->4xx|$.Message
Issue-Commit: 0841a55996ced9c69dfaf4f83414a5fe71ee1c40

# sagemaker QueryLineage ResourceNotFound names the generic noun "Resource" instead of the lineage entity type AWS quotes

> _Note: this issue was identified against the code base at commit `0841a55996ced9c69dfaf4f83414a5fe71ee1c40`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
QueryLineage

## Description
Cause 1 of 1: QueryLineage's ResourceNotFound refusal for a start ARN that no longer exists carries a generic "Resource" noun instead of the lineage entity type named by the ARN.

AWS: QueryLineage takes StartArns (list, @length 0..1) and models exactly one error, ResourceNotFound (Smithy: com.amazonaws.sagemaker#ResourceNotFound, errorKind client, httpError 400, member Message -> FailureReason @length 0..1024, doc "Resource being access is not found."). The model does not state the message text, so for the wording this is recorded behavior only: the recording shows SageMaker refusing a QueryLineage whose single StartArn points at a deleted context with HTTP 400 / ResourceNotFound and the message "Context '<arn>' does not exist." The fixed text of that template is "<EntityType> '" + "' does not exist."; the variable parts are (a) the entity-type noun, derived from the resource segment of the ARN the client submitted in StartArns ("context/..." -> "Context", and correspondingly "Artifact", "Action", "Experiment", "Trial", "TrialComponent" for the other lineage entity types), and (b) the ARN itself, echoed verbatim from the request. The account id, region and entity name inside the ARN are per-environment values, not part of the requirement.

Emulator: the HTTP status (400) and the error code (ResourceNotFound) match, but $.Message is "Resource '<arn>' does not exist." — the entity-type noun is replaced by the literal word "Resource", i.e. the handler emits one hard-coded not-found string for every lineage entity type rather than deriving the noun from the submitted ARN's resource segment.

Why: a client that keys off the refusal text — a retry/branch that distinguishes a missing context from a missing artifact or trial component, a log scrape, or an assertion on the quoted entity type — cannot tell which lineage entity was absent, because every lineage not-found collapses onto the same sentence. Exception classification by code still works; everything that reads the message does not.

Fix: the QueryLineage handler's start-ARN resolution (the branch that raises ResourceNotFound when a StartArn does not resolve) must format the message from the entity type parsed out of the submitted ARN instead of a constant "Resource" noun; the same formatter should be used by the other lineage entity lookups so the noun always matches the ARN. Nothing about the status or the error shape needs to change.

Traces: sagemaker-lineage-query-deleted-context-refused#task#8 (QueryLineage after the context it starts from was deleted). Note: the open issue 20261109T123745Z-sagemaker-lineage-entity-describes-report-a-wrong-default.md also concerns SageMaker lineage responses, but it is about a wrong default lineage-group ARN on lineage-entity describes and does not cover this refusal message; no open issue carries this step's replay key (owned_by was empty for this cluster).

## Evidence
Fixture sagemaker-lineage-query-deleted-context-refused, step task#8, operation QueryLineage (service sagemaker).
Expected (recorded AWS): HTTP 400, ResourceNotFound, $.Message = "Context 'arn:aws:sagemaker:us-west-2:000000000000:context/sim2real-probe-smlin-up-e7d6007d' does not exist."
Actual (emulator):     HTTP 400, ResourceNotFound, $.Message = "Resource 'arn:aws:sagemaker:us-west-2:000000000000:context/sim2real-probe-smlin-up-e7d6007d' does not exist."
Replay verdict: mismatch, divergence_key service=sagemaker|QueryLineage|status=400->400|keys=$.Message. Status and error code agree; only the entity-type noun in the message diverges ("Context" -> "Resource"). The ARN shown is this recording's value filling the template, not a requirement.
Smithy evidence: QueryLineage errors = [ResourceNotFound] (client, httpError 400 defaulted); ResourceNotFound.Message -> FailureReason, @length 0..1024.

## Steps to Reproduce
1. Replay fixture sagemaker-lineage-query-deleted-context-refused against the emulator and stop at step task#8.
2. Equivalent by hand: CreateContext a lineage context, then DeleteContext it, then call QueryLineage with StartArns=[<that context ARN>].
3. Read the error response: the emulator answers 400 ResourceNotFound with Message "Resource '<arn>' does not exist." where AWS answers 400 ResourceNotFound with Message "Context '<arn>' does not exist." — the quoted entity-type noun must be derived from the submitted ARN's resource segment.
