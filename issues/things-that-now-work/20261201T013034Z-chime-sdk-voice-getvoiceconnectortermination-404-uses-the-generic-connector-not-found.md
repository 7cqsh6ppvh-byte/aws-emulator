Issue-Source: trace-sweep-divergence
Issue-Trace: chime-sdk-voice-voice-connector-not-found-and-list
Issue-Step: task#6
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: chime-sdk-voice-voice-connector-not-found-and-list chime-sdk-voice-voice-connector-not-found-errors
Issue-Shape-Id: com.amazonaws.chimesdkvoice#ChimeSDKTelephonyService
Issue-Key: chime-sdk-voice|GetVoiceConnectorTermination|4xx->4xx|$.Message
Issue-Commit: d9f5714b8dc4c2885d8b769a6d3f436e19930b81

# GetVoiceConnectorTermination 404 uses the generic connector-not-found message instead of the termination-specific NotFoundException text

> _Note: this issue was identified against the code base at commit `d9f5714b8dc4c2885d8b769a6d3f436e19930b81`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetVoiceConnectorTermination

## Description
Cause 1 of 1: GetVoiceConnectorTermination answers a well-formed Voice Connector id that names no stored connector with the right status (404) and the right error shape (NotFoundException), but with the wrong `Message` text. The emulator reuses the service-wide "connector not found" message instead of the termination-specific message AWS returns for this sub-resource read.

AWS: Smithy (services/service-com-amazonaws-chimesdkvoice-chimesdktelephonyservice/smithy-model/com-amazonaws-chimesdkvoice-chimesdktelephonyservice.json) models GetVoiceConnectorTermination with input member VoiceConnectorId (@httpLabel, @required, pattern ^([a-z0-9]{21,22}|[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12})$), HTTP GET /voice-connectors/{VoiceConnectorId}/termination, and error NotFoundException (errorKind client, httpError 404, members Code: ErrorCode and Message: String, doc "The requested resource couldn't be found."). The model does not fix the message text, so for the wording this is recorded behavior only: the recording shows AWS answering 404 NotFoundException with Message = "Could not find VoiceConnector or Termination for voiceConnector '<VoiceConnectorId>'". Message template: the fixed text is "Could not find VoiceConnector or Termination for voiceConnector '" ... "'"; the only variable part is <VoiceConnectorId>, taken verbatim from the request's URI label. AWS words it this way because the read resolves two things — the connector and its Termination sub-resource — and a miss on either is reported with the same text.

Emulator: answers 404 NotFoundException but with Message = "Could not find VoiceConnector with Id '<VoiceConnectorId>'" — the generic top-level connector-not-found wording, which names neither Termination nor the AWS phrasing. The status, the error shape and the x-amzn-errortype all match; only $.Message diverges.

Why: a client that branches on, logs, or asserts against the error message cannot tell a missing-Termination/missing-connector condition on this sub-resource from an unrelated top-level connector lookup failure. SDK integration tests, retry/alarm rules and support tooling that match AWS's documented wording see a message AWS never emits, so they mis-route or fail against the emulator while passing against AWS.

Fix: the termination read's not-found path. GetVoiceConnectorTermination must build its NotFoundException with a termination-specific message helper rather than the shared connector-not-found constructor, keeping the request's VoiceConnectorId as the single interpolated value. Belongs in the operation's handler plus the state module's message helpers (see Traces for the exact lines).

Traces (examples of the defect, not the requirement): chime-sdk-voice-voice-connector-not-found-and-list#task#6 and chime-sdk-voice-voice-connector-not-found-errors#task#7, both GetVoiceConnectorTermination on an absent connector id. Code: services/service-com-amazonaws-chimesdkvoice-chimesdktelephonyservice/src/ops/get_voice_connector_termination.rs lines 167-172 call crate::state::voice_connector_not_found(&input.voice_connector_id), the generic helper shared with the top-level connector reads. Not covered by any open issue: the open chime-sdk-voice issues are the validation-echo issue (20261128T070528Z-chime-sdk-voice-validation-refusals-echo-the-framework-s-elided-value.md, about elided values in validation refusals), the GetVoiceToneAnalysisTask / DeleteVoiceConnectorGroup / PutVoiceConnectorTerminationCredentials stubs, and the DeleteVoiceConnector group-membership issue — none of them carries this replay key or this message path.

## Evidence
Fixture chime-sdk-voice-voice-connector-not-found-and-list, step task#6, operation GetVoiceConnectorTermination.

Expected (recorded AWS): HTTP 404, x-amzn-errortype NotFoundException, body $.Message = "Could not find VoiceConnector or Termination for voiceConnector 'c67c6138f158a6d2f83825'".
Actual (emulator):      HTTP 404, x-amzn-errortype NotFoundException, body $.Message = "Could not find VoiceConnector with Id 'c67c6138f158a6d2f83825'".

Replay verdict: mismatch — divergence_key service=chime-sdk-voice|GetVoiceConnectorTermination|status=404->404|keys=$.Message; detail "$.Message: value_mismatch". affected_count 2 (also chime-sdk-voice-voice-connector-not-found-errors#task#7).

The id 'c67c6138f158a6d2f83825' above is one run's request value filling the template's variable slot; the requirement is the fixed text "Could not find VoiceConnector or Termination for voiceConnector '<id>'" with <id> echoed from the request's VoiceConnectorId label.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay fixture chime-sdk-voice-voice-connector-not-found-and-list (step task#6); the same path is exercised by chime-sdk-voice-voice-connector-not-found-errors step task#7.
2. Equivalently, by hand: do NOT create any Voice Connector with the id used below, then send GET /voice-connectors/c67c6138f158a6d2f83825/termination (a well-formed id matching the modeled VoiceConnectorId pattern that no stored connector holds).
3. Observe HTTP 404 with x-amzn-errortype: NotFoundException and $.Message = "Could not find VoiceConnector with Id 'c67c6138f158a6d2f83825'".
4. AWS instead returns $.Message = "Could not find VoiceConnector or Termination for voiceConnector 'c67c6138f158a6d2f83825'" — same status and error shape, different message text.
