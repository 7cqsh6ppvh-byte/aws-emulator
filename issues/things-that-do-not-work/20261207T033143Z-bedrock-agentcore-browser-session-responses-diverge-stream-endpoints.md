Issue-Source: trace-sweep-divergence
Issue-Trace: bedrock-agentcore-browser-session-lifecycle
Issue-Step: setup#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: bedrock-agentcore-browser-session-lifecycle bedrock-agentcore-error-double-stop-and-invoke-terminated bedrock-agentcore-update-browser-stream bedrock-agentcore-browser-session-get-malformed-id-validation
Issue-Shape-Id: com.amazonaws.bedrockagentcore#AmazonBedrockAgentCore
Issue-Key: bedrock-agentcore|StartBrowserSession|2xx->2xx|$.streams.automationStream.streamEndpoint
Issue-Key: bedrock-agentcore|StartBrowserSession|2xx->2xx|$.streams.liveViewStream.streamEndpoint
Issue-Key: bedrock-agentcore|GetBrowserSession|2xx->2xx|$.streams.automationStream.streamEndpoint
Issue-Key: bedrock-agentcore|GetBrowserSession|2xx->2xx|$.streams.liveViewStream.streamEndpoint
Issue-Key: bedrock-agentcore|UpdateBrowserStream|2xx->2xx|$.streams.automationStream.streamEndpoint
Issue-Key: bedrock-agentcore|UpdateBrowserStream|2xx->2xx|$.streams.liveViewStream.streamEndpoint
Issue-Related: 20261127T220709Z-bedrock-agentcore-evaluate-rating-and-the-default-browser-viewport-remain.md
Issue-Commit: 8c893f6ff97e340ef9163342cb96905ba2450da8

# bedrock-agentcore browser session responses diverge: stream endpoints name a host no client reaches, and the default viewport is not AWS's (4 causes)

> _Note: this issue was identified against the code base at commit `8c893f6ff97e340ef9163342cb96905ba2450da8`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartBrowserSession

## Description
FOUR causes, all on the browser tools plane's session representation. Causes 1-3 are the same fault reported by the three operations that publish a session's streams (they read one record, so a fixer must re-replay all three); cause 4 is the session's default viewport.

Cause 1 of 4: StartBrowserSession publishes stream endpoints on a host that is not the host the emulator is reached on, so the addresses it hands out resolve to the real AWS service instead of this process.
AWS: StartBrowserSession answers 200 with `streams` (BrowserSessionStream), whose `automationStream.streamEndpoint` is `@required` `@length(10..512)` and is "used to establish a WebSocket connection to the stream for sending commands and receiving responses", and whose `liveViewStream.streamEndpoint` is "used to establish a connection to receive visual updates from the browser session" (Smithy: StartBrowserSession output member `streams` -> BrowserSessionStream; AutomationStream$streamEndpoint, LiveViewStream$streamEndpoint). AWS's requirement on these two members is therefore that each one is an address of the SERVICE THAT SERVED THE RESPONSE, reachable by the caller that just got it; the host is the serving endpoint's, and only the scheme, the layout and the session identity are the session's. The recorded response asserts the members by shape, not by literal value, precisely because the host is environment-dependent.
Emulator: the endpoints are built on the PUBLIC AWS endpoint host for the request's region, `wss://bedrock-agentcore.<region>.amazonaws.com/browser-streams/{browserIdentifier}/sessions/{sessionId}/automation` and `https://bedrock-agentcore.<region>.amazonaws.com/.../live-view`. The replay verdict for both members is `host_not_own`: the emulator announced an authority other than the one it is reached on (its own data listener), so the two addresses are not its own.
Why: a client that does what the response tells it to do dials the real AWS endpoint — it leaves the emulated environment entirely. Browser automation over the automation stream and any embedded live view therefore cannot connect at all (name resolution or auth failure against real AWS, or worse, traffic sent off-box), even though the session itself exists and every other member of the response is right. This is the one member pair whose whole purpose is to be connected to.
Fix: the host the streams are materialised on must be the host this service is REACHED on for the request being served (the request's authority / the emulator's own data endpoint), not the AWS public endpoint for the region. It belongs where the endpoint host is resolved for the record — `crate::state::reported_endpoint_host`, consumed by StartBrowserSession's handler and passed into `BrowserSessionStreamRecord::materialized`. Because the endpoints are persisted on the session record at start time, fixing the start fixes the reads: the scheme, the `/browser-streams/{browserIdentifier}/sessions/{sessionId}/{automation,live-view}` layout and the stream identity are all correct and must not change.
Traces: bedrock-agentcore-browser-session-lifecycle#setup#1 (and bedrock-agentcore-error-double-stop-and-invoke-terminated#setup#1).

Cause 2 of 4: GetBrowserSession reports those same non-own stream endpoints back.
AWS: GetBrowserSession answers 200 with the session's `streams`, the same BrowserSessionStream the start published (Smithy: GetBrowserSession output member `streams`), so a read must report endpoints the reading client can reach.
Emulator: the read returns the stored `wss://bedrock-agentcore.<region>.amazonaws.com/...automation` and `https://bedrock-agentcore.<region>.amazonaws.com/...live-view`; the replay flags both members `host_not_own` on every read of a started session.
Why: a client that discovers a session's streams by reading the session — the normal path for a process that did not start it — is handed the same unreachable AWS addresses, so stream use is broken for readers too, not just for the starter.
Fix: same component as cause 1 (the session record's stream endpoints), read path unchanged: GetBrowserSession must keep reporting exactly what the record holds, so correcting the host at materialisation is what closes it. If the record is instead re-addressed per read, the read's own host is the one to use.
Traces: bedrock-agentcore-browser-session-lifecycle#task#2 (and #teardown#5, bedrock-agentcore-update-browser-stream#task#3 and #task#5).

Cause 3 of 4: UpdateBrowserStream reports them as well.
AWS: UpdateBrowserStream answers 200 with `streams` `@required` beside `updatedAt` (Smithy: UpdateBrowserStream output; errors include ValidationException 400, ResourceNotFoundException 404, ConflictException 409), i.e. the session's streams as they stand after the update — again addresses of the serving endpoint.
Emulator: the same two non-own AWS-host endpoints are echoed after a stream update; the replay flags both members `host_not_own`.
Why: a client that enables the automation stream and then dials the endpoint in that very response still leaves the emulated environment, so the update appears to succeed while the stream it just enabled is unusable.
Fix: same component as cause 1; the update must not mint a different authority than the start, so the single host source is the thing to correct.
Traces: bedrock-agentcore-update-browser-stream#task#2 (and #task#4).

Cause 4 of 4: a session started with no `viewPort` runs with the emulator's own surface size instead of AWS's default viewport.
AWS: `viewPort` is optional on StartBrowserSession and the model documents "If not specified, Amazon Bedrock AgentCore uses a default viewport size"; GetBrowserSession reports the session's effective `viewPort`, whose `width` and `height` are both `@required` with ranges 320..3840 and 240..2160 (Smithy: StartBrowserSession input member `viewPort`; shape ViewPort). AWS does not publish the default in prose, so the requirement is recorded behavior: the recorded GetBrowserSession of a session started WITHOUT a viewport reports `width: 1456`, `height: 819`. That pair is a fixed service constant for the default (not a per-run value): it is the same for every session started without a viewport.
Emulator: it reports `width: 1280`, `height: 720` — `DEFAULT_SURFACE_WIDTH`/`DEFAULT_SURFACE_HEIGHT`, this process's own render surface size.
Why: a client that lays out or asserts against the default viewport (coordinate math for pointer actions, screenshot dimensions, page-rendering expectations) computes against the wrong visible area, and every pointer coordinate near the right or bottom edge of AWS's default viewport falls off this emulator's smaller screen and is reported FAILED.
Fix: the default-viewport constants the effective viewport is read from — `effective_view_port` in the browser state plane, reading `DEFAULT_SURFACE_WIDTH`/`DEFAULT_SURFACE_HEIGHT` — must carry the service's default (1456 x 819), which is also the surface a session's actions and screenshots are performed against, so one edit keeps the reported viewport and the rendered surface identical. Note: the open issue 20261127T220709Z-bedrock-agentcore-evaluate-rating-and-the-default-browser-viewport-remain.md records this as BLOCKED "for want of the recorded pair" and does not own this cluster's replay key; this replay DOES report the expected pair, so the cause is no longer blocked and is filed here with the value it needs.
Traces: bedrock-agentcore-browser-session-get-malformed-id-validation#task#4.

## Evidence
Replay of simparity-wire-aws-v1 against the booted emulator (emulator_up=true, 166 steps, 144 passed, 22 mismatched). Four net-new clusters, none carrying `stub_path` or `owned_by`:

Cause 1 — bedrock-agentcore-browser-session-lifecycle#setup#1, StartBrowserSession, expected 200 / actual 200:
  $.streams.automationStream.streamEndpoint: host_not_own (expected <shaped-not-asserted>, got 'wss://bedrock-agentcore.us-west-2.amazonaws.com/browser-streams/aws.browser.v1/sessions/<sessionId>/automation')
  $.streams.liveViewStream.streamEndpoint: host_not_own (expected <shaped-not-asserted>, got 'https://bedrock-agentcore.us-west-2.amazonaws.com/browser-streams/aws.browser.v1/sessions/<sessionId>/live-view')
  affected_count 2 (also bedrock-agentcore-error-double-stop-and-invoke-terminated#setup#1).

Cause 2 — bedrock-agentcore-browser-session-lifecycle#task#2, GetBrowserSession, expected 200 / actual 200: the same two members, same host_not_own verdict; affected_count 4 (#teardown#5, bedrock-agentcore-update-browser-stream#task#3, #task#5).

Cause 3 — bedrock-agentcore-update-browser-stream#task#2, UpdateBrowserStream, expected 200 / actual 200: the same two members, same host_not_own verdict; affected_count 2 (#task#4).

Cause 4 — bedrock-agentcore-browser-session-get-malformed-id-validation#task#4, GetBrowserSession, expected 200 / actual 200:
  $.viewPort.width: value_mismatch (expected 1456, got 1280)
  $.viewPort.height: value_mismatch (expected 819, got 720)
(this cluster also carries the two stream-endpoint host_not_own verdicts of cause 2, which is why it is bundled here.)

Source of the emulated values: `BrowserSessionStreamRecord::materialized` composes `{scheme}://{endpoint_host}/browser-streams/...`, with `endpoint_host` taken from `crate::state::reported_endpoint_host(request_region)` in StartBrowserSession's handler (services/service-com-amazonaws-bedrockagentcore-amazonbedrockagentcore/src/state/browser.rs:159-181 and src/ops/start_browser_session.rs:246-247); the default viewport comes from `effective_view_port` (src/state/browser.rs:108-116) over `DEFAULT_SURFACE_WIDTH = 1280` / `DEFAULT_SURFACE_HEIGHT = 720` (src/state/browser_actions.rs:49-52). Host, port and generated session ids differ per environment and are not the requirement; the requirement is that the announced authority is the emulator's own, and that the default viewport is the service's fixed pair.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus simparity-wire-aws-v1.
2. Cause 1: fixture bedrock-agentcore-browser-session-lifecycle, step setup#1 — PUT /browsers/aws.browser.v1/sessions/start. Inspect $.streams.automationStream.streamEndpoint and $.streams.liveViewStream.streamEndpoint: observe the authority `bedrock-agentcore.<region>.amazonaws.com` instead of the host the request was served on; dialling either address does not reach the emulator.
3. Cause 2: same fixture, step task#2 — GET /browsers/aws.browser.v1/sessions/get?sessionId=<the started session>. The same two members report the same non-own authority.
4. Cause 3: fixture bedrock-agentcore-update-browser-stream, step task#2 — PUT /browsers/aws.browser.v1/sessions/streams/update?sessionId=<session> with a streamUpdate. The returned $.streams carries the same non-own authority.
5. Cause 4: fixture bedrock-agentcore-browser-session-get-malformed-id-validation, step task#4 — GET /browsers/{browserIdentifier}/sessions/get?sessionId=<a session started with NO viewPort>. Expect viewPort {"width": 1456, "height": 819}; observe {"width": 1280, "height": 720}.
