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
Issue-Commit: e9b295d177a1ee6698b148316329db0404d210ce

# GetIceServerConfig relay Uris announce an authority this emulator is not reached on

> _Note: this issue was identified against the code base at commit `e9b295d177a1ee6698b148316329db0404d210ce`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetIceServerConfig

## Description
On the SUCCESS path of GetIceServerConfig every issued IceServer carries `Uris` whose authority is NOT the address this emulator is being reached on: the entries name a loopback literal and a port that is neither the data listener this request arrived on nor any socket the caller can dial back. `IceServer$Uris` is not a label — a WebRTC/ICE agent takes each URI verbatim and DIALS it — so announcing an authority the serving process does not answer on sends the client out of the environment the call was served from (or at nothing at all) while the response still promises a relay there for the reported `Ttl`. There are 2 causes, one per fixture/route shape below; both are the same authority-resolution choice, and both must be closed.

Cause 1 of 2: a request served over the emulator's own https endpoint gets a single-entry check on IceServerList (fixture kinesis-video-signaling-ice-server-config-from-https-endpoint, step task#4).
AWS: Smithy (model services/service-com-amazonaws-kinesisvideosignaling-awsacuitysignalingservice/smithy-model/com-amazonaws-kinesisvideosignaling-awsacuitysignalingservice.json): GetIceServerConfig -> GetIceServerConfigResponse$IceServerList (list of IceServer), IceServer$Uris target Uris (list of Uri, @length 1..256) documented as "An array of URIs, in the form specified in the I-D.petithuguenin-behave-turn-uris spec" — i.e. `turn:`/`turns:` URIs naming the ADDRESS the TURN relay serving this caller is dialled at; IceServer$Username/$Password @length 1..256 @pattern ^[a-zA-Z0-9_.-]+$; IceServer$Ttl @range 30..86400. AWS answers with relay addresses that are reachable from the caller that made the call. The model fixes no host, and the recording does not assert the literal host/port either (the expectation is '<shaped-not-asserted>'): recorded behavior only for the value, and what IS asserted is the structural rule that the announced authority is one the responding endpoint owns. The emulator serves no TURN relay, so the only authority that satisfies that rule is the one this process answers this very request on.
Emulator: HTTP 200, but every URI of the single returned IceServer names a foreign authority — the replay checker flags `$.IceServerList[0].Uris[0]: host_not_own`, the served URI being of the form `turn:127.0.0.1:<ephemeral-port>?transport=udp` while the emulator's data listener is a different port entirely; the whole entry is therefore reported as not matching ($.IceServerList[0]: missing). Username/Password/Ttl shapes themselves are fine (Ttl 300, in range).
Why: a client that does what this operation exists for — hand the Uris to an ICE agent and gather relay candidates — dials an address this process does not serve. Every candidate fails, and the failure is indistinguishable from a relay outage rather than from a configuration mistake; a caller reached through any address other than that loopback literal (a forwarding front end, a container-external address, a hostname) cannot even route to the announced authority.
Fix: the relay-authority resolution for this service's ICE answer — the module that decides the announced `host:port` and the handler call site that feeds it the served base. It must emit the authority the request was SERVED on (the host the caller reached, and the data port actually bound), never an unrelated/ephemeral socket and never a bare loopback default when a served endpoint is known.
Traces: kinesis-video-signaling-ice-server-config-from-https-endpoint#task#4. Code: src/ops/get_ice_server_config.rs line 391 (`crate::state::relay_uris(ctx.endpoint().as_str())`) and src/state/relay_address.rs lines 64-83 (`relay_authority` / `relay_uris`), with the loopback fallback at lines 131-142 (`configured_authority`).

Cause 2 of 2: the same answer checked across the whole offered set — both IceServer entries and all three transports of each (fixture kinesis-video-signaling-signaling-member-length-and-enum-limits, step task#4).
AWS: same model evidence as cause 1. Each entry of IceServerList is a relay the service offers the channel, and EVERY `Uris` entry of EVERY IceServer must name an address the caller can dial; the three transports of a relay (`turn:...?transport=udp`, `turns:...?transport=udp`, `turns:...?transport=tcp`) differ only in scheme and transport parameter, so a wrong authority is wrong six times over here rather than once. Host value: recorded behavior only (not asserted literally); the asserted rule is the same ownership rule.
Emulator: HTTP 200 with two IceServer entries and three URIs each — the right SHAPE — but all six are flagged `host_not_own`: $.IceServerList[0].Uris[0..2] and $.IceServerList[1].Uris[0..2] all name `127.0.0.1:<ephemeral-port>`, a different port from the one in cause 1 and from the emulator's own data listener, so both entries are reported as not matching. The per-entry credential sets and Ttl 300 are otherwise correct, which isolates the defect to the announced authority alone.
Why: the fallback the list exists for is destroyed uniformly — a client walking entry 0 then entry 1, and UDP then TLS within each, exhausts every candidate against an authority nothing answers on. Because all entries share one resolved authority, no fallback can succeed.
Fix: the same component as cause 1 (one authority-resolution change), but it must be verified on the FULL offered set: every entry of IceServerList and every transport URI within an entry has to carry the served authority, including on a repeat call that re-addresses an issuance still inside its Ttl (`readdress_credentials`).
Traces: kinesis-video-signaling-signaling-member-length-and-enum-limits#task#4. Code: src/state/relay_address.rs lines 52 and 115-120 (`RELAY_TRANSPORTS`, `turn_uris`), src/state/relay_address.rs line 106 (`OFFERED_RELAYS`), src/ops/get_ice_server_config.rs lines 428-432 (re-addressing a held issuance).

Not covered by anything already open: the two open issues on this service are 20261203T021728Z-...-sendalexaoffertomaster-returns-a-self-generated-sdp-answer-when.md (a different operation's success path) and 20261204T205705Z-...-body-constraint-refusals-name-an-unmodeled-badrequestexception-in.md (the x-amzn-errortype header of REFUSED bodies, which owns the other replay failures in this corpus). The one earlier issue that touched this ground, 20261130T121751Z-kinesis-video-signaling-geticeserverconfig-iceserverlist-diverges-relay-uris-name-an-authority.md, is RESOLVED (fixed) — the set size it also reported is now correct (two entries are issued), but the announced authority still diverges, so this is net-new and not closed by it.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout (emulator_up=true; health 200 and the data listener accepting on port 37529; steps_total 21, steps_passed 16, steps_mismatched 5, score_pct 76.2).

Cause 1 — fixture kinesis-video-signaling-ice-server-config-from-https-endpoint, step task#4, operation GetIceServerConfig, verdict mismatch:
  expected_status 200, actual_status 200
  $.IceServerList[0]: missing (expected {'Password': '<shaped-not-asserted>', 'Ttl': 300, 'Uris': ['<shaped-not-asserted>'], 'Username': '<shaped-not-asserted>'}, got {'Uris': ['turn:127.0.0.1:40953?transport=udp', 'turns:127.0.0.1:40953?transport=udp', 'turns:127.0.0.1:40953?transport=tcp'], 'Username': '1796479445:v90YBcJ1qDcDFhkH', 'Password': '3GvL2Ma32AIrQn5BjBOQIQXSqZQRPuMF', 'Ttl': 300})
  $.IceServerList[0].Uris[0]: host_not_own (expected '<shaped-not-asserted>', got 'turn:127.0.0.1:40953?transport=udp')
Expected per the asserted rule: scheme and transport as served, with the authority being the address this emulator answers this request on. Actual: a loopback literal on port 40953, which is not the accepting data listener (37529). The port/host literals above are one run's values and are NOT the requirement — the requirement is that the authority equal the served endpoint's.

Cause 2 — fixture kinesis-video-signaling-signaling-member-length-and-enum-limits, step task#4, operation GetIceServerConfig, verdict mismatch:
  expected_status 200, actual_status 200
  $.IceServerList[0]: missing / $.IceServerList[1]: missing (each expected {'Password','Ttl':300,'Uris':[3 entries],'Username'} shaped, got the two minted sets below)
  $.IceServerList[0].Uris[0]: host_not_own (got 'turn:127.0.0.1:36971?transport=udp')
  $.IceServerList[0].Uris[1]: host_not_own (got 'turns:127.0.0.1:36971?transport=udp')
  $.IceServerList[0].Uris[2]: host_not_own (got 'turns:127.0.0.1:36971?transport=tcp')
  $.IceServerList[1].Uris[0]: host_not_own (got 'turn:127.0.0.1:36971?transport=udp')
  $.IceServerList[1].Uris[1]: host_not_own (got 'turns:127.0.0.1:36971?transport=udp')
  $.IceServerList[1].Uris[2]: host_not_own (got 'turns:127.0.0.1:36971?transport=tcp')
Note the announced port differs between the two fixtures (40953 vs 36971) and matches neither the health/data listener: the announced authority is not a stable property of the serving process, which is itself the defect.

Model evidence (services/service-com-amazonaws-kinesisvideosignaling-awsacuitysignalingservice/smithy-model/com-amazonaws-kinesisvideosignaling-awsacuitysignalingservice.json): IceServerList = list<IceServer>; IceServer{Uris: list<Uri @length 1..256> documented as I-D.petithuguenin-behave-turn-uris URIs, Username/Password @length 1..256 @pattern ^[a-zA-Z0-9_.-]+$, Ttl @range 30..86400}; GetIceServerConfig http POST /v1/get-ice-server-config, success 200.
Code evidence: src/ops/get_ice_server_config.rs line 391 resolves the relay URIs from ctx.endpoint(); src/state/relay_address.rs relay_authority (lines 64-76) falls back to configured_authority() (lines 131-142), which reports a loopback literal plus the env-derived data port, so an announced authority can end up naming neither the host the caller reached nor the port actually bound; turn_uris (lines 115-120) then stamps that authority onto all three transports of every one of the OFFERED_RELAYS entries (line 106).

## Steps to Reproduce
1. git clone the repo and boot the emulator built from this checkout; note the address/port the data listener is actually accepting on (reported by /__admin/health and the data listener line).
2. Cause 1 — replay fixture kinesis-video-signaling-ice-server-config-from-https-endpoint and look at step task#4: create a signaling channel via the Kinesis Video control plane, then POST /v1/get-ice-server-config with that ChannelARN (Service omitted or "TURN") over the emulator's own https endpoint. The response is 200 with IceServerList[0].Uris entries of the form turn:/turns:<authority>?transport=..., where <authority> is a loopback literal on a port that is NOT the listener the request arrived on.
3. Compare each announced authority with the address the request was served on: they differ in host and in port, so dialling any announced URI reaches nothing.
4. Cause 2 — replay fixture kinesis-video-signaling-signaling-member-length-and-enum-limits and look at step task#4: the same call is inspected across the whole offered set. All two IceServer entries and all three transport URIs of each carry the same foreign authority (and a different port from the one seen in step 2), so no list entry and no transport provides a dialable fallback.
5. Repeat the call inside the issuance's Ttl: the held credentials are re-addressed through the same resolution, so the repeat answer announces the same foreign authority.
