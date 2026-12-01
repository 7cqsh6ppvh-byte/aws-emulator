Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda.url-get-event-v2-carries-raw-path-query-and-lowercased-headers
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda.url-get-event-v2-carries-raw-path-query-and-lowercased-headers|run#18|AssertionError|assert headers["host"] == host, f"host header must be the URL host, got {headers['host']!r}"
Issue-Commit: 76f746b5965121353b22ae227b995a601e952faf

# lambda: a function URL's payload-2.0 event reports a host carrying the listener's port

> _Filed out of `20261107T135301Z-lambda-9-net-new-root-causes-in-durable.md` (the part of
> cause 4 of 9 that is not the `cookies` array or `requestContext.http`, both resolved). The
> key above is that bundle's._

## Operation
Invoke

## Description
AWS: a function URL is published as `https://<url-id>.lambda-url.<region>.on.aws/`, an
authority with no port, and the payload-2.0 event reports that authority as `headers.host` and
as `requestContext.domainName` — so a client that takes the host out of the announced
`FunctionUrl` and a handler that reads the event's `host` read the same string.

Emulator: both report `127.0.0.1:44851` — the `host:port` of the loopback listener each
function URL is published on
(`crate::state::function_url::announced_authority` in
`services/service-com-amazonaws-lambda-awsgirapiservice/src/state/function_url.rs`, read by
`crate::service::function_url::event_for`). That IS the authority of the URL the client
followed, so the rule holds; what differs from AWS is that the authority carries a port at all,
because the emulator cannot publish on 443.

Why: a client that compares the event's host against the hostname of the announced URL (with
the port stripped, as AWS's own value has none) reads two different strings, and a handler that
enforces a host allow-list written for the documented form matches nothing.

Fix: either publish each function URL's address on the scheme's own port so the announced
authority has none, or carry a port-free authority a client can resolve. Both are decisions
about the published ADDRESS rather than about the event builder, which reports whatever
authority the URL was announced at.

## Evidence
"host header must be the URL host, got '127.0.0.1:44851'".

## Steps to Reproduce
1. `CreateFunctionUrlConfig(AuthType='NONE')` and read `FunctionUrl`.
2. GET it with a handler that echoes its event: `headers.host` is the announced authority
   including the port, where AWS's is a bare hostname.
