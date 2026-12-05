Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cleanroomsml.cancel-inference-job-foreign-membership-arn-rejected cleanroomsml.ml-configuration-role-without-output-write-rejected
Issue-Shape-Id: com.amazonaws.cleanroomsml#AWSStarkControlService
Issue-Key: cleanroomsml.cancel-inference-job-foreign-membership-arn-rejected|run#7|AssertionError|assert got == (
Issue-Key: cleanroomsml.ml-configuration-role-without-output-write-rejected|run#25|AssertionError|assert stored == (
Issue-Commit: 5bcfcbb73e9a838f250cd71a8c127d1a8c26c124

# cleanroomsml not-found refusals use the wrong sentence: CancelTrainedModelInferenceJob omits the colon after the kind, GetMLConfiguration uses the generic does-not-exist wording

> _Note: this issue was identified against the code base at commit `5bcfcbb73e9a838f250cd71a8c127d1a8c26c124`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CancelTrainedModelInferenceJob

## Description
Two causes, both in the ResourceNotFoundException message this service builds for an identifier it cannot resolve. 2 causes.

Cause 1 of 2: CancelTrainedModelInferenceJob's ResourceNotFoundException message omits the colon after the resource kind.
AWS: Smithy (services/service-com-amazonaws-cleanroomsml-awsstarkcontrolservice/smithy-model/com-amazonaws-cleanroomsml-awsstarkcontrolservice.json): CancelTrainedModelInferenceJob PATCH /memberships/{membershipIdentifier}/trained-model-inference-jobs/{trainedModelInferenceJobArn}, input membershipIdentifier (UUID, @length 36..36, pattern ^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$) and trainedModelInferenceJobArn (TrainedModelInferenceJobArn, @length 20..2048, pattern ^arn:aws[-a-z]*:cleanrooms-ml:[-a-z0-9]+:[0-9]{12}:membership/<uuid>/trained-model-inference-job/[-a-zA-Z0-9_/.]+$), modeled errors AccessDeniedException (403), ConflictException (409), ResourceNotFoundException (httpError 404, "The resource you are requesting does not exist."), ThrottlingException (429), ValidationException (400). ResourceNotFoundException models a required `message` and nothing else, so the model does not state the sentence — recorded behavior only for the wording. The recorded behavior shows AWS refusing a cancel whose ARN names no job under the membership the ARN itself names with HTTP 404, code `ResourceNotFoundException` and message `Trained Model Inference Job: <trainedModelInferenceJobArn> does not exist.` The fixed text is `Trained Model Inference Job: ` and the trailing ` does not exist.`; the only variable part is the inference-job ARN taken verbatim from the request's URI label (the run's own UUIDs merely fill that slot and are not part of the requirement).
Emulator: answers the right status (404) and the right code, but the message `Trained Model Inference Job <trainedModelInferenceJobArn> does not exist.` — the colon after the kind is missing. `crate::state::resource_not_found` (services/.../src/state.rs lines 1665-1680) offers only two sentences — `"{kind}: {identifier} not found."` for the kinds in KINDS_WORDED_AS_NOT_FOUND (today only KIND_CONFIGURED_MODEL_ALGORITHM) and otherwise `"{kind} {identifier} does not exist."` — and KIND_TRAINED_MODEL_INFERENCE_JOB falls into the second. AWS's sentence for this kind is a THIRD combination, `"{kind}: {identifier} does not exist."`, which the helper cannot currently produce, so adding the kind to KINDS_WORDED_AS_NOT_FOUND would only swap in the wrong tail.
Why: a client keying on the refusal text — an idempotent-cancel path that tolerates "does not exist", a log/alarm pattern, or any test comparing the message against AWS — sees a sentence AWS never emits and treats a correctly-absent job as an unknown failure. Because the kind is also the gate the check uses to tell "no such job under this membership" (404) apart from "ARN belongs to another membership" (ValidationException), the wrong text also masks which of the two refusals happened.
Fix: the not-found message construction for the trained-model-inference-job kind — the sentence selection in `resource_not_found` in this service's state, consumed by the CancelTrainedModelInferenceJob handler's refusal. The status (404) and the error code already match; only the sentence must be produced as AWS words it, with the request's ARN filling the variable slot. The helper needs a third wording rather than a reshuffle of the existing two.
Traces: cleanroomsml.cancel-inference-job-foreign-membership-arn-rejected.

Cause 2 of 2: GetMLConfiguration's ResourceNotFoundException message for a membership that holds no ML configuration.
AWS: Smithy: GetMLConfiguration GET /memberships/{membershipIdentifier}/ml-configurations, modeled errors AccessDeniedException (403), ResourceNotFoundException (httpError 404), ThrottlingException (429), ValidationException (400); ResourceNotFoundException models `message` only, so the model does not state the sentence — recorded behavior only for the wording. AWS refuses a read for a membership that holds no ML configuration with HTTP 404, code `ResourceNotFoundException` and message `ML Configuration not found for membership ID: <membershipIdentifier>.` The fixed text is `ML Configuration not found for membership ID: ` plus the trailing `.`; the only variable part is the membership identifier from the request's URI label.
Emulator: answers 404 with `ML Configuration <membershipIdentifier> does not exist.`, the generic second wording of `resource_not_found` applied to KIND_ML_CONFIGURATION (state.rs lines 1650-1680).
Why: a client that reads back after a refused assignment to decide whether the membership is configured compares against a sentence AWS never emits, so "correctly absent" reads as an unrecognised error and idempotency logic takes the wrong branch.
Fix: same component as Cause 1 — the ML-configuration branch of the sentence selection in `resource_not_found`, consumed by the GetMLConfiguration handler (services/.../src/ops/get_ml_configuration.rs). Status and code already match; only the sentence must change.
Note: the same wording is described by the open issues 20261130T214850Z-cleanroomsml-getmlconfiguration-not-found-message-uses-the-generic.md (behavioral, keyed to the two ml-configuration put/delete round-trip checks) and 20261201T042330Z-cleanroomsml-ml-configuration-not-found-refusal-uses-the.md (wire, keyed to fixture cleanroomsml-ml-configuration-lifecycle task#15/task#16). Neither carries this check's replay key, so this check is filed here with its own binding. The PutMLConfiguration write-access refusal of 20261201T042330Z-cleanroomsml-putmlconfiguration-skips-the-output-location-write-access.md is NOT part of this issue: in this run the put was correctly refused with HTTP 403 AccessDeniedException and the documented message, and nothing was persisted.
Traces: cleanroomsml.ml-configuration-role-without-output-write-rejected.

## Evidence
Cause 1 — check cleanroomsml.cancel-inference-job-foreign-membership-arn-rejected, CancelTrainedModelInferenceJob(membershipIdentifier=<the membership the ARN names>, trainedModelInferenceJobArn=<arn for a job that does not exist>):
  Expected: HTTP 404, Error.Code = ResourceNotFoundException, Error.Message = "Trained Model Inference Job: <trainedModelInferenceJobArn> does not exist."
  Actual:   HTTP 404, Error.Code = ResourceNotFoundException, Error.Message = "Trained Model Inference Job <trainedModelInferenceJobArn> does not exist."
  Replay detail: AssertionError: cancelling under the ARN's own membership returned ('ResourceNotFoundException', 'Trained Model Inference Job arn:aws:cleanrooms-ml:us-west-2:000000000000:membership/049a7962-43d9-4d87-b931-70a43086e626/trained-model-inference-job/5e6292d8-f9ce-4ec1-b94f-c3a1fdf9c153 does not exist.')
  Fixed text of the message: "Trained Model Inference Job: " + " does not exist."; variable part: the trainedModelInferenceJobArn from the request (the region, account, membership UUID and job UUID above are this run's values filling that slot). The check failed on this first assertion, so the follow-on ValidationException ("Resource <arn> must belong to membership Id <membershipId>.") for an ARN sent under a second membership was never exercised and is not claimed here.

Cause 2 — check cleanroomsml.ml-configuration-role-without-output-write-rejected, GetMLConfiguration(membershipIdentifier=M) after a PutMLConfiguration that was correctly refused:
  Expected: HTTP 404, Error.Code = ResourceNotFoundException, Error.Message = "ML Configuration not found for membership ID: <membershipIdentifier>."
  Actual:   HTTP 404, Error.Code = ResourceNotFoundException, Error.Message = "ML Configuration <membershipIdentifier> does not exist."
  Replay detail: AssertionError: the refused put should store nothing, the read returned ('ResourceNotFoundException', 'ML Configuration 1f162293-c8c4-4d89-84fb-97844fe01222 does not exist.')
  Fixed text: "ML Configuration not found for membership ID: " + "."; variable part: the membership identifier from the request URI label (the UUID above is this run's value). Note the preceding PutMLConfiguration DID refuse with AccessDeniedException and the documented "Role <roleArn> does not have write access to S3 URI <s3Uri>." message and persisted nothing — the read's status (404) and code are also right; only the sentence diverges.

Code: services/service-com-amazonaws-cleanroomsml-awsstarkcontrolservice/src/state.rs lines 1631-1680 (KIND_TRAINED_MODEL_INFERENCE_JOB, KIND_ML_CONFIGURATION, `resource_not_found`, KINDS_WORDED_AS_NOT_FOUND); services/service-com-amazonaws-cleanroomsml-awsstarkcontrolservice/src/ops/cancel_trained_model_inference_job.rs lines 224-238 (the refusal for an ARN the membership holds no job for).

## Steps to Reproduce
Cause 1:
1. cleanrooms: CreateCollaboration(members=[], creatorMemberAbilities=[CAN_QUERY, CAN_RECEIVE_RESULTS], queryLogStatus=DISABLED), then CreateMembership -> membershipIdentifier M1.
2. Build a well-formed but unused job ARN A = arn:aws:cleanrooms-ml:<region>:<account>:membership/M1/trained-model-inference-job/<fresh uuid>.
3. cleanroomsml: CancelTrainedModelInferenceJob(membershipIdentifier=M1, trainedModelInferenceJobArn=A). Observe HTTP 404 with message "Trained Model Inference Job A does not exist." instead of "Trained Model Inference Job: A does not exist.".
4. Re-replay check cleanroomsml.cancel-inference-job-foreign-membership-arn-rejected.

Cause 2:
1. s3: create a bucket B; iam: create a role R trusted by cleanrooms-ml.amazonaws.com with NO s3:PutObject on B.
2. cleanrooms: CreateCollaboration then CreateMembership -> membershipIdentifier M2.
3. cleanroomsml: PutMLConfiguration(membershipIdentifier=M2, defaultOutputLocation={roleArn=R, destination.s3Destination.s3Uri=s3://B/lookalike/}) — correctly refused 403 AccessDeniedException.
4. cleanroomsml: GetMLConfiguration(membershipIdentifier=M2). Observe HTTP 404 with message "ML Configuration M2 does not exist." instead of "ML Configuration not found for membership ID: M2.".
5. Re-replay check cleanroomsml.ml-configuration-role-without-output-write-rejected.
