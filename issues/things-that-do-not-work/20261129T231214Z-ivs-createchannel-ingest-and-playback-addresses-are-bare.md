Issue-Source: trace-sweep-divergence
Issue-Trace: ivs-channel-lifecycle
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: ivs-channel-lifecycle ivs-viewer-session-revocation
Issue-Shape-Id: com.amazonaws.ivs#AmazonInteractiveVideoService
Issue-Key: ivs|CreateChannel|2xx->2xx|$.channel.ingestEndpoint
Issue-Key: ivs|CreateChannel|2xx->2xx|$.channel.playbackUrl
Issue-Related: 20261128T133221Z-ivs-createchannel-announces-channel-addresses-no-out-of.md
Issue-Commit: fbdf065f4081ed74b3f199cb2f8c1c4fbe917f6f

# ivs CreateChannel ingest and playback addresses are bare IP:port socket authorities, not AWS-shaped hostnames

> _Note: this issue was identified against the code base at commit `fbdf065f4081ed74b3f199cb2f8c1c4fbe917f6f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateChannel

## Description
Replaying the wire corpus simparity-wire-aws-v1 against this checkout leaves ONE divergence cluster that the replay reports as unowned (owned_by [], stub_path ""): CreateChannel's 200 fills all three of a channel's announced address members with a bare socket authority instead of the hostname class AWS's recording pins. This issue has ONE cause; the fixer must close it and re-replay its step before submitting.

Cause 1 of 1: the three announced address members of a created channel ($.channel.ingestEndpoint, $.channel.srt.endpoint and $.channel.playbackUrl) are IP-literal-plus-port socket authorities rather than resolvable, AWS-shaped hostnames. Fixture ivs-channel-lifecycle, step task#1; the cluster also covers ivs-viewer-session-revocation#setup#1.

AWS: recorded behavior only for the FORM of these members. Smithy (services/service-com-amazonaws-ivs-amazoninteractivevideoservice/smithy-model/com-amazonaws-ivs-amazoninteractivevideoservice.json, com.amazonaws.ivs, restJson1; smithy_query query="operation" operation="CreateChannel", query="shape" shape="Channel,Srt,IngestEndpoint,PlaybackURL"): CreateChannel is POST /CreateChannel -> 200 {channel: Channel, streamKey: StreamKey}, errors AccessDeniedException 403 / PendingVerification 403 / ResourceNotFoundException 404 / ServiceQuotaExceededException 402 / ValidationException 400. Channel$ingestEndpoint -> IngestEndpoint, Channel$playbackUrl -> PlaybackURL and Srt$endpoint -> SrtEndpoint are plain strings with NO @length and NO @pattern; their docs are "Channel ingest endpoint, part of the definition of an ingest server, used when you set up streaming software", "Channel playback URL" and "The endpoint to be used when streaming with IVS using the SRT protocol". Because the model fixes no form, the recording is the authority, and the corpus does not pin these values literally (it reports them '<shaped-not-asserted>', since label, Region, account and channel id are per-run) — it pins their CLASS: (a) ingestEndpoint, and the srt.endpoint that equals it, is a resolvable DNS HOSTNAME carrying NO port, because the client supplies the protocol's own port itself when it composes rtmps://<ingestEndpoint>:443/app/<streamKey> or rtmp://<ingestEndpoint>:1935/...; and (b) playbackUrl is an absolute https:// URL whose HOST is a resolvable name (so a player can resolve it and validate TLS by hostname) and whose path is laid out /api/video/v1/<region>.<account>.channel.<channel-id>.m3u8, fetched exactly as it stands. The status here is correct (200) and no error code is involved; only the class of the three members diverges. The particular name, zone, Region, account and channel id of any one run are NOT the requirement.

Emulator: the replay reports verdict mismatch on an otherwise correct 200 (expected_status 200, actual_status 200) with three divergent keys — $.channel.ingestEndpoint value_mismatch (expected '<shaped-not-asserted>', got an IPv4 loopback literal plus a port), $.channel.srt.endpoint value_mismatch (the same socket authority), and $.channel.playbackUrl value_mismatch (expected '<shaped-not-asserted>', got an https URL whose AUTHORITY is likewise an IP literal plus a port, with the correct /api/video/v1/<region>.<account>.channel.<id>.m3u8 path after it). So all three members are now raw socket authorities: ingest/SRT carry a port the class forbids and no name at all, and the playback URL's host is an IP literal instead of a name. The announced ports are also not the one the replay reports the data listener accepting on, and the ingest and playback members announce DIFFERENT ports, so the two halves do not even agree on one address. This is a drift from the state described in 20261128T133221Z-ivs-createchannel-announces-channel-addresses-no-out-of.md, where playbackUrl was still a minted hostname; that issue is NOT reported as owning this cluster (owned_by []) and does not describe the playback member's present class.

Why: a client does not use either member as an opaque string. Streaming software and the documented IVS publish recipe compose rtmps://<ingestEndpoint>:443/app/<stream key>; handed an authority that already carries a port it composes an authority with two ports, which no encoder, URL parser or SRT client accepts, and a client that renders the value as an ingest-server name or validates TLS by hostname has no name to use at all — ingest never starts and no stream goes LIVE. On the playback side a player GETs the URL verbatim: an IP-literal authority defeats hostname-based TLS validation and any host-based routing or CDN-style rewriting a client does, and the port announced is not the one the service is reached on, so the fetch of the HLS master playlist AWS serves fails. Both halves of the IVS data plane are unusable while the control-plane response reports success.

Fix: the announced-address projection in services/service-com-amazonaws-ivs-amazoninteractivevideoservice/src/state/channel_endpoints.rs — announced_channel, which fills ingest_endpoint from the contribute plane's socket authority and copies it into the srt block, and announced_playback_url/announced_authority, which prefix the playback path with the reached authority. Both must announce an AWS-shaped hostname (no port for the ingest/SRT member) that an out-of-process client can resolve to the plane that answers it, pointed at the plane this deployment actually bound; the stored channel is not involved, since create_channel.rs persists none of the three members and delegates all of them to this projection.

Traces: ivs-channel-lifecycle#task#1 (representative), ivs-viewer-session-revocation#setup#1.

## Evidence
Replay summary: trace_set_id simparity-wire-aws-v1, bootstrap_signal false, emulator_up true ("/__admin/health answered 200 and the :35495 data listener accepts"), fixtures_replayed 15, steps_total 84, steps_passed 72, steps_mismatched 7, steps_blocked 5, steps_errored 0, score_pct 85.7, divergence_count 1.

Cause 1 cluster (net-new; owned_by [], stub_path ""):
  divergence_key: service=ivs|CreateChannel|status=200->200|keys=$.channel.ingestEndpoint,$.channel.playbackUrl,$.channel.srt.endpoint
  verdict mismatch; expected_status 200, actual_status 200 (the status is CORRECT; no error code is involved)
  fixture_id ivs-channel-lifecycle, step_key task#1; affected_count 2, other member ivs-viewer-session-revocation#setup#1
  detail:
    $.channel.ingestEndpoint: value_mismatch (expected '<shaped-not-asserted>', got '127.0.0.1:36781')
    $.channel.playbackUrl: value_mismatch (expected '<shaped-not-asserted>', got 'https://127.0.0.1:38343/api/video/v1/us-west-2.000000000000.channel.f97129950fac.m3u8')
    $.channel.srt.endpoint: value_mismatch (expected '<shaped-not-asserted>', got '127.0.0.1:36781')

Per-run values vs requirement: the IP literal '127.0.0.1', the ports '36781' and '38343', the account '000000000000', the Region 'us-west-2' and the channel id 'f97129950fac' are ONE run's values and change every run — they are not the finding. What diverges is the CLASS of each member: a resolvable hostname with no port, identical for ingestEndpoint and srt.endpoint; and an https URL whose host is a resolvable name, carrying the /api/video/v1/<region>.<account>.channel.<id>.m3u8 path. The emulator serves a socket authority (IP + port) for all three, and the two announced ports differ from each other and from the listener the replay reached.

Smithy used: CreateChannel POST /CreateChannel -> 200 {channel: Channel, streamKey: StreamKey}; errors AccessDeniedException 403, PendingVerification 403, ResourceNotFoundException 404, ServiceQuotaExceededException 402, ValidationException 400. Channel$ingestEndpoint -> IngestEndpoint (plain string, no @length, no @pattern), Channel$playbackUrl -> PlaybackURL (idem), Srt$endpoint -> SrtEndpoint (idem) — hence "recorded behavior only" for the form.

Source read for the fix location: src/state/channel_endpoints.rs — announced_channel (lines 108-128) sets ingest_endpoint = contribute.map(str::to_string) and clones it into the srt block, i.e. the member is the contribute plane's host:port verbatim (the module header's RULE, lines 7-19, adopts that socket authority including its port deliberately); announced_playback_url (lines 157-167) prefixes playback_path with announced_authority (lines 176-181), the authority the request reached, which in this deployment is an IP literal plus a port.

Related open issue, which the replay does NOT report as owning this cluster: 20261128T133221Z-ivs-createchannel-announces-channel-addresses-no-out-of.md (same representative step, describes playbackUrl as a minted *.playback.ivs.<zone> hostname — a class the emulator no longer serves). Named for context, not as coverage.

## Steps to Reproduce
Boot the emulator from this checkout and replay the wire corpus (replay_wire_corpus), or exercise the cause by hand against the data listener in region us-west-2:

1. POST /CreateChannel with a body naming only `name` (fixture ivs-channel-lifecycle, step task#1; ivs-viewer-session-revocation#setup#1 issues the same call in its setup phase). The response is 200.
2. Read $.channel.ingestEndpoint, $.channel.srt.endpoint and $.channel.playbackUrl from the response body.
3. Observe the two ingest members are the contribute plane's socket authority — an IP literal followed by ':<port>' — and not a hostname; AWS returns an ingest server as a resolvable hostname carrying NO port, which the client combines with the protocol's port itself.
4. Compose the publish URL the way a client does: ffmpeg ... -f flv "rtmps://<ingestEndpoint>:443/app/<streamKey.value>". The authority now carries two ports and is rejected before any connection is attempted; the same value used as srt://<srt.endpoint>:<port> fails the same way.
5. Observe $.channel.playbackUrl's authority is also an IP literal plus a port — a different port from the ingest member's, and not the port the replay reports the data listener accepting on. GET the URL as it stands from outside the emulator process (curl "<playbackUrl>"): hostname-based TLS validation has no name to check and the announced port is not the served one, where AWS serves the HLS master playlist.
6. Re-run: the IP, the two ports, the account and the channel id all change while the divergence persists — the per-run values are not the finding.

After a fix, re-replay ivs-channel-lifecycle#task#1 and its cluster member ivs-viewer-session-revocation#setup#1.
