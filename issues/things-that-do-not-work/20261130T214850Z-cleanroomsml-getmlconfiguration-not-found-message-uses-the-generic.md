Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: cleanroomsml.ml-configuration-put-replace-delete-round-trip cleanroomsml.ml-configuration-put-replaces-and-delete-clears
Issue-Shape-Id: com.amazonaws.cleanroomsml#AWSStarkControlService
Issue-Key: cleanroomsml.ml-configuration-put-replace-delete-round-trip|run#36|AssertionError|assert got == ("ResourceNotFoundException", gone), (
Issue-Key: cleanroomsml.ml-configuration-put-replaces-and-delete-clears|run#22|AssertionError|assert before == missing, f"a membership with no ML configuration answered {before!r}"
Issue-Commit: c3c01782a69baf87881645fc32ae4ec817a2364c

# cleanroomsml GetMLConfiguration not-found message uses the generic "does not exist" wording instead of AWS's "ML Configuration not found for membership ID: <id>."

> _Note: this issue was identified against the code base at commit `c3c01782a69baf87881645fc32ae4ec817a2364c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetMLConfiguration

## Description
Cause 1 of 1: the ResourceNotFoundException message GetMLConfiguration returns for a membership that holds no ML configuration is worded with this service's generic not-found sentence rather than the sentence Clean Rooms ML words this refusal with.

AWS: Smithy (services/service-com-amazonaws-cleanroomsml-awsstarkcontrolservice/smithy-model/com-amazonaws-cleanroomsml-awsstarkcontrolservice.json): GetMLConfiguration GET /memberships/{membershipIdentifier}/ml-configurations, errors include ResourceNotFoundException (httpError 404, "The resource you are requesting does not exist."); ResourceNotFoundException models `message` and nothing else, so the model does not state the sentence — recorded behavior only for the wording. Both recordings show AWS refusing a membership with no ML configuration (never configured, and configured then deleted) with HTTP 404, code `ResourceNotFoundException`, message `ML Configuration not found for membership ID: <membershipIdentifier>.` The fixed text is `ML Configuration not found for membership ID: ` and the trailing `.`; the only variable part is the `membershipIdentifier` taken from the request URI label (both recordings' own UUIDs merely fill that slot and are not part of the requirement).

Emulator: answers code `ResourceNotFoundException` (status is correct) with message `ML Configuration <membershipIdentifier> does not exist.` — e.g. 'ML Configuration a94318be-a5b6-4458-a5b4-28ef16b0b7ab does not exist.' after a DeleteMLConfiguration, and 'ML Configuration e5175ea0-e246-4c4e-9882-a091a1565e5f does not exist.' for a membership that was never configured. The kind token is right, the sentence is not: `crate::state::resource_not_found` has only two wordings (`"{kind}: {identifier} not found."` for kinds listed in KINDS_WORDED_AS_NOT_FOUND, else `"{kind} {identifier} does not exist."`) and KIND_ML_CONFIGURATION takes the second, while this kind needs a third sentence that names the identifier as a membership ID.

Why: a client that keys on the refusal text — a round-trip assertion, an idempotent-delete path that tolerates "not found for membership ID", a log/alarm pattern, or any test comparing the error message against AWS — sees a message AWS never emits and treats a correctly-absent configuration as an unknown failure. The same generic sentence is produced for DeleteMLConfiguration's repeat-delete refusal through the same helper, so the divergence is not confined to the read path.

Fix: the not-found message construction for the ML-configuration kind — the ResourceNotFoundException payload factory in this service's state (the branch selection in `resource_not_found`), consumed by the GetMLConfiguration handler (and DeleteMLConfiguration's equivalent refusal). The status (404) and the error code already match; only the sentence for this kind must be produced as AWS words it, with the membership identifier from the request filling the variable slot.

Traces: cleanroomsml.ml-configuration-put-replace-delete-round-trip (asserts the read after DeleteMLConfiguration), cleanroomsml.ml-configuration-put-replaces-and-delete-clears (asserts the read before any put). Note PutMLConfiguration/GetMLConfiguration/DeleteMLConfiguration themselves succeeded in these runs — the open issue 20261127T085901Z-cleanroomsml-putmlconfiguration-stub.md does not cover this wording, and the resolved 20261127T085901Z-cleanroomsml-getmlconfiguration-stub.md left this message diverging. Code citations: services/service-com-amazonaws-cleanroomsml-awsstarkcontrolservice/src/state.rs lines 1560-1582 (KIND_ML_CONFIGURATION and `resource_not_found`), services/service-com-amazonaws-cleanroomsml-awsstarkcontrolservice/src/ops/get_ml_configuration.rs lines 153-163.

## Evidence
Expected (both checks, AWS): HTTP 404, Error.Code = ResourceNotFoundException, Error.Message = "ML Configuration not found for membership ID: <membershipIdentifier>."

Actual (emulator): HTTP 404, Error.Code = ResourceNotFoundException, Error.Message = "ML Configuration <membershipIdentifier> does not exist."

Replay output:
- cleanroomsml.ml-configuration-put-replace-delete-round-trip: AssertionError: reading the deleted configuration returned ('ResourceNotFoundException', 'ML Configuration a94318be-a5b6-4458-a5b4-28ef16b0b7ab does not exist.')
- cleanroomsml.ml-configuration-put-replaces-and-delete-clears: AssertionError: a membership with no ML configuration answered ('ResourceNotFoundException', 'ML Configuration e5175ea0-e246-4c4e-9882-a091a1565e5f does not exist.')

The UUIDs above are per-run values filling the message's variable slot; the divergence is in the fixed text of the sentence.

## Steps to Reproduce
1. cleanrooms: CreateCollaboration (creatorMemberAbilities CAN_QUERY, CAN_RECEIVE_RESULTS), then CreateMembership -> membershipIdentifier M.
2. cleanroomsml: GetMLConfiguration(membershipIdentifier=M) on the never-configured membership. Observe HTTP 404 with message "ML Configuration M does not exist." instead of "ML Configuration not found for membership ID: M."
3. PutMLConfiguration(membershipIdentifier=M, defaultOutputLocation={roleArn, destination.s3Destination.s3Uri}) then DeleteMLConfiguration(membershipIdentifier=M).
4. GetMLConfiguration(membershipIdentifier=M) again — same diverging message. A second DeleteMLConfiguration(membershipIdentifier=M) produces the same generic sentence via the same helper.
