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
Issue-Commit: 7880c70584ef7e8544f1acdfb6a18c356195cbc0

# DescribeServerlessCaches publishes emulator-allocated ports on the serverless cache Endpoint and ReaderEndpoint

> _Note: this issue was identified against the code base at commit `7880c70584ef7e8544f1acdfb6a18c356195cbc0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeServerlessCaches

## Description
THIS ISSUE CARRIES 1 CAUSE (Cause 1 of 1). The step answers HTTP 200 on both sides, so no HTTP status, no error code and no error message is involved - the divergence is wholly in the 200 body.

Cause 1 of 1 - DescribeServerlessCaches reports, for a serverless cache, the port the emulator happened to allocate for its local listener instead of the engine port the service publishes for that endpoint. Fixture elasticache-serverless-cache-iam-user-endpoint-discovery, step task#11.
AWS: Smithy (services/service-com-amazonaws-elasticache-amazonelasticachev9/smithy-model/com-amazonaws-elasticache-amazonelasticachev9.json) com.amazonaws.elasticache#DescribeServerlessCaches -> input {ServerlessCacheName, MaxResults, NextToken}, output DescribeServerlessCachesResponse{NextToken, ServerlessCaches: ServerlessCacheList}, paginated{NextToken/NextToken/ServerlessCaches/MaxResults}; errors InvalidParameterCombinationException (400, awsQueryError InvalidParameterCombination), InvalidParameterValueException (400, InvalidParameterValue), ServerlessCacheNotFoundFault (404, ServerlessCacheNotFoundFault) - none is reached, both sides answer 200. ServerlessCache{..., Endpoint: Endpoint, ReaderEndpoint: Endpoint, ...}; Endpoint{Address 'The DNS hostname of the cache node', Port: Integer 'The port number that the cache engine is listening on'} with the shape doc 'Represents the information required for client programs to connect to a cache node. This value is read-only.' The model constrains the member to an integer but not its value, so the value is 'recorded behavior only': the recording shows a serverless cache published with Endpoint.Port 6379 and ReaderEndpoint.Port 6380. Stated as a general requirement, the Port a read publishes is the engine port the cache actually serves on - for a serverless cache that is the service's fixed pair, the write endpoint on 6379 and the reader endpoint on 6380 - and it is the same value for every serverless cache in every run, not a per-process value. Only Endpoint.Address varies per account/region.
Emulator: it answers 200 with ports drawn from its own local listener allocation - Endpoint.Port '33489' where the recording has '6379', and ReaderEndpoint.Port '40355' where the recording has '6380'. The two members do not even share a base/base+1 relation, so they are two independent dynamic allocations rather than the service's published pair.
Why: a client that discovers a serverless cache and then connects reads Endpoint/ReaderEndpoint straight into its cache client configuration. Against the emulator the published port is whatever the host handed out on this boot, so a configuration captured from one run (or compared against the documented 6379/6380 the client hard-codes as a fallback) does not match the next run, a reader/writer split keyed on 6379 vs 6380 cannot be expressed, and any assertion or template that pins the serverless port fails for a reason unrelated to the client.
Fix: the endpoint projection in the DescribeServerlessCaches read path (and the serverless-cache state that records the published endpoint) must publish the engine's logical port pair rather than the dynamically bound local listener port; the local port the emulator listens on belongs in its own address mapping, not in the Port member it serves.
Traces: elasticache-serverless-cache-iam-user-endpoint-discovery#task#11.

NOT already filed. The replay reports this cluster with stub_path '' and owned_by [], so no open issue carries its replay key. Named for context: open issue 20261206T153042Z-elasticache-endpoint-reads-publish-an-emulator-allocated-port.md owns the SAME shared fault on DescribeReplicationGroups and DescribeCacheClusters (the replay marks those clusters owned_by it) but not this serverless-cache read, whose keys are $...ServerlessCaches.member.Endpoint.Port and $...ServerlessCaches.member.ReaderEndpoint.Port; a fix gated on that issue would never re-replay this step.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout: emulator_up true (detail '/__admin/health answered 200 and the :41589 data listener accepts'), bootstrap_signal false, 35 fixtures replayed, 333 steps total, 301 passed, 32 mismatched, 0 errored, 0 blocked, 17 divergence clusters, score_pct 90.4.

Cluster: service 'elasticache', operation DescribeServerlessCaches, fixture elasticache-serverless-cache-iam-user-endpoint-discovery, step task#11, verdict 'mismatch', expected_status 200 / actual_status 200 (body-only), affected_count 1, stub_path '', owned_by []. Reported field diffs:
- $.DescribeServerlessCachesResponse.DescribeServerlessCachesResult.ServerlessCaches.member.Endpoint.Port: value_mismatch (expected '6379', got '33489')
- $.DescribeServerlessCachesResponse.DescribeServerlessCachesResult.ServerlessCaches.member.ReaderEndpoint.Port: value_mismatch (expected '6380', got '40355')
divergence_key: service=elasticache|DescribeServerlessCaches|status=200->200|keys=$...ServerlessCaches.member.Endpoint.Port,$...ServerlessCaches.member.ReaderEndpoint.Port.

The expected values 6379 and 6380 are the service's published serverless-cache port pair and are stable across runs; the emulator's 33489 and 40355 are host-allocated listener ports and differ per boot - that instability is the defect, not the particular numbers.

Model evidence (smithy_query, model_path services/service-com-amazonaws-elasticache-amazonelasticachev9/smithy-model/com-amazonaws-elasticache-amazonelasticachev9.json): DescribeServerlessCaches -> DescribeServerlessCachesResponse{NextToken, ServerlessCaches: ServerlessCacheList}; errors InvalidParameterCombinationException (400 / InvalidParameterCombination), InvalidParameterValueException (400 / InvalidParameterValue), ServerlessCacheNotFoundFault (404 / ServerlessCacheNotFoundFault) - none reached. ServerlessCache declares Endpoint and ReaderEndpoint, both targeting Endpoint{Address: String 'The DNS hostname of the cache node', Port: Integer 'The port number that the cache engine is listening on'}; the Endpoint shape doc reads 'Represents the information required for client programs to connect to a cache node. This value is read-only.' The model does not pin the numeric value, hence 'recorded behavior only' for 6379/6380.

## Steps to Reproduce
1. git clone the project repository and build/boot the emulator from that checkout.
2. Replay the wire corpus (trace set simparity-wire-aws-v1) against it.
3. Replay fixture elasticache-serverless-cache-iam-user-endpoint-discovery through step task#11 (create a serverless cache with a user group, then DescribeServerlessCaches for endpoint discovery) and inspect the 200 body.
4. Read ServerlessCaches.member.Endpoint.Port and ServerlessCaches.member.ReaderEndpoint.Port: the recording publishes 6379 and 6380, while the emulator publishes two host-allocated listener ports (33489 and 40355 in this run).
5. Reboot the emulator and replay the same step: the two ports change again, confirming they are per-boot allocations rather than the service's published serverless port pair.
6. The step answers HTTP 200 in both the recording and the emulator; the divergence is entirely in the body.
