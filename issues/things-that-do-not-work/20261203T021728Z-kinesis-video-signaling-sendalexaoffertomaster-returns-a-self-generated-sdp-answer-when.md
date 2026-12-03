Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: kinesis-video-signaling.send-alexa-offer-to-master-malformed-arn-and-no-master-error-semantics kinesis-video-signaling.send-alexa-offer-to-master-master-connectivity-gates-delivery kinesis-video-signaling.send-alexa-offer-to-master-rejects-deleted-channel-arn
Issue-Shape-Id: com.amazonaws.kinesisvideosignaling#AWSAcuitySignalingService
Issue-Key: kinesis-video-signaling.send-alexa-offer-to-master-malformed-arn-and-no-master-error-semantics|run#17|AssertionError|assert "Answer" not in resp, f"expected no Answer for an offer with no 'MASTER' peer, got {resp!r}"
Issue-Key: kinesis-video-signaling.send-alexa-offer-to-master-master-connectivity-gates-delivery|run#21|AssertionError|assert "Answer" not in undelivered_result, (
Issue-Key: kinesis-video-signaling.send-alexa-offer-to-master-rejects-deleted-channel-arn|run#10|AssertionError|assert "Answer" not in live, f"no peer is connected, yet an Answer came back: {live!r}"
Issue-Commit: 4f49ba2017167c116275d077f4c511ec55c2af61

# SendAlexaOfferToMaster returns a self-generated SDP Answer when no MASTER peer is connected

> _Note: this issue was identified against the code base at commit `4f49ba2017167c116275d077f4c511ec55c2af61`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
SendAlexaOfferToMaster

## Description
ONE net-new root cause in the SendAlexaOfferToMaster success path of Kinesis Video Signaling (AWSAcuitySignalingService, restJson1, POST /v1/send-alexa-offer-to-master), reached by three independent behavioral checks. The emulator manufactures the operation's single output member instead of relaying it from a connected peer, so a 200 it answers claims an SDP answer that no master peer ever produced.

=== Cause 1 of 1: the 200 carries a synthesized Answer where AWS carries none ===

AWS: Smithy (services/service-com-amazonaws-kinesisvideosignaling-awsacuitysignalingservice/smithy-model/com-amazonaws-kinesisvideosignaling-awsacuitysignalingservice.json): SendAlexaOfferToMaster, POST /v1/send-alexa-offer-to-master, success code 200; input SendAlexaOfferToMasterRequest with required ChannelARN (ResourceARN, @length 1..1024, @pattern ^arn:aws:kinesisvideo:[a-z0-9-]+:[0-9]+:[a-z]+/[a-zA-Z0-9_.-]+/[0-9]+$), SenderClientId (@pattern ^[a-zA-Z0-9_.-]+$) and MessagePayload (@length 1..10000, @pattern ^[a-zA-Z0-9+/=]+$); output SendAlexaOfferToMasterResponse with the single OPTIONAL member Answer (@length 1..10000). The operation's modeled documentation states exactly where Answer comes from: "When invoked, it sends the Alexa Session Description Protocol (SDP) offer to the master peer. The offer is delivered as soon as the master is connected to the specified signaling channel. This API returns the SDP answer from the connected master. If the master is not connected to the signaling channel, redelivery requests are made until the message expires." So Answer is RELAYED from a master that is attached to the channel's signaling data plane and from nothing else. The requirement therefore is: when no master peer is connected for the channel, the call is still ACCEPTED with HTTP 200 (it blocks for the channel's redelivery window, bounded by SingleMasterConfiguration.MessageTtlSeconds, then returns), and the response carries NO Answer value — the member is absent/null, so an SDK client sees no 'Answer' key. No error code and no message are in dispute here; both sides are 200. The SDP text itself is never a fixed value (it is whatever a master sent), so no base64 blob, session id or IP from any single run is part of the requirement.

Emulator: answers HTTP 200 with Answer populated by a session description it BUILDS ITSELF from the caller's own offer, for channels to which no peer is attached as MASTER. Observed value in all three checks is a base64 JSON document of the form {"type":"answer","sdp":"v=0\r\no=- <session-id> <n> IN IP4 0.0.0.0\r\ns=-\r\nt=0 0\r\n"} — e.g. 'eyJ0eXBlIjoiYW5zd2VyIiwic2RwIjoidj0wXHJcbm89LSAyMDY4NjQ1OTc3NDUxOTU4MDg3IDEgSU4gSVA0IDAuMC4wLjBcclxucz0tXHJcbnQ9MCAwXHJcbiJ9' (content-length 137). The concrete blob, its session id and the 0.0.0.0 address are per-run values and are NOT the requirement; the defect is that ANY value appears in Answer when no master answered. Notably the relay path itself works: in check send-alexa-offer-to-master-master-connectivity-gates-delivery phase 1 a real WSS-attached MASTER received the SDP_OFFER and its SDP_ANSWER was returned verbatim; the divergence appears only in phase 2, after that peer disconnected, where the identical call returns a fabricated Answer instead of none.

Why: a client completes a WebRTC handshake out of this member. Against AWS, a channel with no connected master yields a 200 with no Answer, so the caller knows the offer was accepted and queued for redelivery and keeps waiting (or times out and reports the device offline). Against the emulator it receives a well-formed-looking base64 answer attributed to a peer that does not exist, so it proceeds to ICE/DTLS against a session description nothing will ever honor and reports a live Alexa session to a disconnected device. It also makes the connectivity gate untestable: a caller cannot distinguish a relayed answer from a fabricated one, and a test asserting "no answer until the master connects" passes when it must fail. The fabricated answer additionally masks downstream assertions in the same checks (the deleted-channel ResourceNotFoundException path and the malformed-ARN path never get exercised past this point), so their status/code/message fidelity is unverified while this stands.

Fix: the SendAlexaOfferToMaster handler and the channel state it reads. Answer must be populated ONLY from a message a peer currently attached to that channel as MASTER sent back for this SenderClientId; the no-answer outcome must serialize the member as absent/null rather than as a locally generated session description, and the channel-level answer generator must not stand in for a master. Note the handler appears to do this deliberately (it substitutes "the channel's own master of record" when no master peer holds the channel's WebSocket), so the fix is a behavior change, not a missing branch.

Related but not covering: open issue 20261202T023333Z-kinesis-video-signaling-sendalexaoffertomaster-fabricates-an-sdp-answer-for-a-channel.md describes the same emulator behavior from the WIRE corpus and carries only wire replay keys (kinesis-video-signaling-alexa-offer-unenforced-payload-pattern#task#4, kinesis-video-signaling-signaling-member-length-and-enum-limits#task#7); it does not carry the behavioral check ids below, so these three checks are not gated by it. A fixer closing both should re-replay both lists. The other open issue for this service (20261130T121751Z-...-geticeserverconfig-iceserverlist-diverges...) concerns GetIceServerConfig and is unrelated; 20261203T005126Z-...-input-constraint-rejections-answer-unmodeled-badrequestexception... concerns rejection classification, not this success-path member.

Traces: the three failing behavioral checks listed under Traces/trace_ids, each of which asserts only that no Answer comes back while no master is connected.

## Evidence
Behavioral suite simparity-behavioral-aws-v1: 13/16 passed; all 3 failures are kinesis-video-signaling and all 3 fail on the same assertion — an Answer present with no MASTER peer connected.

1) [mismatch] kinesis-video-signaling.send-alexa-offer-to-master-malformed-arn-and-no-master-error-semantics
   The malformed-ARN leg PASSED (InvalidArgumentException with message "Invalid Channel ARN !"). The no-master leg failed:
   AssertionError: expected no Answer for an offer with no 'MASTER' peer, got {'ResponseMetadata': {'HTTPStatusCode': 200, ...'content-length': '137'...}, 'Answer': 'eyJ0eXBlIjoiYW5zd2VyIiwic2RwIjoidj0wXHJcbm89LSAyMDY4NjQ1OTc3NDUxOTU4MDg3IDEgSU4gSVA0IDAuMC4wLjBcclxucz0tXHJcbnQ9MCAwXHJcbiJ9'}
   Expected: HTTP 200 with no Answer member. Actual: HTTP 200 with a generated Answer.

2) [mismatch] kinesis-video-signaling.send-alexa-offer-to-master-master-connectivity-gates-delivery
   Phase 1 passed: the WSS-attached MASTER received {messageType: SDP_OFFER, senderClientId, messagePayload} and its SDP_ANSWER was returned as Answer verbatim — the relay path is correct.
   Phase 2 failed, after that peer disconnected (channel created with SingleMasterConfiguration.MessageTtlSeconds=5):
   AssertionError: expected no Answer while no master is connected (the call blocks for MessageTtlSeconds then returns empty-handed), got Answer='eyJ0eXBlIjoiYW5zd2VyIiwic2RwIjoidj0wXHJcbm89LSAyODU5NzQ0NzI4MDU1NTEzMDMyIDIgSU4gSVA0IDAuMC4wLjBcclxucz0tXHJcbnQ9MCAwXHJcbiJ9'
   This is the sharpest evidence: the SAME channel, SAME request, differing only in whether a peer is attached, must differ in whether Answer is present — and the emulator answers identically.

3) [mismatch] kinesis-video-signaling.send-alexa-offer-to-master-rejects-deleted-channel-arn
   Failed on the very first offer, to a live ACTIVE channel with no peer attached:
   AssertionError: no peer is connected, yet an Answer came back: {'ResponseMetadata': {'HTTPStatusCode': 200, ...'content-length': '137'...}, 'Answer': 'eyJ0eXBlIjoiYW5zd2VyIiwic2RwIjoidj0wXHJcbm89LSAyNzc2MDA1NzIyMzkyNjQwMzI5IDEgSU4gSVA0IDAuMC4wLjBcclxucz0tXHJcbnQ9MCAwXHJcbiJ9'
   Because it aborts here, this check's later legs are UNVERIFIED, not passing: offering the deleted channel's ARN must yield 404 ResourceNotFoundException whose message is the fixed text " channel does not exist !" prefixed by the deleted channel's own ChannelName taken from the request's ARN (i.e. "<ChannelName> channel does not exist !"), and that stale ARN must keep being refused the same way after a channel of the same name is recreated.

The three decoded blobs differ only in a per-run session id and sequence number, confirming one generator rather than three behaviors.

Model cited: services/service-com-amazonaws-kinesisvideosignaling-awsacuitysignalingservice/smithy-model/com-amazonaws-kinesisvideosignaling-awsacuitysignalingservice.json — SendAlexaOfferToMaster POST /v1/send-alexa-offer-to-master code 200; SendAlexaOfferToMasterResponse.Answer optional, @length 1..10000; errors ClientLimitExceededException 400, InvalidArgumentException 400, NotAuthorizedException 401, ResourceNotFoundException 404; operation documentation "This API returns the SDP answer from the connected master. If the master is not connected to the signaling channel, redelivery requests are made until the message expires."

Code under suspicion (cited for the fixer, from the repo checkout): services/service-com-amazonaws-kinesisvideosignaling-awsacuitysignalingservice/src/ops/send_alexa_offer_to_master.rs (the branch that falls back to a channel-level answer when no master peer holds the channel's WebSocket) and src/state/alexa_answer.rs (the generator that builds the RFC 3264 answer).

## Steps to Reproduce
1. git clone the repo; build and boot the emulator (the behavioral harness does this).
2. Run the behavioral suite (simparity-behavioral-aws-v1). The three kinesis-video-signaling checks named in trace_ids fail.
3. By hand, minimal repro:
   a. CreateSignalingChannel on the kinesisvideo control plane with ChannelType=SINGLE_MASTER and SingleMasterConfiguration.MessageTtlSeconds=5; wait for DescribeSignalingChannel to report ChannelStatus=ACTIVE.
   b. GetSignalingChannelEndpoint with Protocols=["HTTPS"], Role="VIEWER" and point a kinesis-video-signaling client at the returned ResourceEndpoint.
   c. Attach NO peer to the channel's WSS signaling endpoint as MASTER.
   d. Call SendAlexaOfferToMaster with that ChannelARN, any SenderClientId matching ^[a-zA-Z0-9_.-]+$, and any base64 MessagePayload.
   e. Read the 200 body. Expected: no Answer member (absent/null) after the redelivery window elapses. Observed: Answer carries a base64-encoded {"type":"answer","sdp":"v=0..."} synthesized from the offer.
4. Positive control (must keep working): connect a peer to the channel's MASTER WSS endpoint, have it reply to the received SDP_OFFER with an SDP_ANSWER, and confirm SendAlexaOfferToMaster returns exactly that peer's messagePayload as Answer.
5. After fixing, re-replay the three checks in trace_ids; all three must pass, including the deleted-channel legs of send-alexa-offer-to-master-rejects-deleted-channel-arn that currently never execute (404 ResourceNotFoundException, message "<ChannelName> channel does not exist !").
