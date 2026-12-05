Issue-Source: trace-sweep-divergence
Issue-Trace: chime-sdk-voice-voice-connector-not-found-and-list
Issue-Step: task#9
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: chime-sdk-voice-voice-connector-not-found-and-list chime-sdk-voice-voice-connector-not-found-errors
Issue-Shape-Id: com.amazonaws.chimesdkvoice#ChimeSDKTelephonyService
Issue-Key: chime-sdk-voice|ListVoiceConnectorTerminationCredentials|4xx->4xx|$.Message
Issue-Commit: d2f519fb395112af90648b4033cc177b1bffc9c7

# ListVoiceConnectorTerminationCredentials 404 uses the generic connector-not-found message instead of AWS's termination-credentials wording

> _Note: this issue was identified against the code base at commit `d2f519fb395112af90648b4033cc177b1bffc9c7`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListVoiceConnectorTerminationCredentials

## Description
Cause 1 of 1: ListVoiceConnectorTerminationCredentials answers a well-formed Voice Connector id that names no stored connector with the correct status (404) and the correct error shape (NotFoundException), but with the wrong `Message` text. The emulator reuses the shared top-level "connector not found" message helper instead of the wording AWS uses for this credentials sub-resource read.

AWS: Smithy (services/service-com-amazonaws-chimesdkvoice-chimesdktelephonyservice/smithy-model/com-amazonaws-chimesdkvoice-chimesdktelephonyservice.json) models ListVoiceConnectorTerminationCredentials with a single input member VoiceConnectorId (@httpLabel, @required, pattern ^([a-z0-9]{21,22}|[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})$), HTTP GET /voice-connectors/{VoiceConnectorId}/termination/credentials (success 200), output member Usernames (SensitiveStringList), and error NotFoundException (errorKind client, httpError 404, doc "The requested resource couldn't be found."). The model does not fix the message text, so for the wording this is recorded behavior only: the recording shows AWS answering 404 NotFoundException with Message = "Could not find VoiceConnector for <VoiceConnectorId>". Message template: the fixed text is "Could not find VoiceConnector for " and the single variable part is <VoiceConnectorId>, echoed verbatim from the request's URI label. Note the AWS form for this operation carries NO quotes around the id and uses the preposition "for" rather than "with Id".

Emulator: answers 404 NotFoundException but with Message = "Could not find VoiceConnector with Id '<VoiceConnectorId>'" — the generic top-level connector-read wording, with the id single-quoted. Status, error shape and x-amzn-errortype all match; only $.Message diverges.

Why: a client that branches on, logs, asserts against or pattern-matches the error message sees text AWS never emits for this operation. SDK integration tests, support tooling and alarm/retry rules written against AWS's documented wording for the termination-credentials read mis-route or fail against the emulator while passing against AWS; the per-operation message is also the only signal distinguishing which lookup failed, since the status and error shape are identical across all the connector sub-resource reads.

Fix: the operation's not-found path. ListVoiceConnectorTerminationCredentials must build its NotFoundException from a message helper specific to this read (fixed text "Could not find VoiceConnector for " + the request's VoiceConnectorId, unquoted) rather than from the shared top-level connector-not-found constructor. Belongs in the operation's handler plus the state module's message helpers (see Traces for the exact lines).

Related but NOT covering this: the open issue 20261201T013034Z-chime-sdk-voice-getvoiceconnectortermination-404-uses-the-generic-connector-not-found.md reports the same root pattern for GetVoiceConnectorTermination (whose AWS text is a different sentence, "Could not find VoiceConnector or Termination for voiceConnector '<id>'"), and 20261203T123048Z-chime-sdk-voice-voiceconnectorgroup-404-answers-one-generic-sentence-instead-of.md reports it for the VoiceConnectorGroup operations. Neither carries this operation, this message template, or this replay key.

Traces (examples of the defect, not the requirement): chime-sdk-voice-voice-connector-not-found-and-list#task#9 and chime-sdk-voice-voice-connector-not-found-errors#task#8, both ListVoiceConnectorTerminationCredentials on an absent connector id. Code: services/service-com-amazonaws-chimesdkvoice-chimesdktelephonyservice/src/ops/list_voice_connector_termination_credentials.rs lines 170-177 call crate::state::voice_connector_not_found(&input.voice_connector_id), the generic helper shared with the top-level connector reads.

## Evidence
Fixture chime-sdk-voice-voice-connector-not-found-and-list, step task#9, operation ListVoiceConnectorTerminationCredentials.

Expected (recorded AWS): HTTP 404, NotFoundException, body $.Message = "Could not find VoiceConnector for 489e29da34714687e5d5d9".
Actual (emulator):      HTTP 404, NotFoundException, body $.Message = "Could not find VoiceConnector with Id '489e29da34714687e5d5d9'".

Replay verdict: mismatch — divergence_key service=chime-sdk-voice|ListVoiceConnectorTerminationCredentials|status=404->404|keys=$.Message; detail "$.Message: value_mismatch (expected 'Could not find VoiceConnector for 489e29da34714687e5d5d9', got \"Could not find VoiceConnector with Id '489e29da34714687e5d5d9'\")". affected_count 2 (also chime-sdk-voice-voice-connector-not-found-errors#task#8). stub_path empty and owned_by empty — no stub and no open issue carries this replay key.

Two things diverge in the text, both fixed parts of the template: the preposition phrase ("for" vs "with Id") and the quoting of the id (AWS: bare; emulator: single-quoted). The id 489e29da34714687e5d5d9 above is one run's request value filling the template's only variable slot — it is not part of the requirement; the requirement is the fixed text "Could not find VoiceConnector for " followed by the VoiceConnectorId echoed from the request's URI label.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay fixture chime-sdk-voice-voice-connector-not-found-and-list, step task#9. The same path is exercised by chime-sdk-voice-voice-connector-not-found-errors, step task#8.
2. Equivalently, by hand: do NOT create any Voice Connector with the id used below, then send GET /voice-connectors/489e29da34714687e5d5d9/termination/credentials (a well-formed id matching the modeled VoiceConnectorId pattern that no stored connector holds).
3. Observe HTTP 404 with x-amzn-errortype: NotFoundException and $.Message = "Could not find VoiceConnector with Id '489e29da34714687e5d5d9'".
4. AWS instead returns $.Message = "Could not find VoiceConnector for 489e29da34714687e5d5d9" — same status and same error shape, different message text (no quotes, "for" instead of "with Id").
