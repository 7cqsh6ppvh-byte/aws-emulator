Issue-Source: trace-sweep-divergence
Issue-Trace: bedrock-agentcore-error-double-stop-and-invoke-terminated
Issue-Step: setup#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: bedrock-agentcore-error-double-stop-and-invoke-terminated
Issue-Shape-Id: com.amazonaws.bedrockagentcore#AmazonBedrockAgentCore
Issue-Key: bedrock-agentcore|StartBrowserSession|2xx->2xx|$.streams.automationStream.streamEndpoint
Issue-Key: bedrock-agentcore|StartBrowserSession|2xx->2xx|$.streams.liveViewStream.streamEndpoint
Issue-Commit: cfe54784acb55b15b8dc821407c3322100132bf2

# StartBrowserSession reports browser stream endpoints on a listener the service is not reached on

> _Note: this issue was identified against the code base at commit `cfe54784acb55b15b8dc821407c3322100132bf2`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartBrowserSession

## Description
A started browser session's returned stream endpoints are composed on an unrelated loopback authority instead of the address the caller reached the service at, so the only handles on the session point nowhere.

Cause 1 of 1: StartBrowserSession's streams.automationStream.streamEndpoint and streams.liveViewStream.streamEndpoint announce a host:port that is not the listener serving the request.

AWS: Smithy: StartBrowserSession (PUT /browsers/{browserIdentifier}/sessions/start, success 200) output member `streams` -> BrowserSessionStream, whose `automationStream` (@required) is AutomationStream with `streamEndpoint` @required, target BrowserStreamEndpoint, @length min 10 max 512, documented "The endpoint URL for the automation stream. This URL is used to establish a WebSocket connection to the stream for sending commands and receiving responses"; `liveViewStream` is LiveViewStream with `streamEndpoint` @length 10..512, documented "The endpoint URL for the live view stream. This URL is used to establish a connection to receive visual updates from the browser session." The model therefore makes each value a URL the client dials to reach THAT session. The model does not spell the URL's composition, so for the authority this is recorded behavior only: the recording shows AWS composing both on the AgentCore service endpoint of the signed region, `wss://bedrock-agentcore.<region>.amazonaws.com/browser-streams/{browserIdentifier}/sessions/{sessionId}/automation` and `https://bedrock-agentcore.<region>.amazonaws.com/browser-streams/{browserIdentifier}/sessions/{sessionId}/live-view` — i.e. the endpoint the request itself was made against, scheme wss for the automation stream and https for the live view, with the per-browser/per-session path layout and one trailing segment per stream. A concrete host, port or session id from any one run is a value filling that template, never part of it; what IS the requirement is that the announced authority is the one the caller is already talking to — the request's Host header or absolute-form request-target authority, and, when the request names none, this service's own published endpoint host for the signed region.

Emulator: the scheme, the path layout and the session identity are right, but the authority is neither. Replay was served on the emulator's data listener (health and the data listener both answer on the port the corpus was replayed against), and the 200 response announced `wss://127.0.0.1:44003/browser-streams/aws.browser.v1/sessions/<sessionId>/automation` and `https://127.0.0.1:44003/browser-streams/aws.browser.v1/sessions/<sessionId>/live-view` — a loopback authority on a DIFFERENT port from the one the request arrived on, so the emulator announced an address other than the one it is reached on. Both members diverged on the same step, which is why the replay reported them as resource_not_identified rather than a per-run host difference: the announced address does not identify the session on any listener the caller can reach. Status (200) and the rest of the response shape match.

Why: a client of StartBrowserSession has no other handle on the session it just started — the automation stream is the bidirectional channel it drives the browser over and the live view stream is how it observes it. Taking the @required automationStream.streamEndpoint and dialling it connects to a port nothing serves, so every subsequent WebSocket connect or live-view fetch fails with a connection error even though the start returned 200 and the session is READY. An SDK or agent framework that threads the returned endpoint straight into its browser driver cannot use the emulated browser plane at all, and the failure surfaces as a transport error far from the call that produced the bad address rather than as a modelled error.

Fix: the endpoint-host resolution the StartBrowserSession handler feeds into the session record's stream materialisation — `crate::state::reported_endpoint_host` and the shared `service_common::data_plane_addressing::reached_endpoint_host` it delegates to, whose result is handed to `BrowserSessionStreamRecord::materialized` and then read back by `BrowserSessionRecord::streams()` for StartBrowserSession, GetBrowserSession and UpdateBrowserStream alike. It must resolve to the authority actually serving the request (the Host header / absolute-form authority when the request carries one), and otherwise to this service's own endpoint host `bedrock-agentcore.<region>.amazonaws.com` for the signed region — never to another listener this process happens to answer on. Because all three operations read the stored record, fixing the composition at the start path fixes the reads with it.

Related but not covering: open issue 20261127T220709Z-bedrock-agentcore-evaluate-rating-and-the-default-browser-viewport-remain.md owns the GetBrowserSession default-viewport divergence, and 20261203T135758Z-bedrock-agentcore-secretsmanager-bedrock-agentcore-4-net-new-causes-startbrowsersession-startcodeinterpretersession.md owns StartBrowserSession's certificate/proxy-secret refusals. Neither is about the announced stream authority, so this cause is net-new.

## Evidence
Fixture bedrock-agentcore-error-double-stop-and-invoke-terminated, step setup#1, operation StartBrowserSession, verdict mismatch, expected status 200 / actual status 200.

$.streams.automationStream.streamEndpoint: resource_not_identified
  expected: wss://bedrock-agentcore.us-west-2.amazonaws.com/browser-streams/aws.browser.v1/sessions/{{session_id}}/automation
  actual:   wss://127.0.0.1:44003/browser-streams/aws.browser.v1/sessions/1a2446a32be0000000000000001/automation

$.streams.liveViewStream.streamEndpoint: resource_not_identified
  expected: https://bedrock-agentcore.us-west-2.amazonaws.com/browser-streams/aws.browser.v1/sessions/{{session_id}}/live-view
  actual:   https://127.0.0.1:44003/browser-streams/aws.browser.v1/sessions/1a2446a32be0000000000000001/live-view

The session id is templated by the fixture and the concrete loopback host/port is environment-specific; the divergence that remains after both is that the announced authority is a port OTHER than the data listener the step was served on, so the URL is unreachable from the client that received it. Path layout, per-stream trailing segments and schemes (wss for automation, https for live view) all agree with the recording.

Code: services/service-com-amazonaws-bedrockagentcore-amazonbedrockagentcore/src/ops/start_browser_session.rs:247-248 (endpoint_host resolution) and :338,:347 (record built with it, streams() returned); src/state.rs:2634-2647 (reported_endpoint_host); src/state/browser.rs:168-180 (BrowserSessionStreamRecord::materialized) and :335-349 (BrowserSessionRecord::streams).

## Steps to Reproduce
1. Boot the emulator from this checkout and note the port its data listener accepts on.
2. Replay fixture bedrock-agentcore-error-double-stop-and-invoke-terminated, step setup#1: PUT /browsers/aws.browser.v1/sessions/start signed for us-west-2.
3. Read streams.automationStream.streamEndpoint and streams.liveViewStream.streamEndpoint off the 200 response.
4. Observe the authority in both URLs is 127.0.0.1 on a port that is not the data listener the request was just served on, rather than the host:port the request was addressed to (or bedrock-agentcore.us-west-2.amazonaws.com when the request names no host).
5. Attempt to connect to the returned automation endpoint: the connection fails because nothing serves that port.
6. Equivalently, call GetBrowserSession for the same sessionId and see the same stored endpoints reported back.
