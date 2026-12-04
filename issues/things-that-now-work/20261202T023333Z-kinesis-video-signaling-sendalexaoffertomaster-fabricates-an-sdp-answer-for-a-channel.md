Issue-Source: trace-sweep-divergence
Issue-Trace: kinesis-video-signaling-alexa-offer-unenforced-payload-pattern
Issue-Step: task#4
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: kinesis-video-signaling-alexa-offer-unenforced-payload-pattern kinesis-video-signaling-signaling-member-length-and-enum-limits
Issue-Shape-Id: com.amazonaws.kinesisvideosignaling#AWSAcuitySignalingService
Issue-Key: kinesis-video-signaling|SendAlexaOfferToMaster|2xx->2xx|$.Answer
Issue-Commit: 28debefc4cd60be4c2c9af41c3ca1bfed29a67ad

# SendAlexaOfferToMaster fabricates an SDP Answer for a channel no master peer answered

> _Note: this issue was identified against the code base at commit `28debefc4cd60be4c2c9af41c3ca1bfed29a67ad`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SendAlexaOfferToMaster

## Description
ONE net-new cause in the SendAlexaOfferToMaster success path of Kinesis Video Signaling (AWSAcuitySignalingService, restJson1, POST /v1/send-alexa-offer-to-master). The emulator manufactures the operation's output member instead of relaying one, so the 200 it answers claims an SDP answer that no peer ever produced.

=== Cause 1 of 1: the 200 response carries a synthesized Answer where AWS carries none ===
AWS: Smithy (services/service-com-amazonaws-kinesisvideosignaling-awsacuitysignalingservice/smithy-model): SendAlexaOfferToMaster, POST /v1/send-alexa-offer-to-master, success 200, output SendAlexaOfferToMasterResponse with the single member Answer (target Answer, @length 1..10000, documented as "The base64-encoded SDP answer content"); input ChannelARN/SenderClientId/MessagePayload all required; errors ClientLimitExceededException (400), InvalidArgumentException (400), NotAuthorizedException (401), ResourceNotFoundException (404). The operation's own documentation states what that member carries: "it sends the Alexa Session Description Protocol (SDP) offer to the master peer. The offer is delivered as soon as the master is connected to the specified signaling channel. This API returns the SDP answer from the connected master. If the master is not connected to the signaling channel, redelivery requests are made until the message expires." So Answer is RELAYED from a connected master and nothing else: with no master connected there is no answer to return, and the call still succeeds. Recorded behavior for the body shape: the recorded 200 response has the Answer member present and NULL — the replay's expected value for $.Answer is None, and in the previous sweep of this same corpus an emulator that answered 200 with {} was reported "$: empty_body (expected {'Answer': None}, got {})". Both sides are HTTP 200 and no error code or message is in dispute, so the requirement is: 200, body carrying the member Answer with a JSON null value whenever no connected master answered this offer. The SDP text itself is never a fixed value — it is whatever a master sent — so no recorded base64 blob is part of the requirement.
Emulator: answers 200 with Answer set to a base64 SDP answer it BUILDS ITSELF from the caller's own offer. The replay reports "$.Answer: type_mismatch (expected None, got 'eyJ0eXBlIjoiYW5zd2VyIiwic2RwIjoidj0wXHJcbm89LSA1NTk4MDU3MDQwMTQwMTAyNDcxIDEgSU4gSVA0IDAuMC4wLjBcclxucz0tXHJcbnQ9MCAwXHJcbiJ9')" — a base64 JSON object {"type":"answer","sdp":"v=0\r\no=- <session-id> 1 IN IP4 0.0.0.0\r\ns=-\r\nt=0 0\r\n"} derived from the offer. That concrete blob and its session id are per-run values, not the requirement; the defect is that ANY value appears there. The handler does this deliberately: when no master peer holds the channel's WebSocket it substitutes "the channel's own master of record" and returns that, so a channel nobody is connected to is answered with a non-null Answer.
Why: a client completes a WebRTC handshake out of this member. Against AWS a channel with no connected master yields Answer == null, so the caller knows the offer was accepted and queued for redelivery and keeps waiting (or times out); against the emulator it gets a well-formed-looking base64 answer from a peer that does not exist, so it proceeds to ICE/DTLS against a session description nothing will ever honor, and a test asserting "no answer until the master connects" passes when it must fail. It also makes the real relay path untestable: a caller cannot tell a relayed answer from a fabricated one.
Fix: the SendAlexaOfferToMaster handler and the channel state it reads — the Answer member must be populated ONLY from what a master peer attached to the channel's signaling data plane sent back for this sender, and the no-answer outcome must serialize the member as null rather than as a locally generated session description; the channel-level answer generator must not stand in for a master.
Traces: kinesis-video-signaling-alexa-offer-unenforced-payload-pattern#task#4 (one cluster, also covering task#5 and task#6 of the same fixture) and kinesis-video-signaling-signaling-member-length-and-enum-limits#task#7. Code under suspicion: services/service-com-amazonaws-kinesisvideosignaling-awsacuitysignalingservice/src/ops/send_alexa_offer_to_master.rs lines 350-356 (channel_answer = Some(crate::state::answer_payload(&input.message_payload, generation))) and lines 368-372 (the `None => channel_answer` arm taken when the channel has no master), plus src/state/alexa_answer.rs, which builds that RFC 3264 answer.

Not covered by anything already open: the only open issue for this service, 20261130T121751Z-kinesis-video-signaling-geticeserverconfig-iceserverlist-diverges-relay-uris-name-an-authority.md, owns the GetIceServerConfig IceServerList divergences (the replay reports those clusters as owned by it; this cluster has owned_by empty). Issue 20261127T095945Z-kinesis-video-signaling-request-validation-and-sendalexaoffertomaster-response.md is RESOLVED and therefore covers nothing — and its Cause 2 read the corpus the other way round (it asked for an Answer to be emitted); the current recording asserts $.Answer is null for these steps.

## Evidence
Replay of trace set simparity-wire-aws-v1: 3 fixtures replayed, 21 steps, 12 passed, 9 mismatched, 0 errored, 0 blocked, score 57.1%; emulator up ("/__admin/health answered 200 and the :33455 data listener accepts"); 5 divergence clusters, 3 of them owned by an open issue, this one net-new (owned_by empty, stub_path empty).

Cause 1 — SendAlexaOfferToMaster, fixture kinesis-video-signaling-alexa-offer-unenforced-payload-pattern step task#4 (verdict mismatch; divergence_key service=kinesis-video-signaling|SendAlexaOfferToMaster|status=200->200|keys=$.Answer; affected_count 4: task#4, task#5, task#6 of that fixture plus kinesis-video-signaling-signaling-member-length-and-enum-limits#task#7):
  expected_status 200, actual_status 200
  detail: "$.Answer: type_mismatch (expected None, got 'eyJ0eXBlIjoiYW5zd2VyIiwic2RwIjoidj0wXHJcbm89LSA1NTk4MDU3MDQwMTQwMTAyNDcxIDEgSU4gSVA0IDAuMC4wLjBcclxucz0tXHJcbnQ9MCAwXHJcbiJ9')"
Expected: HTTP 200 whose body carries the member Answer as JSON null when no connected master peer answered the offer (the offer is accepted and redelivered until it expires). Actual: HTTP 200 with Answer carrying a base64 SDP answer the emulator generated from the request's own MessagePayload. The decoded blob, its session id and its IP are per-run values and are not the requirement — the requirement is that no answer is reported when no master answered.

Corroborating source read (same checkout): src/ops/send_alexa_offer_to_master.rs documents the behavior as intentional — "A window that passes with NO MASTER PEER attached is answered by the channel's own master of record (crate::state::alexa_answer) ... the call answers 200 carrying its Answer for a channel nobody is connected to" — which is the divergence; only a master that IS attached may supply Answer.

Model cited: services/service-com-amazonaws-kinesisvideosignaling-awsacuitysignalingservice/smithy-model/com-amazonaws-kinesisvideosignaling-awsacuitysignalingservice.json — sdkId "Kinesis Video Signaling", restJson1, sigv4; SendAlexaOfferToMaster (POST /v1/send-alexa-offer-to-master, 200), SendAlexaOfferToMasterResponse.Answer (@length 1..10000).

## Steps to Reproduce
1. git clone the repo and build/boot the emulator (data listener + /__admin/health).
2. Replay the wire corpus simparity-wire-aws-v1 (replay_wire_corpus).
3. The divergence is at fixture kinesis-video-signaling-alexa-offer-unenforced-payload-pattern step task#4 (same cluster: task#5, task#6 of that fixture, and kinesis-video-signaling-signaling-member-length-and-enum-limits step task#7).
4. By hand: create a Kinesis Video signaling channel on the control plane, do NOT attach any peer to its WSS signaling data plane as MASTER, then POST /v1/get-signaling-channel-endpoint-resolved host /v1/send-alexa-offer-to-master with that channel's ChannelARN, any SenderClientId matching ^[a-zA-Z0-9_.-]+$ and a base64 MessagePayload.
5. Read the 200 response body. Expected: the Answer member is null — no master was connected, so there is no SDP answer to relay. Observed: Answer carries a base64-encoded {"type":"answer","sdp":"v=0..."} document synthesized from the offer.
6. After fixing, re-replay the fixtures named in Issue-Trace/Issue-Step and Issue-Trace-Ids (kinesis-video-signaling-alexa-offer-unenforced-payload-pattern#task#4 and kinesis-video-signaling-signaling-member-length-and-enum-limits#task#7); both must match before submitting.
