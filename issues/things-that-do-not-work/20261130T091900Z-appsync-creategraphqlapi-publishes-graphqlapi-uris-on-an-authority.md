Issue-Source: trace-sweep-divergence
Issue-Trace: appsync-datasource-function-resolver-pipeline
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: appsync-datasource-function-resolver-pipeline appsync-source-api-association-auto-merge-reconfigure
Issue-Shape-Id: com.amazonaws.appsync#AWSDeepdishControlPlaneService
Issue-Key: appsync|CreateGraphqlApi|2xx->2xx|$.graphqlApi.uris.GRAPHQL
Issue-Key: appsync|CreateGraphqlApi|2xx->2xx|$.graphqlApi.uris.REALTIME
Issue-Commit: b3139024f74e96e83d613458734384f40aac78a4

# appsync: CreateGraphqlApi publishes GraphqlApi uris on an authority the emulator does not serve

> _Note: this issue was identified against the code base at commit `b3139024f74e96e83d613458734384f40aac78a4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateGraphqlApi

## Description
One root cause, grounded in the wire replay of this corpus.

=== Cause 1 of 1: the GraphqlApi projection announces uris.GRAPHQL / uris.REALTIME on an authority (scheme + port) the emulator is not reached on ===

AWS: Smithy: CreateGraphqlApi (POST /v1/apis, success code 200) returns GraphqlApi; its member `uris` is a MapOfStringToString documented simply as "The URIs.", keyed GRAPHQL and REALTIME. On AWS those two entries are the only published address of the API's data plane: a client reads uris.GRAPHQL and POSTs its GraphQL document there, and opens the realtime WebSocket against uris.REALTIME. The requirement is structural, not textual — the authority announced in those URIs must be an authority the serving endpoint actually answers on, with a scheme it actually speaks. Recorded behavior only for the concrete value: the fixture asserts uris.GRAPHQL and uris.REALTIME equal the endpoint the harness is bound to for this emulator ('{{uris_graphql}}' / '{{uris_realtime}}' are harness-bound endpoint variables, i.e. the emulator's own reachable addresses), precisely because host and port vary per environment and are never themselves the requirement.

Emulator: CreateGraphqlApi returns HTTP 200 (status matches) but projects uris.GRAPHQL = 'https://127.0.0.1:<port-A>/graphql' and uris.REALTIME = 'wss://127.0.0.1:<port-B>/graphql', with port-A and port-B two freshly made-up, mutually different ports — neither of them the data listener the replay actually reached the emulator on (the health probe reports a single data listener, and the replay's own requests were served there) — and with TLS schemes (https / wss) on a listener that serves plaintext. In the replayed run the values were 'https://127.0.0.1:46181/graphql' and 'wss://127.0.0.1:36015/graphql' against a data listener on :32849; those numbers are per-run values illustrating the fault, not the requirement. So the emulator announces an address other than the one it is reached on.

Why: a client that does exactly what AWS documents — create the API, read graphqlApi.uris.GRAPHQL, POST a GraphQL document to it, and open uris.REALTIME for subscriptions — is directed at an authority that refuses the connection (wrong port) and at TLS the emulator does not terminate (wrong scheme). The emulator therefore appears to have no GraphQL data plane at all: resolver execution, pipeline/function behavior, API-key enforcement on the data plane and subscriptions are unreachable for anyone who discovers the endpoint the documented way instead of hardcoding it. The same projection is read back by GetGraphqlApi / ListGraphqlApis / UpdateGraphqlApi, so the bad address is persistent, not a one-off of the create response.

Fix: the GraphqlApi projection that builds `uris` (and the matching `dns`) shared by the CreateGraphqlApi, UpdateGraphqlApi, GetGraphqlApi and ListGraphqlApis handlers — derive scheme, host and port from the listener the request arrived on (or from the per-resource data-plane listener the emulator genuinely serves the GraphQL path on) instead of synthesising independent ports and TLS schemes. NOTE: open issue 20261111T065707Z-appsync-3-net-new-causes-graphqlapi-uris-dns.md (Cause 1) and the issue it cites, 20261110T215409Z-appsync-10-net-new-causes-graphql-realtime-endpoints.md, describe this same published-URI family as observed by the BEHAVIORAL suite (there the host was a real-AWS *.appsync-api.<region>.amazonaws.com name). The replay did not mark this wire step as owned by either, so it is filed here; the same corrected projection may close all of them.

Traces: appsync-datasource-function-resolver-pipeline#task#1 (representative) and appsync-source-api-association-auto-merge-reconfigure#setup#2 — the two members of this cluster, both CreateGraphqlApi, both 200-vs-200 with only the uris entries diverging.

## Evidence
Fixture appsync-datasource-function-resolver-pipeline, step task#1, CreateGraphqlApi, expected HTTP 200 / actual HTTP 200 (status and all other response members match):

  $.graphqlApi.uris.GRAPHQL: value_mismatch — expected '{{uris_graphql}}' (the emulator endpoint the harness is bound to, i.e. the authority the emulator is reached on), got 'https://127.0.0.1:46181/graphql'
  $.graphqlApi.uris.REALTIME: value_mismatch — expected '{{uris_realtime}}', got 'wss://127.0.0.1:36015/graphql'

Emulator reachability as reported by the same replay: "/__admin/health answered 200 and the :32849 data listener accepts" — i.e. the two announced ports (46181, 36015) are not the port the replay reached the emulator on, and the announced schemes are https/wss where the listener serves plaintext HTTP. The specific host, port numbers and the generated api id in this run are per-run values; the requirement being violated is that the announced authority/scheme must be one the emulator answers on.

Second cluster member with the identical divergence: appsync-source-api-association-auto-merge-reconfigure#setup#2.

## Steps to Reproduce
1. Boot the emulator and note the host:port its data listener is reached on (the replay used the single data listener reported by /__admin/health).
2. POST /v1/apis (appsync CreateGraphqlApi) with a name and authenticationType=API_KEY, as fixture appsync-datasource-function-resolver-pipeline step task#1 does.
3. Inspect graphqlApi.uris in the 200 response: uris.GRAPHQL is 'https://127.0.0.1:<made-up port>/graphql' and uris.REALTIME is 'wss://127.0.0.1:<different made-up port>/graphql', neither matching the authority the request was just served on, and both using TLS schemes.
4. Do what a client does on AWS: POST {"query":"{ __typename }"} to uris.GRAPHQL (and open uris.REALTIME). The connection does not reach the emulator.
5. GetGraphqlApi / ListGraphqlApis on the same api id return the same unreachable uris, confirming the projection rather than the create response is at fault. The same divergence reproduces in fixture appsync-source-api-association-auto-merge-reconfigure step setup#2.
