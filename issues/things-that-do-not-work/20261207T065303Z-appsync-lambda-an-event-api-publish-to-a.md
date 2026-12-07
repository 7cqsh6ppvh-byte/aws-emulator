Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: appsync__lambda.event-invoke-on-publish-handler-broadcasts-events-unchanged appsync__lambda.event-namespace-direct-lambda-top-level-error-publish-rejected
Issue-Key: appsync__lambda.event-invoke-on-publish-handler-broadcasts-events-unchanged|run#37|AssertionError|assert got is not None, (
Issue-Key: appsync__lambda.event-namespace-direct-lambda-top-level-error-publish-rejected|_settle#21|AssertionError|raise AssertionError(
Issue-Commit: 995c1eca1f2d052925d7d7ce52a4a15085b12588

# appsync__lambda: an Event API publish to a channel namespace with a DIRECT Lambda onPublish handler is accepted (200) and the handler runs, but no event is ever broadcast to a subscriber on the realtime endpoint

> _Note: this issue was identified against the code base at commit `995c1eca1f2d052925d7d7ce52a4a15085b12588`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Publish

## Description
One net-new root cause in the AppSync Event API data plane, grounded in two failing behavioral checks.

Cause 1 of 1: published events never reach a channel subscriber, although the publish is accepted and the onPublish Lambda handler is invoked.

AWS: an Event API channel namespace is created with handlerConfigs.onPublish = {behavior: DIRECT, integration: {dataSourceName: <lambda ds>, lambdaConfig: {invokeType: REQUEST_RESPONSE}}} (Smithy: appsync CreateChannelNamespace, POST /v2/apis/{apiId}/channelNamespaces, input member handlerConfigs -> HandlerConfigs; name @length 1..50, pattern ^([A-Za-z0-9](?:[A-Za-z0-9\-]{0,48}[A-Za-z0-9])?)$). A client publishes over the API's HTTP data-plane domain (POST <http-domain>/event with {"channel": "<namespace>/<path>", "events": ["<json>"]}) and AWS answers HTTP 200 {"failed": [], "successful": [{"identifier": "<uuid>", "index": 0}]} — the uuid and index come from the request, not from a fixture. AWS then BROADCASTS the resulting events to every client subscribed to that channel on the API's realtime domain, as a WebSocket frame {"type": "data", "id": "<the subscriber's subscription id>", "event": "<json payload>"}. With a REQUEST_RESPONSE onPublish handler the broadcast carries the events the handler RETURNED (so a rewritten payload is what subscribers see); with a handler that returns no top-level error the non-vetoed events are delivered unchanged. The Event API publish/subscribe wire frames are not part of the appsync Smithy model — recorded behavior only for the frame shapes above; the 200 publish answer is taken from the recorded response.

Emulator: the publish leg and the handler leg both work and the broadcast leg does nothing. POST /event answers 200 with the event listed in "successful", and the function's log shows it ran (ON-PUBLISH {"namespace": "waits", "nonces": ["<nonce>"]} between START/END/REPORT for that request id), but no {"type": "data"} frame for that channel's subscription id ever arrives on the realtime socket. In the second check the harness publishes a plain probe event up to ten times, needing three consecutive accepted-and-delivered publishes before it can even begin its assertions; every publish answers 200 with one entry in "successful" and zero data frames are drained, so the streak never reaches 1.

Why: fanout is the whole point of an Event API. A client relying on AWS's behavior subscribes to a channel, publishes, and receives the (possibly handler-rewritten) events; here it receives nothing forever while every publish reports success, so an application cannot be exercised at all and no onPublish filtering/rewriting contract — nor the veto/refusal contract that depends on a live broadcast control — is observable.

Fix: the Event API data-plane broadcast path — after the onPublish integration returns, the channel-namespace dispatch must deliver each resulting event to every subscription whose channel matches, as a data frame carrying that subscription's id. The publish handler and the realtime/subscription registry in the appsync data-plane component, not the Lambda invoke path (which already runs).

Note: open issue 20261127T155934Z-appsync-lambda-8-net-new-causes-event-invocations.md lists these two check ids under its Cause 4 ("Event API direct-Lambda onPublish/onSubscribe handlers are not invoked, or their result is ignored"), but its recorded replay keys are later assertions in both checks (the handler-answer comparison, and the 403 veto assertion) and the suite did not mark either check as owned: the handler now demonstrably runs, and the failure has moved to the broadcast step, which is the cause described here.

Traces: appsync__lambda.event-invoke-on-publish-handler-broadcasts-events-unchanged, appsync__lambda.event-namespace-direct-lambda-top-level-error-publish-rejected.

## Evidence
Check appsync__lambda.event-invoke-on-publish-handler-broadcasts-events-unchanged [mismatch]:
AssertionError: the REQUEST_RESPONSE namespace never broadcast an event; last publish 200: {'failed': [], 'successful': [{'identifier': '021caa78-77c0-4432-b2a9-c200a05827bc', 'index': 0}]}; handler log ['INIT_START ...', 'START RequestId: 6ab5782c-... Version: $LATEST', 'ON-PUBLISH {"namespace": "waits", "nonces": ["2a71e8c5ee7c4262bd34c4567912b6d5"]}', 'END RequestId: ...', 'REPORT RequestId: ...'].
Expected: a WebSocket frame {"type": "data", "id": <the waits/feed subscription id>, "event": ...} whose decoded payload equals the handler's answer {"rewritten": true, "nonce": <the published nonce>}. Actual: no data frame within 10 s per publish, retried 8 times with fresh nonces. (identifier/request-id/nonce values are per-run; the requirement is that one data frame arrives per accepted publish.)

Check appsync__lambda.event-namespace-direct-lambda-top-level-error-publish-rejected [mismatch]:
AssertionError: probe events never reached the subscriber 3 times in a row; last publish answer {'failed': [], 'successful': [{'identifier': '38adbc95-d671-4781-9a0b-438988f2af96', 'index': 0}]}.
Expected: each accepted publish of the unvetoed probe [{"n": 0}] to /<namespace>/hall is drained from the subscriber's socket within 4 s. Actual: HTTP 200 with one "successful" entry on every attempt and no data frame at all, so the check never reaches its veto assertions (publish answering 403 with errorType CustomErrorException and the function's own message).

## Steps to Reproduce
1. CreateApi an Event API with API_KEY auth and read its dns HTTP and REALTIME domains. 2. Create a Lambda data source (onPublish function that logs its input and returns {"events": [...]}) and CreateChannelNamespace with handlerConfigs.onPublish = {behavior: DIRECT, integration: {dataSourceName: <ds>, lambdaConfig: {invokeType: REQUEST_RESPONSE}}}. 3. Open a WebSocket to the REALTIME domain with the header-<base64 {host,x-api-key}> subprotocol and subscribe to "<namespace>/feed". 4. POST <HTTP domain>/event with {"channel": "<namespace>/feed", "events": ["{\"nonce\": \"<n>\"}"]} and the x-api-key header. 5. Observe the 200 answer with one "successful" entry and the function's ON-PUBLISH log line, then wait on the socket: no {"type": "data"} frame for the subscription id arrives. Replay the checks in trace_ids.
