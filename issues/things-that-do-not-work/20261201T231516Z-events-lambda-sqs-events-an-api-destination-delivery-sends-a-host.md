Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: events__lambda__sqs.api-destination-request-carries-the-documented-default-headers
Issue-Key: events__lambda__sqs.api-destination-request-carries-the-documented-default-headers|run#17|AssertionError|assert headers.get("host") == base.split("://", 1)[1].split("/", 1)[0], (
Issue-Commit: a7302fc86f8ed40876c0c2e44018c3bfc2a7ae06

# events: an API-destination delivery sends a Host header that is not the InvocationEndpoint's authority (the port is dropped)

> _Note: this issue was identified against the code base at commit `a7302fc86f8ed40876c0c2e44018c3bfc2a7ae06`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PutTargets

## Description
1 cause.

Cause 1 of 1: the Host header EventBridge puts on an api-destination request does not name the endpoint it is delivering to.
  AWS:      An EventBridge api-destination target delivers the matched event as an HTTP request to the ApiDestination's InvocationEndpoint, and the request's Host header is the authority of that endpoint — the endpoint URL's host, plus `:<port>` whenever the endpoint names a port that is not the scheme's default. Recorded behavior only (the model describes the endpoint, not the header set): the recording shows the delivered request carrying a Host equal to the endpoint URL's authority alongside the other default headers.
  Emulator: the delivered request's Host header carries only the host portion of the InvocationEndpoint and drops the `:<port>` the endpoint declares, so Host does not name the endpoint being addressed. Everything else about the delivery is reached — the request arrives at the target and its headers are observable — so this is the header the delivery client builds, not a routing failure.
  Why:      A destination that dispatches on Host (virtual hosting, a shared front door multiplexing several endpoints) receives requests it cannot route, and any receiver that verifies a signature covering the Host header rejects the delivery. A client cannot reconstruct the endpoint it was called on from the request.
  Fix:      The api-destination delivery client in the events service — the default header set it builds for an api-destination target: Host must be set from the InvocationEndpoint's full authority (host and, when present and non-default, port) rather than from its hostname alone.
  Traces:   events__lambda__sqs.api-destination-request-carries-the-documented-default-headers.

## Evidence
Expected: the delivered request's `host` header equals the authority of the ApiDestination InvocationEndpoint (host and, when the endpoint declares one, the port).
Actual: AssertionError: Host '127.0.0.1' does not name the endpoint 'https://127.0.0.1:40445/_aws/lambda-url/ac70630a6df24096a672c62ee7e86948' — the header carries the hostname only; the endpoint's port is dropped. (The specific host, port and URL id are this run's values; the requirement is that Host equal the configured endpoint's authority, whatever it is.)

## Steps to Reproduce
1. Create an EventBridge Connection and an ApiDestination whose InvocationEndpoint is an HTTPS URL that names an explicit non-default port.
2. PutRule + PutTargets with that ApiDestination as the target, then PutEvents with a matching event.
3. Capture the request the destination receives and read its `host` header: it holds only the endpoint's hostname, not `host:port`.
4. Replay the behavioral check events__lambda__sqs.api-destination-request-carries-the-documented-default-headers.
