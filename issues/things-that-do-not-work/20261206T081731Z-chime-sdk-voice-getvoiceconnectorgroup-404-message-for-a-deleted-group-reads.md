Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: chime-sdk-voice.voice-connector-group-with-members-delete-rejected
Issue-Shape-Id: com.amazonaws.chimesdkvoice#ChimeSDKTelephonyService
Issue-Key: chime-sdk-voice.voice-connector-group-with-members-delete-rejected|run#23|AssertionError|assert gone == f"Could not find VoiceConnectorGroup for Id: '{group_id}'", (
Issue-Commit: 9148351ce7ab1f81968b771e89b8863fc3c8e5f5

# GetVoiceConnectorGroup 404 message for a deleted group reads "for voice connector group id '<id>'" where the behavioral corpus requires "for Id: '<id>'"

> _Note: this issue was identified against the code base at commit `9148351ce7ab1f81968b771e89b8863fc3c8e5f5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetVoiceConnectorGroup

## Description
REOPENS 20261203T123048Z-chime-sdk-voice-voiceconnectorgroup-404-answers-one-generic-sentence-instead-of.md: its fix left the call refused with a message the behavioral corpus does not accept. That fixed issue's Cause 1 of 3 re-worded GetVoiceConnectorGroup's NotFoundException from `Could not find VoiceConnectorGroup for Id: '<id>'` to `Could not find VoiceConnectorGroup for voice connector group id '<id>'`, citing the simparity-wire-aws-v1 fixtures; the simparity-behavioral-aws-v1 check below asserts the FORMER sentence for the same operation and the same condition, so after that fix this read-back refusal now diverges. This is not a new defect report: it is the same `$.Message` requirement for the same operation, re-surfacing from the other corpus, and the two recorded expectations for GetVoiceConnectorGroup's 404 sentence must be reconciled in one place before either corpus can pass.

This issue carries 1 cause.

Cause 1 of 1: GetVoiceConnectorGroup on a Voice Connector group id that no longer names a stored group (here, the id of a group the same check had just emptied and successfully deleted) answers 404 NotFoundException — the correct status and the correct error shape — with a `Message` the behavioral corpus does not accept.
  AWS: Smithy (services/service-com-amazonaws-chimesdkvoice-chimesdktelephonyservice/smithy-model/com-amazonaws-chimesdkvoice-chimesdktelephonyservice.json): GetVoiceConnectorGroup, HTTP GET /voice-connector-groups/{VoiceConnectorGroupId}, success 200; sole input member VoiceConnectorGroupId (NonEmptyString, pattern \S, @required, @httpLabel); modeled error NotFoundException (errorKind client, httpError 404, doc "The requested resource couldn't be found."). The model does not fix the message text, so for the wording this is recorded behavior only. The behavioral recording this check replays shows the deleted group answering 404 NotFoundException with `Message` = `Could not find VoiceConnectorGroup for Id: '<VoiceConnectorGroupId>'`. Message template: fixed text `Could not find VoiceConnectorGroup for Id: '` + `'`, with the single variable part being the `VoiceConnectorGroupId` echoed from the request's URI label (the 22-char id in one run's output fills that slot and is not part of the requirement).
  Emulator: answers 404 NotFoundException with `Message` = `Could not find VoiceConnectorGroup for voice connector group id '<VoiceConnectorGroupId>'` — the id is still echoed and still single-quoted, but the fixed text names the id by the input member's prose words instead of the `Id: ` label. Status, error shape and `Code` are correct; only the fixed half of the sentence diverges. Every other assertion of the check passes: the non-empty delete is refused with BadRequestException and the exact sentence `Cannot delete VoiceConnectorGroup '<id>' with associated voice connectors.`, the refused delete leaves the group's Name and item Priority untouched, the emptied group deletes, and the former member connector survives unchanged.
  Why: a client that recognises an already-deleted group by exact match on the refusal sentence — idempotent-delete handling, poll-until-gone loops, assertions in SDK integration suites — does not recognise this text and treats the response as an unknown failure, even though the status (404) and the shape (NotFoundException) are the ones it expects. Because the status and shape are identical across every group lookup failure, the sentence is the only signal a consumer has, so a sentence AWS does not emit for this operation is a behavioral break even with the right code.
  Fix: the GetVoiceConnectorGroup not-found payload — the per-operation NotFoundException message helper this operation's handler calls, in the service's state module's message helpers. The reconciliation belongs there and nowhere else: one sentence must satisfy both the wire fixture replayed by the fixed issue above and this behavioral check, so pick the text AWS actually emits for a GET of an absent group id and make that one helper the only place it is written (file and line citations under Traces).
  Traces: behavioral check chime-sdk-voice.voice-connector-group-with-members-delete-rejected (simparity-behavioral-aws-v1), at the read-back after the successful delete. Code: services/service-com-amazonaws-chimesdkvoice-chimesdktelephonyservice/src/ops/get_voice_connector_group.rs lines 167-172 call crate::state::get_voice_connector_group_not_found(&input.voice_connector_group_id); that helper is services/service-com-amazonaws-chimesdkvoice-chimesdktelephonyservice/src/state.rs lines 258-263, which formats `"Could not find VoiceConnectorGroup for voice connector group id '{voice_connector_group_id}'"`. Its sibling per-operation helpers for the same resource are update_voice_connector_group_not_found (state.rs lines 268-272) and delete_voice_connector_group_not_found (state.rs lines 277-281).

## Evidence
Behavioral check chime-sdk-voice.voice-connector-group-with-members-delete-rejected — verdict: mismatch.

The check creates a Voice Connector, creates a group whose single item names it with Priority 3, confirms the non-empty delete is refused (BadRequestException, "Cannot delete VoiceConnectorGroup '<id>' with associated voice connectors.") and that the group survives the refusal, empties the group via UpdateVoiceConnectorGroup, deletes it successfully, then re-reads it until it answers NotFoundException and asserts on that message:

    gone = _until_gone(lambda: voice.get_voice_connector_group(VoiceConnectorGroupId=group_id), "the group")
    assert gone == f"Could not find VoiceConnectorGroup for Id: '{group_id}'"

Failure as reported by the suite:

    File "check_chime_sdk_voice_voice_connector_group_with_members_delete_rejected.py", line 132, in run
      assert gone == f"Could not find VoiceConnectorGroup for Id: '{group_id}'"
    AssertionError: the deleted group answered NotFoundException with "Could not find VoiceConnectorGroup for voice connector group id '1618cab408c3ae9a54afa'"

Expected (behavioral corpus): HTTP 404, NotFoundException, Message = "Could not find VoiceConnectorGroup for Id: '<VoiceConnectorGroupId>'".
Actual (emulator):            HTTP 404, NotFoundException, Message = "Could not find VoiceConnectorGroup for voice connector group id '<VoiceConnectorGroupId>'".

Fixed text vs values: the diverging part is entirely FIXED text — `for Id: '` … `'` versus `for voice connector group id '` … `'`. The only variable part of either form is the VoiceConnectorGroupId taken from the request's URI label; `1618cab408c3ae9a54afa` above is that one run's generated group id filling the slot and is not part of the requirement (the connector id, group name and timestamps in the run are likewise per-run values).

Conflicting prior expectation, recorded here so the fixer sees both: the FIXED issue 20261203T123048Z-chime-sdk-voice-voiceconnectorgroup-404-answers-one-generic-sentence-instead-of.md asserts the opposite direction for this same operation and condition (expected "Could not find VoiceConnectorGroup for voice connector group id '<id>'", actual at the time "Could not find VoiceConnectorGroup for Id: '<id>'", grounded in wire fixtures chime-sdk-voice-voice-connector-group-not-found-and-list#task#2 and chime-sdk-voice-voice-connector-group-validation-and-not-found#task#4). Both corpora exercise a GET of a group id no record holds and they pin different sentences; a fix that satisfies only one re-breaks the other, so both must be re-replayed together.

The related open issue 20261205T042508Z-chime-sdk-voice-listvoiceconnectorterminationcredentials-404-uses-the-generic-connector-not-found.md reports the same shape of fault for a different operation (ListVoiceConnectorTerminationCredentials) and does not carry this operation or this sentence.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay behavioral check chime-sdk-voice.voice-connector-group-with-members-delete-rejected (suite simparity-behavioral-aws-v1, service chime-sdk-voice).
2. Equivalently, by hand against the emulator:
   a. CreateVoiceConnector with any valid Name, the caller's region and RequireEncryption=false; note the VoiceConnectorId and poll GetVoiceConnector until it stops answering NotFoundException.
   b. CreateVoiceConnectorGroup with any valid Name and VoiceConnectorItems=[{VoiceConnectorId: <that id>, Priority: 3}]; note the VoiceConnectorGroupId and poll GetVoiceConnectorGroup until the group lists that one connector.
   c. DeleteVoiceConnectorGroup on that id and observe it is correctly refused: HTTP 400, BadRequestException, Message "Cannot delete VoiceConnectorGroup '<group-id>' with associated voice connectors."; GetVoiceConnectorGroup still reports the original Name and Priority 3.
   d. UpdateVoiceConnectorGroup with the same Name and VoiceConnectorItems=[] and poll until the group lists no connectors.
   e. DeleteVoiceConnectorGroup on that id — it now succeeds (204).
   f. GET /voice-connector-groups/<that group id> again.
3. Observe HTTP 404 with NotFoundException and Message = "Could not find VoiceConnectorGroup for voice connector group id '<group-id>'".
4. The behavioral corpus requires Message = "Could not find VoiceConnectorGroup for Id: '<group-id>'" — same status, same error shape, different fixed text.
5. Before submitting, re-replay BOTH this check and the wire fixtures named in the Evidence (chime-sdk-voice-voice-connector-group-not-found-and-list#task#2 and chime-sdk-voice-voice-connector-group-validation-and-not-found#task#4), since those two currently pin the other sentence for the same operation.
