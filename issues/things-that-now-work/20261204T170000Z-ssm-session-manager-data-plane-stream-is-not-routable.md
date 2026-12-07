Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: kms__ssm.session-log-in-s3-is-encrypted-under-the-bucket-default-key
Issue-Key: kms__ssm.session-log-in-s3-is-encrypted-under-the-bucket-default-key|__init__#17|WebSocketBadStatusException|self.ws = websocket.create_connection(
Issue-Commit: 8133ebe260b7cb1c7e11e2995dae089129b7fabf

# ssm: the Session Manager data-plane stream is not routable, so an S3 session log is never produced

> _Split out of `issues/things-that-now-work/20261127T103003Z-kms-ssm-6-causes-securestring-reads-follow-a.md`, whose other five causes (the `SecureString` key binding, the `kms:Encrypt` authorization of the write, the key-spec refusal, the advanced-tier envelope and the constraint-clause value) are fixed. This cause is a CAPABILITY the emulator does not have yet, so it is filed on its own rather than reported as resolved with them._
>
> _Same root cause as `issues/things-that-do-not-work/20261117T140330Z-ec2-ssm-the-session-manager-data-channel-is.md`, which carries four further traces of the same unreachable data channel. Whoever picks either one up serves both; this report exists so the check below is not lost, and may be closed together with that one._

## Operation
StartSession

## Description
Cause 1 of 1: the Session Manager data-plane stream is not routable, so an S3 session log is never produced.
  AWS: recorded behavior only. A started session's StreamUrl accepts a WebSocket handshake (HTTP 101) on the session data-plane endpoint, and the session's log is then written to the configured S3 bucket under the bucket's default key.
  Emulator: the handshake is refused HTTP 404 with x-amzn-errortype UnknownService and body {"__type":"UnknownService","message":"could not resolve a target service from the request (no SigV4 credential scope, X-Amz-Target, or Host header)"} — the router cannot resolve the stream URL to a service, so no session can be opened.
  Why: no client can open a Session Manager session, so nothing that depends on session output (including encrypted S3 session logs) works.
  Fix: the request router's handling of the session data-plane WebSocket endpoint (the ssmmessages/stream route the StreamUrl points at). `StartSession`/`ResumeSession` announce `wss://<emulator authority>/v1/data-channel/<session id>?stream=input` (`crate::state::sessions::stream_url`), and this emulator's front door serves one buffered request per call and refuses a protocol upgrade — so the channel needs a socket of the CORE's own, the way `services/service-com-amazonaws-apigatewayv2-apigatewayv2/src/state/websocket_transport.rs` and `services/service-com-amazonaws-ecs-amazonec2containerservicev20141113/src/service/exec_data_channel.rs` already open one (`engine.listeners().tcp_plaintext(..)` plus `service_common::in_band_tls` for the announced `wss://`). Behind the handshake belong the data channel's own opening message (the `TokenValue` the start answered, validated against the named session), the Session Manager agent framing, the interactive shell of the target node's guest, and the session log written to the bucket the session preferences document configures — which S3 then encrypts under that bucket's default key.
  Traces: kms__ssm.session-log-in-s3-is-encrypted-under-the-bucket-default-key.

## Evidence
kms__ssm.session-log-in-s3-is-encrypted-under-the-bucket-default-key — websocket._exceptions.WebSocketBadStatusException: Handshake status 404 Not Found ... {"__type":"UnknownService","message":"could not resolve a target service from the request (no SigV4 credential scope, X-Amz-Target, or Host header)"}.

## Steps to Reproduce
1. Build and boot the emulator from this checkout.
2. ssm.start_session against a registered managed node and read SessionId, TokenValue and StreamUrl from the response.
3. Open the returned StreamUrl as a WebSocket against the same emulator endpoint -> expect HTTP 101; observe 404 UnknownService.
4. With a session log bucket configured, expect the session's log to be written to that bucket and reported encrypted under the bucket's default key.
