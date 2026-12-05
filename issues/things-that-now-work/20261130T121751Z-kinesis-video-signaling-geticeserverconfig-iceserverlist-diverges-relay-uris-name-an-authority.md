Issue-Source: trace-sweep-divergence
Issue-Trace: kinesis-video-signaling-ice-server-config-from-https-endpoint
Issue-Step: task#4
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: kinesis-video-signaling-ice-server-config-from-https-endpoint kinesis-video-signaling-signaling-member-length-and-enum-limits
Issue-Shape-Id: com.amazonaws.kinesisvideosignaling#AWSAcuitySignalingService
Issue-Key: kinesis-video-signaling|GetIceServerConfig|2xx->2xx|$.IceServerList[*]
Issue-Key: kinesis-video-signaling|GetIceServerConfig|2xx->2xx|$.IceServerList[*].Uris[*]
Issue-Commit: 3f901d4c6cdebd5abd4f39dc482271a17adaf180

# GetIceServerConfig IceServerList diverges: relay URIs name an authority this emulator does not serve, and only one ICE server is ever issued

> _Note: this issue was identified against the code base at commit `3f901d4c6cdebd5abd4f39dc482271a17adaf180`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetIceServerConfig

## Description
TWO net-new causes in the GetIceServerConfig success path of Kinesis Video Signaling (AWSAcuitySignalingService, restJson1, POST /v1/get-ice-server-config). The shared fault is that the GetIceServerConfigResponse.IceServerList the emulator serializes is not the ICE-server set AWS answers with: the relay authority it announces is not the address this process answers on, and the list it builds is hard-coded to a single entry. BOTH must be closed before this issue is submitted.

=== Cause 1 of 2: the announced TURN relay authority is not an address this emulator serves (host_not_own) ===
AWS: Smithy (services/service-com-amazonaws-kinesisvideosignaling-awsacuitysignalingservice/smithy-model): GetIceServerConfig, POST /v1/get-ice-server-config, success 200, output GetIceServerConfigResponse.IceServerList (list of IceServer{Uris, Username @length 1..256 @pattern ^[a-zA-Z0-9_.-]+$, Password @length 1..256, Ttl @range 30..86400}); errors ClientLimitExceededException/InvalidArgumentException/InvalidClientException (400), NotAuthorizedException (401), ResourceNotFoundException (404), SessionExpiredException (400). IceServer$Uris is documented as turn:/turns: URIs in the I-D.petithuguenin-behave-turn-uris form; an ICE agent takes each URI VERBATIM and DIALS it, so the address AWS answers with is one that is actually reachable for the caller that asked. Recorded behavior only for the concrete shape of an issuance (turn ...?transport=udp, turns ...?transport=udp, turns ...?transport=tcp, a Username of the form <unix-expiry>:<opaque-token>, a Password, and a Ttl). Both expected and actual status are 200 and no error code or message is involved, so no message wording is in dispute — the divergence is in the response body.
Emulator: answers 200 with IceServerList[0].Uris all naming an authority this process does not answer on; the replay classifies $.IceServerList[0].Uris[*] as host_not_own and therefore reports the whole $.IceServerList[0] object as not matching. In this run the emulator was reached on its data listener (reported by replay as "/__admin/health answered 200 and the :33071 data listener accepts") while the URIs named 127.0.0.1:38211 (fixture ...-from-https-endpoint) and 127.0.0.1:37763 (fixture ...-member-length-and-enum-limits) — i.e. the authority tracks a host:port that travelled with the request (the signaling channel's own resolved HTTPS/WSS endpoint from an earlier step of the same fixture) rather than the socket this emulator serves on. Those port numbers are per-run values and are not themselves the requirement; the requirement is the invariant.
Why: a client that trusts the answer configures its ICE agent with turn:/turns: URIs pointing at an authority nothing in the environment accepts, so every relay candidate fails to connect for the whole advertised Ttl while the 200 response claims a working relay. WebRTC negotiation through the emulator can never use a relay candidate.
Fix: the relay-address resolution feeding GetIceServerConfig's serializer — state::relay_address::relay_authority / relay_uris as called from the handler — must resolve the authority from the listener THIS process answers on (the emulator's own data-plane listener address, i.e. service_common::data_plane_addressing's listener reading) and must ignore any endpoint authority supplied by or derived from the incoming request; a stored issuance must likewise be re-addressed onto that same serving authority before it is re-served. The module's own header already forbids announcing "a host:port the request merely CARRIED", so the resolution, not the policy, is what diverges.
Traces: kinesis-video-signaling-ice-server-config-from-https-endpoint#task#4 and kinesis-video-signaling-signaling-member-length-and-enum-limits#task#4. Code under suspicion: services/service-com-amazonaws-kinesisvideosignaling-awsacuitysignalingservice/src/state/relay_address.rs lines 64-83 (relay_authority/relay_uris, which take a served_base argument) and src/ops/get_ice_server_config.rs line 384 (relay_uris(ctx.endpoint().as_str())) plus lines 417-421 (readdress_credential).

=== Cause 2 of 2: IceServerList is hard-coded to ONE entry, so every ICE server past the first is missing ===
AWS: Smithy: GetIceServerConfigResponse.IceServerList is a list of IceServer and is documented as "the list of ICE server information objects" — the member is a list precisely because the service answers with more than one ICE server for a channel. Recorded behavior only for the cardinality: the recorded 200 response for this call carries TWO IceServer objects, each with its own Uris (three entries), Username, Password and Ttl. Status is 200 on both sides and no error code or message is involved.
Emulator: answers 200 with an IceServerList of exactly ONE element; the replay reports "$.IceServerList[1]: missing (expected {...}, got None)". The handler builds the output as a one-element vector literal regardless of the channel, so no second ICE server can ever appear.
Why: a client reads the whole IceServerList and gathers one relay/STUN candidate per entry. Against the emulator it always gets a single candidate, so a caller that asserts on the number of ICE servers, or that depends on the second server as a fallback when the first is unreachable, behaves differently than it does against AWS — and the deficit is invisible because the call still succeeds with 200.
Fix: the GetIceServerConfig handler and the channel state it reads — the issuance recorded on the channel must be able to carry the full ICE-server set AWS answers with, and the serializer must emit every element rather than a single synthesized entry.
Traces: kinesis-video-signaling-signaling-member-length-and-enum-limits#task#4. Code under suspicion: services/service-com-amazonaws-kinesisvideosignaling-awsacuitysignalingservice/src/ops/get_ice_server_config.rs lines 455-460 (ice_server_list: Some(vec![IceServer { ... }])).

Related but NOT covering either cause: open issue 20261127T095945Z-kinesis-video-signaling-request-validation-and-sendalexaoffertomaster-response.md owns only the SendAlexaOfferToMaster response/validation and the GetIceServerConfig over-length-Username error-message divergences (the replay reports those clusters as owned by it; these two clusters have no owner). Issue 20261125T092321Z-kinesis-video-signaling-geticeserverconfig-announces-turn-relay-uris-on-an-authority.md described the Cause 1 fault but is already RESOLVED/closed, so it covers nothing: the host_not_own divergence is live again on the current checkout and now reproduces on a SECOND fixture as well.

## Evidence
Replay of trace set simparity-wire-aws-v1: 3 fixtures replayed, 21 steps, 12 passed, 9 mismatched, score 57.1%; emulator up ("/__admin/health answered 200 and the :33071 data listener accepts"); 6 divergence clusters, of which 4 are owned by an existing open issue and these 2 are net-new.

Cause 1 — GetIceServerConfig, fixture kinesis-video-signaling-ice-server-config-from-https-endpoint step task#4 (verdict mismatch, divergence_key service=kinesis-video-signaling|GetIceServerConfig|status=200->200|keys=$.IceServerList[0],$.IceServerList[0].Uris[0]):
  expected_status 200, actual_status 200
  $.IceServerList[0]: missing (expected {'Password': '<shaped-not-asserted>', 'Ttl': 300, 'Uris': ['<shaped-not-asserted>'], 'Username': '<shaped-not-asserted>'}, got {'Uris': ['turn:127.0.0.1:38211?transport=udp', 'turns:127.0.0.1:38211?transport=udp', 'turns:127.0.0.1:38211?transport=tcp'], 'Username': '1796041241:rka917ENXFhHSjYj', 'Password': 'mTGmMyGRb33Y3xvcFj7n9rBtATV9tpKg', 'Ttl': 300})
  $.IceServerList[0].Uris[0]: host_not_own (expected '<shaped-not-asserted>', got 'turn:127.0.0.1:38211?transport=udp')
Same cause, fixture kinesis-video-signaling-signaling-member-length-and-enum-limits step task#4:
  $.IceServerList[0].Uris[0]: host_not_own (got 'turn:127.0.0.1:37763?transport=udp')
  $.IceServerList[0].Uris[1]: host_not_own (got 'turns:127.0.0.1:37763?transport=udp')
  $.IceServerList[0].Uris[2]: host_not_own (got 'turns:127.0.0.1:37763?transport=tcp')
Expected: every IceServer$Uris entry names the host:port this emulator is serving the request on, in the documented turn:/turns: form with ?transport=udp|tcp. Actual: the URIs name an authority carried from the channel-endpoint resolution of an earlier step, which this process does not answer on. The concrete ports, username token and password are per-run values, not requirements.

Cause 2 — GetIceServerConfig, fixture kinesis-video-signaling-signaling-member-length-and-enum-limits step task#4 (same cluster line, divergence_key ...|keys=$.IceServerList[0],$.IceServerList[0].Uris[0],$.IceServerList[0].Uris[1],$.IceServerList[0].Uris[2],$.IceServerList[1]):
  expected_status 200, actual_status 200
  $.IceServerList[1]: missing (expected {'Password': '<shaped-not-asserted>', 'Ttl': 300, 'Uris': ['<shaped-not-asserted>', '<shaped-not-asserted>', '<shaped-not-asserted>'], 'Username': '<shaped-not-asserted>'}, got None)
Expected: an IceServerList carrying the recorded number of IceServer objects (two here), each with Uris/Username/Password/Ttl. Actual: a one-element list — the handler emits vec![IceServer { .. }] unconditionally.

Model cited: services/service-com-amazonaws-kinesisvideosignaling-awsacuitysignalingservice/smithy-model/com-amazonaws-kinesisvideosignaling-awsacuitysignalingservice.json — GetIceServerConfig (POST /v1/get-ice-server-config, 200), GetIceServerConfigResponse.IceServerList -> IceServerList -> IceServer{Uris, Username, Password, Ttl @range 30..86400}.

## Steps to Reproduce
1. git clone the repo and build/boot the emulator (data listener + /__admin/health).
2. Replay the wire corpus simparity-wire-aws-v1 (replay_wire_corpus).
3. Cause 1: the divergence is at fixture kinesis-video-signaling-ice-server-config-from-https-endpoint step task#4 — and again at fixture kinesis-video-signaling-signaling-member-length-and-enum-limits step task#4. By hand: create a Kinesis Video signaling channel, resolve its endpoints, then POST /v1/get-ice-server-config with that channel's ChannelARN (and a ClientId). Read IceServerList[0].Uris in the 200 response and compare the host:port each turn:/turns: URI names with the host:port the emulator is served on (the data listener the replay health check reports). They differ: the URIs name the authority carried from the earlier endpoint resolution instead of the serving listener.
4. Cause 2: in the same 200 response from fixture kinesis-video-signaling-signaling-member-length-and-enum-limits step task#4, count the elements of IceServerList. The recording carries two IceServer objects; the emulator returns one, so IceServerList[1] is absent.
5. After fixing, re-replay BOTH fixtures named in Issue-Trace/Issue-Step and Issue-Trace-Ids (kinesis-video-signaling-ice-server-config-from-https-endpoint#task#4 and kinesis-video-signaling-signaling-member-length-and-enum-limits#task#4) — both steps must match before submitting.
