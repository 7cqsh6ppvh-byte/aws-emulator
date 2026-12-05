Issue-Source: trace-sweep-divergence
Issue-Trace: elasticache-serverless-cache-iam-user-endpoint-discovery
Issue-Step: task#11
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: elasticache-serverless-cache-iam-user-endpoint-discovery
Issue-Shape-Id: com.amazonaws.elasticache#AmazonElastiCacheV9
Issue-Key: elasticache|DescribeServerlessCaches|2xx->2xx|$.DescribeServerlessCachesResponse.DescribeServerlessCachesResult.ServerlessCaches.member.Endpoint.Port
Issue-Key: elasticache|DescribeServerlessCaches|2xx->2xx|$.DescribeServerlessCachesResponse.DescribeServerlessCachesResult.ServerlessCaches.member.ReaderEndpoint.Port
Issue-Commit: 018e003d652017986d0cb289c60a0ab4e5ad2628

# ElastiCache serverless cache endpoints publish per-run listener ports instead of the engine's serverless port pair (REOPENS)

> _Note: this issue was identified against the code base at commit `018e003d652017986d0cb289c60a0ab4e5ad2628`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeServerlessCaches

## Description
One cause, one fault: the serverless-cache endpoint projection publishes whatever ephemeral port the emulator's own data listener was bound to for this run as ServerlessCache.Endpoint.Port and ServerlessCache.ReaderEndpoint.Port, instead of the fixed port pair an ElastiCache serverless cache always serves. This was previously filed and resolved as 20261123T180239Z-elasticache-serverless-cache-publishes-per-run-listener-ports.md (now in the resolved folder, so it does not cover this failure); the divergence is back, with different random ports, so this is a REOPEN of the same fault. Replay reports stub_path empty and owned_by empty for this cluster, so no open issue carries its replay key.

Cause 1 of 1: DescribeServerlessCaches reports non-standard Endpoint.Port and ReaderEndpoint.Port for an available serverless cache.
AWS: Smithy com.amazonaws.elasticache#ServerlessCache models Endpoint and ReaderEndpoint, both com.amazonaws.elasticache#Endpoint {Address: String "The DNS hostname of the cache node.", Port: Integer "The port number that the cache engine is listening on."}; Endpoint is documented as "the information required for client programs to connect to a cache node. This value is read-only." The model itself states no port value, so for the value the basis is recorded behavior only: the recording for an available Valkey/Redis OSS serverless cache carries Endpoint.Port = 6379 (the engine's primary/write port) and ReaderEndpoint.Port = 6380 (its companion read port). Those two numbers are a property of serverless ElastiCache and of the engine, not of the account, the run or the cache's name: they are stable across boots, and the reader port is exactly the primary port + 1. Only the two Address values are per-environment. Status on both sides is 200; no error code or message is involved.
Emulator: both published ports are the emulator's own per-run listener ports — unrelated ephemeral high ports, one per endpoint, with no fixed value and no 6379/6380 relationship between them. Replay detail: $...ServerlessCaches.member.Endpoint.Port value_mismatch (expected '6379', got '33975') and $...ServerlessCaches.member.ReaderEndpoint.Port value_mismatch (expected '6380', got '34935'). The concrete numbers 33975/34935 are this run's listener ports and are not themselves the requirement; the requirement is the engine's fixed pair, stable across boots, reader = primary + 1. Everything else in the response matched, including both endpoint Addresses.
Why: a client that performs endpoint discovery — reads ServerlessCache.Endpoint/ReaderEndpoint from the API and hands address:port to a Valkey/Redis client, or asserts the cache answers on the standard cache port — gets a port that is not the engine's and that changes on every boot, so configuration captured from one run is wrong on the next. Because the primary and reader ports are independent random values, the write/read split can no longer be recognised by the 6379/6380 convention either: a client that derives the reader endpoint from the primary one, or validates that the pair differs only in port, computes an endpoint that does not exist.
Fix: the serverless-cache endpoint derivation and projection in the elasticache crate — the serverless-cache state should hold the engine's serverless port pair (6379 primary / 6380 reader for Valkey and Redis OSS) and the ServerlessCache projection shared by CreateServerlessCache / DescribeServerlessCaches / ModifyServerlessCache should serialize those, not the port of whatever listener the emulator bound this run. If a dialable local port is still required for the data plane, it belongs behind the Address, not in the published Port.
Traces: elasticache-serverless-cache-iam-user-endpoint-discovery#task#11.

## Evidence
Replay of trace set simparity-wire-aws-v1 (emulator_up true, /__admin/health answered 200 and the data listener accepts; fixtures_replayed 35, steps_total 333, steps_passed 296, steps_mismatched 37, divergence_count 22, score_pct 88.9).

Cluster: service=elasticache, operation=DescribeServerlessCaches, verdict=mismatch, expected_status=200, actual_status=200, stub_path empty, owned_by empty, affected_count=1 (affected: elasticache-serverless-cache-iam-user-endpoint-discovery#task#11).
fixture_id=elasticache-serverless-cache-iam-user-endpoint-discovery, step_key=task#11.

Detail as reported:
  $.DescribeServerlessCachesResponse.DescribeServerlessCachesResult.ServerlessCaches.member.Endpoint.Port: value_mismatch (expected '6379', got '33975')
  $.DescribeServerlessCachesResponse.DescribeServerlessCachesResult.ServerlessCaches.member.ReaderEndpoint.Port: value_mismatch (expected '6380', got '34935')

Expected vs actual, stated as the requirement: Endpoint.Port MUST be the engine's serverless primary port (6379 for Valkey/Redis OSS) and ReaderEndpoint.Port MUST be its reader port (6380), stable across boots and with reader = primary + 1. The emulator serves two unrelated ephemeral listener ports whose values change on every boot.

## Steps to Reproduce
1. Clone the repo and boot the emulator, then replay the bound wire corpus (replay_wire_corpus).
2. Fixture elasticache-serverless-cache-iam-user-endpoint-discovery: create an IAM-authenticated user and user group plus a serverless cache, wait for the cache to reach Status AVAILABLE, then at step task#11 call DescribeServerlessCaches for that cache.
3. Read ServerlessCaches.member.Endpoint.Port and ServerlessCaches.member.ReaderEndpoint.Port from the 200 response and compare with the recording: AWS returns 6379 and 6380; the emulator returns two unrelated ephemeral high ports (this run: 33975 and 34935).
4. Restart the emulator and repeat step 3: both values change again, confirming they are per-run listener ports rather than the engine's serverless ports.
