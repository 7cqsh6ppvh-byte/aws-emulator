Issue-Source: trace-sweep-divergence
Issue-Trace: kinesis-video-signaling-signaling-member-length-and-enum-limits
Issue-Step: task#5
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: kinesis-video-signaling-signaling-member-length-and-enum-limits
Issue-Shape-Id: com.amazonaws.kinesisvideosignaling#AWSAcuitySignalingService
Issue-Key: kinesis-video-signaling|GetIceServerConfig|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: kinesis-video-signaling|SendAlexaOfferToMaster|4xx->4xx|$headers.x-amzn-errortype
Issue-Commit: 28debefc4cd60be4c2c9af41c3ca1bfed29a67ad

# Front-door 400 refusals announce an x-amzn-errortype of the wrong form on both signaling routes

> _Note: this issue was identified against the code base at commit `28debefc4cd60be4c2c9af41c3ca1bfed29a67ad`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetIceServerConfig

## Description
TWO net-new causes, one per route, in the body-rejection path of Kinesis Video Signaling (AWSAcuitySignalingService, restJson1). The shared fault is the error IDENTITY the 400 announces: the status (400) and the body sentence now match the recording, but the x-amzn-errortype header — the header restJson1 clients resolve an error shape from — carries a value of a different form than the recorded one, on BOTH routes, because both are served behind one front door that names one hard-coded code. BOTH causes must be closed before this issue is submitted.

=== Cause 1 of 2: GetIceServerConfig body rejection announces x-amzn-errortype: BadRequestException ===
AWS: Smithy: GetIceServerConfig, POST /v1/get-ice-server-config; input ChannelARN (required, @length 1..1024, ARN @pattern), ClientId (@length 1..256, @pattern ^[a-zA-Z0-9_.-]+$), Service (enum, only TURN), Username (@length 1..256, @pattern ^[a-zA-Z0-9_.-]+$). Modeled errors: ClientLimitExceededException (400), InvalidArgumentException (400), InvalidClientException (400), NotAuthorizedException (401), ResourceNotFoundException (404), SessionExpiredException (400). The model declares NO BadRequestException shape anywhere in the service. Recorded behavior only for the error identity: a body member outside its @length, or a Service outside the enumeration, is answered 400 with the fixed sentence "Invalid request body" (whole fixed text — it names no member, no limit and no value) and an x-amzn-errortype header whose literal the corpus masks ('<shaped-not-asserted>') and whose SHAPE the replay asserts. The emulator's value is reported shape_mismatch — and so was the modeled bare name "InvalidArgumentException" that the same step rejected in the previous sweep of this corpus (now-resolved issue 20261127T095945Z, Cause 3). So the recorded header is not a bare exception name at all: it is a differently FORMED errortype value, and the requirement is to emit the form the recording carries. Hypothesis (neither the model nor the recording states it in plain text): AWS's Coral-backed REST front end writes x-amzn-errortype as the type name qualified by its Coral type id, i.e. "<ErrorName>:<type-id>", which no bare name can match; a fixer should read the header's literal out of this fixture step and reproduce its form, keeping the status 400 and the fixed message "Invalid request body" that already match.
Emulator: answers 400 with the right sentence but x-amzn-errortype: BadRequestException — the single hard-coded constant the shared front door refuses every body with.
Why: a restJson1 client resolves the error shape from this header. Given a value of a form AWS never sends — and of a type the service's own model does not declare — an SDK maps the failure to the generic/unmodeled error branch instead of the one it takes against AWS, so classification, retry and assertion logic that works against AWS takes the wrong branch even though the status and message look right.
Fix: the error serializer behind this endpoint's front door — the error code that body rejection announces must be the one the recording carries for this endpoint, not a single shared constant; the status and the fixed sentence stay as they are.
Traces: kinesis-video-signaling-signaling-member-length-and-enum-limits#task#5 (one cluster, also covering task#6 of that fixture). Code under suspicion: services/common/src/front_door.rs line 351 (pub const BAD_REQUEST_EXCEPTION: &str = "BadRequestException") as reached from services/service-com-amazonaws-kinesisvideosignaling-awsacuitysignalingservice/src/service/body_rejection.rs lines 40-47 (applied_body_wording -> length_or_enum_body).

=== Cause 2 of 2: SendAlexaOfferToMaster body rejection announces the same wrong x-amzn-errortype ===
AWS: Smithy: SendAlexaOfferToMaster, POST /v1/send-alexa-offer-to-master; ChannelARN (@length 1..1024), SenderClientId (@length 1..256), MessagePayload (@length 1..10000), all required; modeled errors ClientLimitExceededException (400), InvalidArgumentException (400), NotAuthorizedException (401), ResourceNotFoundException (404) — again no BadRequestException. Recorded behavior only: a member past its modeled @length is answered 400 with the fixed sentence "Invalid request body" and an x-amzn-errortype whose masked literal the replay shape-asserts; the emulator's value does not match that shape. Same error class, same wording, same header requirement as Cause 1 — this is the second route the one front-door constant reaches, which is why it must be closed with it rather than separately.
Emulator: 400 with x-amzn-errortype: BadRequestException.
Why: identical to Cause 1 — a client that branches on the error code sees an identity AWS never sends for a refused Alexa-offer body, so negative-path handling diverges on this route too.
Fix: same component — the front-door error code this endpoint refuses a body under; fixing it must cover both routes, since both are served behind the same door.
Traces: kinesis-video-signaling-signaling-member-length-and-enum-limits#task#8.

Not covered by anything already open: the only open issue for this service, 20261130T121751Z-kinesis-video-signaling-geticeserverconfig-iceserverlist-diverges-relay-uris-name-an-authority.md, owns the GetIceServerConfig IceServerList success-body divergences only; the replay reports these two clusters with owned_by empty and stub_path empty. Issue 20261127T095945Z-kinesis-video-signaling-request-validation-and-sendalexaoffertomaster-response.md is RESOLVED and covers nothing: its fix made the status and the "Invalid request body" sentence match, and left the errortype header diverging.

## Evidence
Replay of trace set simparity-wire-aws-v1: 3 fixtures replayed, 21 steps, 12 passed, 9 mismatched, 0 errored, 0 blocked, score 57.1%; emulator up ("/__admin/health answered 200 and the :33455 data listener accepts"); 5 divergence clusters, 3 owned by an open issue, these 2 net-new.

Cause 1 — GetIceServerConfig, fixture kinesis-video-signaling-signaling-member-length-and-enum-limits step task#5 (verdict mismatch; divergence_key service=kinesis-video-signaling|GetIceServerConfig|status=400->400|keys=$headers.x-amzn-errortype; affected_count 2: task#5 and task#6):
  expected_status 400, actual_status 400
  detail: "$headers.x-amzn-errortype: shape_mismatch (expected '<shaped-not-asserted>', got 'BadRequestException')"
Expected: 400, body {"message": "Invalid request body"} (wholly fixed text — no member name, no limit, no echoed value) and an x-amzn-errortype of the form the recording carries. Actual: 400 with the right sentence but x-amzn-errortype: BadRequestException, a shape this service's model does not declare. The previous sweep of this same step recorded the bare modeled name 'InvalidArgumentException' as shape_mismatch too, so the recorded header is a differently formed value than any bare exception name.

Cause 2 — SendAlexaOfferToMaster, fixture kinesis-video-signaling-signaling-member-length-and-enum-limits step task#8 (verdict mismatch; divergence_key service=kinesis-video-signaling|SendAlexaOfferToMaster|status=400->400|keys=$headers.x-amzn-errortype; affected_count 1):
  expected_status 400, actual_status 400
  detail: "$headers.x-amzn-errortype: shape_mismatch (expected '<shaped-not-asserted>', got 'BadRequestException')"
Expected and actual as in Cause 1, on the other route.

Corroborating source read (same checkout): services/common/src/front_door.rs:351 defines BAD_REQUEST_EXCEPTION = "BadRequestException" and documents it as "NOT a shape in the serving service's model"; this crate's src/service/body_rejection.rs serves both operations' body rejections through it (its own unit test asserts the pair (BAD_REQUEST_EXCEPTION, INVALID_REQUEST_BODY)), which is why one constant produces the same wrong identity on both routes.

Model cited: services/service-com-amazonaws-kinesisvideosignaling-awsacuitysignalingservice/smithy-model/com-amazonaws-kinesisvideosignaling-awsacuitysignalingservice.json — restJson1, sigv4; GetIceServerConfig (POST /v1/get-ice-server-config) errors ClientLimitExceededException/InvalidArgumentException/InvalidClientException/SessionExpiredException (400), NotAuthorizedException (401), ResourceNotFoundException (404); SendAlexaOfferToMaster (POST /v1/send-alexa-offer-to-master) errors ClientLimitExceededException/InvalidArgumentException (400), NotAuthorizedException (401), ResourceNotFoundException (404). No BadRequestException shape exists in the model.

## Steps to Reproduce
1. git clone the repo and build/boot the emulator (data listener + /__admin/health).
2. Replay the wire corpus simparity-wire-aws-v1 (replay_wire_corpus).
3. Cause 1: fixture kinesis-video-signaling-signaling-member-length-and-enum-limits step task#5 (cluster also covers task#6). By hand: POST /v1/get-ice-server-config with a valid ChannelARN and a Username of 257 characters (or a Service value outside the TURN enumeration). Observe 400 with body {"message":"Invalid request body"} and the response header x-amzn-errortype: BadRequestException; compare that header with the one the recorded step carries — the replay reports the emulator's value as shape_mismatch.
4. Cause 2: fixture kinesis-video-signaling-signaling-member-length-and-enum-limits step task#8. By hand: POST /v1/send-alexa-offer-to-master with one input member past its modeled @length bound (e.g. a SenderClientId of 257 characters). Observe the same 400 and the same wrong x-amzn-errortype.
5. After fixing, re-replay BOTH bindings — kinesis-video-signaling-signaling-member-length-and-enum-limits#task#5 (Issue-Trace/Issue-Step) and kinesis-video-signaling-signaling-member-length-and-enum-limits#task#8 (Issue-Trace-Ids) — plus task#6, which travels in the first cluster; all must match before submitting.
