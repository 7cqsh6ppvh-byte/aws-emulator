Issue-Source: trace-sweep-divergence
Issue-Trace: kinesis-video-signaling-signaling-member-length-and-enum-limits
Issue-Step: task#5
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: kinesis-video-signaling-signaling-member-length-and-enum-limits
Issue-Shape-Id: com.amazonaws.kinesisvideosignaling#AWSAcuitySignalingService
Issue-Key: kinesis-video-signaling|GetIceServerConfig|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: kinesis-video-signaling|SendAlexaOfferToMaster|4xx->4xx|$headers.x-amzn-errortype
Issue-Commit: 35b9cbd20f1cbd320a2b05f6a6ee0b971fed9261

# Body-constraint refusals name an unmodeled BadRequestException in x-amzn-errortype

> _Note: this issue was identified against the code base at commit `35b9cbd20f1cbd320a2b05f6a6ee0b971fed9261`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetIceServerConfig

## Description
This endpoint refuses a request whose body breaks a modeled @length bound or an enumerated type's value set at the layer AHEAD of the service (the shared "front door"), and that layer names its own shape, BadRequestException, in the restJson1 `x-amzn-errortype` response header. AWSAcuitySignalingService (version 2019-12-04, restJson1) declares no such shape, so every one of these 400s advertises an error type no client of this API models. There are 2 causes, one per route; both are the same locator choice, and both must be closed.

Cause 1 of 2: GetIceServerConfig, a body member outside its modeled constraints (fixture kinesis-video-signaling-signaling-member-length-and-enum-limits, step task#5; the same cluster also covers step task#6).
AWS: the operation's modeled error set is ClientLimitExceededException (400), InvalidArgumentException (400), InvalidClientException (400), NotAuthorizedException (401), ResourceNotFoundException (404), SessionExpiredException (400) (smithy_query operation=GetIceServerConfig). The member constraints that can be broken here are modeled on the input: ClientId @length 1..256 @pattern ^[a-zA-Z0-9_.-]+$, Username @length 1..256 @pattern ^[a-zA-Z0-9_.-]+$, ChannelARN @length 1..1024, Service an enum whose only value is TURN (smithy_query shape=Service -> values ["TURN"]). The modeled error for exactly this class of failure is InvalidArgumentException, documented "The value for this input parameter is invalid." (smithy_query shape=InvalidArgumentException; errorKind client, httpError 400, member Message). For restJson1 the error shape is resolved by the client from the `x-amzn-errortype` header, so on a 400 of this class that header must name a shape THIS model declares — InvalidArgumentException for a value the service rejects as invalid — and the body must carry that shape's modeled member (`Message`, capitalized, for InvalidArgumentException). The recorded response asserts the status (400) and the shape class of the error type; it does not assert the message text, so the message wording is recorded behavior only: the fixed text AWS words for this class is the error shape's own sentence ("The value for this input parameter is invalid."), with any variable part — the member name, the limit and the submitted value — taken from the request, never from one recording.
Emulator: answers 400 but with `x-amzn-errortype: BadRequestException`, a shape absent from this service's model, and (per the same layer) a fixed body sentence under a lowercase `message` member rather than the modeled error shape's `Message`.
Why: an SDK or hand-written client branching on the modeled error set cannot match the response at all. `catch InvalidArgumentException` never fires; the error surfaces as an unmodeled/unknown service error, so retry and input-correction logic that AWS drives off the error code is dead for every constraint violation on this route, and the message is not reachable under the member the modeled shape declares.
Fix: the error-type locator and the front-door refusal wording for this service — services/service-com-amazonaws-kinesisvideosignaling-awsacuitysignalingservice/src/service/error_type_locator.rs (BODY_REJECTION_SHAPE, re-exporting the shared BAD_REQUEST_EXCEPTION) and src/service/body_rejection.rs (applied_body_wording), which together decide the shape and body of this 400. It must name a shape this model declares (InvalidArgumentException, 400) and render that shape's modeled members, the same way the handler's own refusals do (src/ops/get_ice_server_config.rs invalid_argument / src/service/channel_refusal.rs INVALID_ARGUMENT).
Traces: kinesis-video-signaling-signaling-member-length-and-enum-limits#task#5 (and task#6 in the same cluster).

Cause 2 of 2: SendAlexaOfferToMaster, a body member outside its modeled constraints (fixture kinesis-video-signaling-signaling-member-length-and-enum-limits, step task#8).
AWS: the operation models ChannelARN (required, @length 1..1024), SenderClientId (required, @length 1..256, @pattern ^[a-zA-Z0-9_.-]+$) and MessagePayload (required, @length 1..10000, @pattern ^[a-zA-Z0-9+/=]+$), and its error set is ClientLimitExceededException (400), InvalidArgumentException (400), NotAuthorizedException (401), ResourceNotFoundException (404) (smithy_query operation=SendAlexaOfferToMaster). A value outside one of those bounds is InvalidArgumentException, 400, and the `x-amzn-errortype` header must name that modeled shape, with the sentence under its `Message` member. Message wording: recorded behavior only for the text (the recording asserts status and error-type shape, not the message); the fixed text is the shape's documented sentence and its variable parts (member name, limit, submitted value) come from the request.
Emulator: answers 400 with `x-amzn-errortype: BadRequestException` — again a shape this model does not declare — from the same front-door layer, before the operation's own code runs.
Why: identical client breakage on the Alexa-offer route; a client that must distinguish a bad payload (InvalidArgumentException) from a throttle (ClientLimitExceededException) or a missing channel (ResourceNotFoundException) sees none of them.
Fix: same component as cause 1 (the service's error-type locator and front-door body-rejection wording); the fix is one locator change that must be verified on BOTH routes.
Traces: kinesis-video-signaling-signaling-member-length-and-enum-limits#task#8.

Not the same thing as the two open issues on this service: 20261130T121751Z-...-geticeserverconfig-iceserverlist-diverges-relay-uris-name-an-authority.md (success-path IceServerList content) and 20261203T021728Z-...-sendalexaoffertomaster-returns-a-self-generated-sdp-answer-when.md (success-path Answer). Neither covers the error-type header of a refused body.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout.

Cause 1 — fixture kinesis-video-signaling-signaling-member-length-and-enum-limits, step task#5 (cluster also covers task#6), operation GetIceServerConfig, verdict mismatch:
  expected_status 400, actual_status 400
  $headers.x-amzn-errortype: shape_mismatch (expected a shape this service's model declares — the recording asserts the shape class, not a literal; got 'BadRequestException')
Expected per model: x-amzn-errortype: InvalidArgumentException, HTTP 400, body carrying the shape's modeled `Message` member with "The value for this input parameter is invalid." (fixed text) plus any request-derived member/limit/value detail.
Actual: HTTP 400, x-amzn-errortype: BadRequestException, fixed front-door sentence under a lowercase `message` member.

Cause 2 — fixture kinesis-video-signaling-signaling-member-length-and-enum-limits, step task#8, operation SendAlexaOfferToMaster, verdict mismatch:
  expected_status 400, actual_status 400
  $headers.x-amzn-errortype: shape_mismatch (expected '<shaped-not-asserted>', got 'BadRequestException')
Expected per model: x-amzn-errortype: InvalidArgumentException, HTTP 400.
Actual: HTTP 400, x-amzn-errortype: BadRequestException.

Model evidence (services/service-com-amazonaws-kinesisvideosignaling-awsacuitysignalingservice/smithy-model/com-amazonaws-kinesisvideosignaling-awsacuitysignalingservice.json): service AWSAcuitySignalingService, protocol restJson1, common_errors = ClientLimitExceededException, InvalidArgumentException, NotAuthorizedException, ResourceNotFoundException. No shape named BadRequestException exists anywhere in the model.
Code evidence: src/service/error_type_locator.rs line 31 re-exports service_common::front_door::BAD_REQUEST_EXCEPTION as BODY_REJECTION_SHAPE; src/service/body_rejection.rs applied_body_wording (lines 40-47) answers every applied @length/enum violation with that shape and the fixed INVALID_REQUEST_BODY sentence; src/service.rs EmulatedService::new (lines 157-173) mounts both operations behind that door, so the refusal is rendered before either handler's modeled errors can be reached.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from this checkout.
2. Replay fixture kinesis-video-signaling-signaling-member-length-and-enum-limits.
3. Cause 1 — step task#5 (and task#6): POST /v1/get-ice-server-config with a valid signaling-channel ChannelARN and a body member outside its modeled constraints, e.g. "Service": "STUN" (the Service enum admits only "TURN") or a ClientId longer than 256 characters. Inspect the response's x-amzn-errortype header: it reads BadRequestException instead of the modeled InvalidArgumentException.
4. Cause 2 — step task#8: POST /v1/send-alexa-offer-to-master with ChannelARN, SenderClientId and MessagePayload where one member breaks its modeled @length (e.g. an empty SenderClientId, or a SenderClientId longer than 256 characters). Inspect x-amzn-errortype: again BadRequestException rather than InvalidArgumentException.
5. Both return HTTP 400, so only the error-type header (and the error body's member casing) diverge.
