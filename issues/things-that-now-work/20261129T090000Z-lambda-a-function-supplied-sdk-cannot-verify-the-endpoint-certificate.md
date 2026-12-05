Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__sts.lambda-layer-boto3-shadows-the-runtime-sdk-and-reaches-sts-by-default lambda__sts.lambda-vendored-boto3-in-the-zip-reaches-sts-by-default-endpoint-resolution
Issue-Key: lambda__sts.lambda-layer-boto3-shadows-the-runtime-sdk-and-reaches-sts-by-default|_invoke#8|AssertionError|assert "FunctionError" not in response, (
Issue-Key: lambda__sts.lambda-vendored-boto3-in-the-zip-reaches-sts-by-default-endpoint-resolution|_invoke#6|AssertionError|assert "FunctionError" not in response, (
Issue-Commit: 7c686d71091806786cdd6101a8e36a3d7eadfcb8

# lambda: a function-supplied SDK reaches the service endpoint but cannot verify its certificate, because the core mints one certificate for loopback alone

> _Re-filed here from `20261127T121249Z-lambda-sts-a-function-supplied-boto3-cannot-import.md`, whose cause 1 (the runtime's incomplete standard library) is fixed: a function-supplied boto3 now imports, runs, resolves the endpoint and opens its connection. These two traces still fail, on the step after that one, so they are not recorded as working while the core change below is outstanding._

## Operation
Invoke

## Description
Cause 1 of 1: a client library the deployment package SHIPS — an SDK version pinned in a layer on `/opt/python`, or vendored beside the handler — has its own HTTP stack, so it resolves the service's own endpoint host, opens a socket to it and runs the TLS client itself, and then VERIFIES THE PEER NAME it dialled against the certificate that peer presented (`urllib3` reads `getpeercert()` and matches the host after the handshake). The endpoint of a service of this emulator is served in process at this machine's loopback address, and every listener and in-band upgrade of this process presents the ONE certificate the core mints, whose names are fixed at first use to `localhost`, `127.0.0.1`, `::1` and the operator's bind address. No such certificate can be the certificate of `sts.<region>.amazonaws.com`, so a client that repeats the name check itself refuses the session it just negotiated.

AWS: the handler's own SDK calls `sts:GetCallerIdentity` through default endpoint resolution and `Invoke` answers 200 with NO `X-Amz-Function-Error` and the identity document as the payload.

Emulator: `Invoke` answers `FunctionError 'Unhandled'` with the client's own transport fault — `{'errorMessage': 'An HTTP Client raised an unhandled exception: empty or no certificate, match_hostname needs a SSL socket or SSL context with either CERT_OPTIONAL or CERT_REQUIRED', 'errorType': 'HTTPClientError'}` — raised by the function's own `urllib3` on the peer certificate of the session it negotiated with this emulator's in-process endpoint.

Why: this is the last step between a function-supplied SDK and the services it calls. Everything before it works — the package's SDK imports, the endpoint host resolves to this machine, the connection opens and the handshake completes — so a function that pins an SDK version (one of the two supported ways to pin one) still cannot make a single call, and the fault it reports blames the peer's certificate rather than anything the customer can fix.

Fix: the CORE, which owns every certificate and every TLS configuration in this process (`vendor/server/src/tls_certificate_authority.rs:44-56` mints the one process certificate and fixes its names at first use; `vendor/server/src/listeners.rs:244` lends exactly that configuration to an in-band upgrade, and both are read-only from a service crate). It needs to be able to present a certificate covering the DNS NAME a client asked for in SNI — e.g. a `Listeners::tls_upgrader_covering(&[name])`, or a per-SNI certificate resolver over the same process authority — so that an in-process client which dialled a service's own endpoint host verifies the peer it reached. With that, the Lambda runtime's own TLS layer can also report the peer certificate in the parsed form `ssl.SSLSocket.getpeercert()` answers, which is the value the client matches the name against.

Traces: lambda__sts.lambda-layer-boto3-shadows-the-runtime-sdk-and-reaches-sts-by-default, lambda__sts.lambda-vendored-boto3-in-the-zip-reaches-sts-by-default-endpoint-resolution.

## Evidence
Expected `Invoke` 200 with no `X-Amz-Function-Error` and the handler's STS identity document. Actual, verbatim from the replay:
- `AssertionError: <fn> raised 'Unhandled': {'errorMessage': 'An HTTP Client raised an unhandled exception: empty or no certificate, match_hostname needs a SSL socket or SSL context with either CERT_OPTIONAL or CERT_REQUIRED', 'errorType': 'HTTPClientError', 'requestId': '…', 'stackTrace': […]}` (the SDK delivered as a layer)
- the identical document for the zip-vendored SDK.

Function names and request ids above are per-run values and are not part of the requirement.

## Steps to Reproduce
Publish a Lambda layer containing boto3/botocore under `python/` (or vendor them beside the handler in the zip), create a `python3.x` function using it whose handler does `import boto3` and calls `sts.get_caller_identity()` through default endpoint resolution, then `Invoke` it. Expect 200 with no `X-Amz-Function-Error` and the identity document; observe `FunctionError 'Unhandled'` with the client's `HTTPClientError` on the peer certificate of the endpoint it reached.
