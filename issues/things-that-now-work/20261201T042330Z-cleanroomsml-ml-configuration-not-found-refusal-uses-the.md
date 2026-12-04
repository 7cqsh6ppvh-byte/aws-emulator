Issue-Source: trace-sweep-divergence
Issue-Trace: cleanroomsml-ml-configuration-lifecycle
Issue-Step: task#15
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: cleanroomsml-ml-configuration-lifecycle
Issue-Shape-Id: com.amazonaws.cleanroomsml#AWSStarkControlService
Issue-Key: cleanroomsml|GetMLConfiguration|4xx->4xx|$.message
Issue-Key: cleanroomsml|DeleteMLConfiguration|4xx->4xx|$.message
Issue-Commit: e7c5c40318f1c439ecc60f367298f5a997ca73ac

# cleanroomsml ML-configuration not-found refusal uses the generic does-not-exist sentence on read and delete

> _Note: this issue was identified against the code base at commit `e7c5c40318f1c439ecc60f367298f5a997ca73ac`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetMLConfiguration

## Description
Two causes, both the same wrong sentence produced by this service's shared not-found payload factory for the ML-configuration kind, on the two operations that refuse an unconfigured membership. 2 causes.

Cause 1 of 2: GetMLConfiguration's ResourceNotFoundException message.
AWS: Smithy (services/service-com-amazonaws-cleanroomsml-awsstarkcontrolservice/smithy-model/com-amazonaws-cleanroomsml-awsstarkcontrolservice.json): GetMLConfiguration GET /memberships/{membershipIdentifier}/ml-configurations, modeled errors AccessDeniedException (403), ResourceNotFoundException (httpError 404, "The resource you are requesting does not exist."), ThrottlingException (429), ValidationException (400). ResourceNotFoundException models a required `message` and nothing else, so the model does not state the sentence — recorded behavior only for the wording. The recording shows AWS refusing a read for a membership that holds no ML configuration with HTTP 404, code ResourceNotFoundException and message `ML Configuration not found for membership ID: <membershipIdentifier>.` The fixed text is `ML Configuration not found for membership ID: ` plus the trailing `.`; the only variable part is the membership identifier taken from the request URI label (the recording's own UUID merely fills that slot).
Emulator: answers the right status (404) and the right code, but the message `ML Configuration <membershipIdentifier> does not exist.` src/state.rs `resource_not_found` has only two wordings — `"{kind}: {identifier} not found."` for the kinds listed in KINDS_WORDED_AS_NOT_FOUND, otherwise `"{kind} {identifier} does not exist."` — and KIND_ML_CONFIGURATION falls into the second, while this kind needs a third sentence that names the identifier as a membership ID.
Why: a client keying on the refusal text — an idempotent-delete path, a round-trip assertion, a log or alarm pattern, or any comparison against AWS's message — sees a sentence AWS never emits and treats a correctly-absent configuration as an unknown failure.
Fix: the not-found message construction for the ML-configuration kind in this service's state (the branch selection in `resource_not_found`), consumed by the GetMLConfiguration handler. Status and error code already match; only the sentence must be produced as AWS words it, with the request's membership identifier filling the variable slot.
Traces: cleanroomsml-ml-configuration-lifecycle#task#15.

Cause 2 of 2: DeleteMLConfiguration's ResourceNotFoundException message.
AWS: Smithy: DeleteMLConfiguration DELETE /memberships/{membershipIdentifier}/ml-configurations, modeled errors include ResourceNotFoundException (httpError 404). Recorded behavior only for the wording: a delete for a membership holding no ML configuration (here, a repeat delete) is refused with HTTP 404, code ResourceNotFoundException and the SAME sentence `ML Configuration not found for membership ID: <membershipIdentifier>.`, same fixed text and same single variable part.
Emulator: answers 404 with `ML Configuration <membershipIdentifier> does not exist.`, via the same `resource_not_found` branch, so the delete path diverges independently of the read path and must be re-replayed on its own.
Why: the repeat-delete/cleanup path is exactly where clients match on the not-found text to decide the resource is already gone; the wrong sentence turns a benign already-deleted result into an unrecognised error.
Fix: same component — the ML-configuration branch of `resource_not_found` in this service's state, consumed by the DeleteMLConfiguration handler's refusal.
Traces: cleanroomsml-ml-configuration-lifecycle#task#16.

The open behavioral issue 20261130T214850Z-cleanroomsml-getmlconfiguration-not-found-message-uses-the-generic.md describes the same wording from the behavioral suite but carries no wire replay key, so these two fixture steps are not covered by it and are filed here with their replay bindings.

## Evidence
Cause 1 — fixture cleanroomsml-ml-configuration-lifecycle step task#15, GetMLConfiguration:
  Expected: HTTP 404, ResourceNotFoundException, message "ML Configuration not found for membership ID: <membershipIdentifier>." (recording: "ML Configuration not found for membership ID: f23505db-4d10-47cc-8cb9-d58bbc1dbe6d.")
  Actual:   HTTP 404, ResourceNotFoundException, message "ML Configuration f23505db-4d10-47cc-8cb9-d58bbc1dbe6d does not exist."
  Replay detail: "$.message: value_mismatch".

Cause 2 — fixture cleanroomsml-ml-configuration-lifecycle step task#16, DeleteMLConfiguration:
  Expected: HTTP 404, ResourceNotFoundException, message "ML Configuration not found for membership ID: <membershipIdentifier>."
  Actual:   HTTP 404, ResourceNotFoundException, message "ML Configuration f23505db-4d10-47cc-8cb9-d58bbc1dbe6d does not exist."
  Replay detail: "$.message: value_mismatch".

The UUID in both messages is the request's membership identifier filling the template's single variable slot; the divergence is in the sentence's fixed text. Code: services/service-com-amazonaws-cleanroomsml-awsstarkcontrolservice/src/state.rs lines 1560-1590 (KIND_ML_CONFIGURATION, `resource_not_found`, KINDS_WORDED_AS_NOT_FOUND).

## Steps to Reproduce
1. cleanrooms: CreateCollaboration, then CreateMembership -> membershipIdentifier M.
2. cleanroomsml: PutMLConfiguration(membershipIdentifier=M, defaultOutputLocation={roleArn, destination.s3Destination.s3Uri}), then DeleteMLConfiguration(membershipIdentifier=M).
3. GetMLConfiguration(membershipIdentifier=M): observe HTTP 404 with "ML Configuration M does not exist." instead of "ML Configuration not found for membership ID: M.".
4. DeleteMLConfiguration(membershipIdentifier=M) again: observe HTTP 404 with the same generic sentence instead of AWS's.
5. Replay fixture cleanroomsml-ml-configuration-lifecycle steps task#15 and task#16.
