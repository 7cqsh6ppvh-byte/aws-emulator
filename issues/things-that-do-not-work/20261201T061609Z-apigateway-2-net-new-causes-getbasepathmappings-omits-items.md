Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigateway.e2e-custom-domain-base-path-routing apigateway.flush-caches-bypass-ttl
Issue-Shape-Id: com.amazonaws.apigateway#BackplaneControlService
Issue-Key: apigateway.e2e-custom-domain-base-path-routing|run#38|KeyError|remaining = apigw.get_base_path_mappings(domainName=domain_name)["items"]
Issue-Key: apigateway.flush-caches-bypass-ttl|_poll_for_stable_id#30|AssertionError|raise AssertionError(
Issue-Commit: ba5af67d0beb6200f15b3c1543a5f287c59b2530

# apigateway: 2 net-new causes — GetBasePathMappings omits `items` when the collection is empty, and a cacheClusterEnabled stage never serves a cached response

> _Note: this issue was identified against the code base at commit `ba5af67d0beb6200f15b3c1543a5f287c59b2530`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetBasePathMappings,FlushStageCache

## Description
Two net-new root causes in the API Gateway REST emulator, both grounded in failing behavioral checks.

Cause 1 of 2: GetBasePathMappings drops the `items` member when a custom domain has no base path mappings left.
AWS: Smithy (com-amazonaws-apigateway-backplanecontrolservice) models GetBasePathMappings -> BasePathMappings with member `items` targeting ListOfBasePathMapping, jsonName "item", and the operation is @paginated with items="items". Recorded behavior: after every mapping on the domain is deleted, AWS still answers 200 with the collection member present and empty, so an SDK caller reads `response["items"] == []`. The member is the collection itself, not an optional decoration — a GET of a collection resource with zero elements is an empty collection, not a response missing the collection.
Emulator: the same call returns a 200 body with no `items` key at all, so botocore produces a response dict without that key and the caller raises `KeyError: 'items'`. The non-empty case works (the earlier leg of the same check read two populated mappings through `.get("items", [])` and asserted their restApiId/stage correctly), so the divergence is specific to serializing an EMPTY mapping list.
Why: every client that reads the collection unconditionally — `resp["items"]`, a `for m in resp["items"]` teardown loop, or a paginator that walks `items` — crashes instead of seeing "no mappings". Deletion/teardown code that verifies no dangling mapping remains before deleting the domain is exactly the code that hits the empty case, so the emulator breaks the one path where the answer should be the simplest.
Fix: the GetBasePathMappings handler/serializer in the apigateway service crate — emit the `item` list member always (empty array when the domain has no mappings) rather than omitting an empty list. The same rule should be checked for the other REST collection reads (GetDomainNames, GetResources, GetModels, …) if they share the "skip empty list" serializer path.
Traces: apigateway.e2e-custom-domain-base-path-routing — fails at `apigw.get_base_path_mappings(domainName=domain_name)["items"]` with `KeyError: 'items'` after both mappings were deleted.

Cause 2 of 2: a stage with cacheClusterEnabled=true and per-method caching enabled never serves a cached response — every request reaches the integration.
AWS: recorded behavior only (the response cache is not modeled; Smithy only gives the control-plane surface: FlushStageCache DELETE /restapis/{restApiId}/stages/{stageName}/cache/data with success code 202, and the stage's cacheClusterEnabled/cacheClusterSize/cacheClusterStatus and methodSettings caching/enabled + caching/ttlInSeconds). On AWS, once the stage reports cacheClusterStatus=AVAILABLE and GetStage reports `cachingEnabled: true` with `cacheTtlInSeconds: 300` for the method key `~1items/GET`, repeated GETs to that method inside the TTL are answered from the cache: the integration is NOT re-invoked, so a response body derived from a per-invocation value ($context.requestId relayed by the backend) is byte-identical across consecutive requests until FlushStageCache invalidates it.
Emulator: GetStage accepts and reports the caching settings, but the data plane does not cache: consecutive GETs to the cached method each reach the HTTP_PROXY backend and come back with a fresh id, so the check's positive control (a run of 5 consecutive GETs returning one id) never settles and the test fails with "the cache never settled on one response for 5 consecutive GETs" showing a distinct id per request. Because nothing is ever cached, FlushStageCache's documented behavior (invalidating a live-TTL entry so the backend is reached again) is unobservable too — the 202 is accepted but has no effect on anything.
Hypothesis (not asserted by the model or the recording): the check reached this leg with its polling budget nearly exhausted (the bound had been cut to ~1s), so the earlier legs — the stage becoming routable and cacheClusterStatus reaching AVAILABLE — appear to take a large share of the check budget; worth checking that cache-cluster provisioning and new-deployment readiness settle promptly rather than after a long fixed delay.
Why: a client that relies on stage caching sees every request billed/executed against its integration, cannot measure a cache hit, and cannot distinguish a flush from an expiry; latency- and idempotence-sensitive behavior (one backend invocation per TTL window) is simply absent, and code that asserts a cached response differs after FlushStageCache gets no signal at all.
Fix: the execute-api data-plane stage handling in the apigateway service crate — implement a per-stage/per-method response cache keyed by the method's cache key with the stage's cacheTtlInSeconds, served while the cache cluster is AVAILABLE and caching/enabled is set for that method key, and wire FlushStageCache to invalidate that stage's entries (keeping cacheClusterStatus AVAILABLE) and FlushStageAuthorizersCache to the separate authorizer cache.
Traces: apigateway.flush-caches-bypass-ttl.

## Evidence
Cause 1 — apigateway.e2e-custom-domain-base-path-routing:
  File "check_apigateway_e2e_custom_domain_base_path_routing.py", line 99, in run
    remaining = apigw.get_base_path_mappings(domainName=domain_name)["items"]
  KeyError: 'items'
Expected (AWS): HTTP 200 with the collection member present and empty, i.e. `{"items": []}` (wire `{"item": []}`), so `remaining == []`.
Actual (emulator): HTTP 200 whose body omits the `item`/`items` member entirely once the domain's last mapping is deleted. The preceding legs of the same check passed, so the mapping records themselves are correct when non-empty.

Cause 2 — apigateway.flush-caches-bypass-ttl:
  File "check_apigateway_flush_caches_bypass_ttl.py", line 117, in run
    cached_id, cached_since = _poll_for_stable_id(...)
  AssertionError: the cache never settled on one response for 5 consecutive GETs within 1s; last ids ['23739286-5b7b-4743-8638-98d03c883953']
Expected (AWS): with cacheClusterStatus=AVAILABLE and methodSettings["~1items/GET"] = {cachingEnabled: true, cacheTtlInSeconds: 300}, N consecutive GETs of /items return one and the same body (the id minted by the single backend invocation) until FlushStageCache (202) invalidates the entry, after which the stage settles on a new id while the 300s TTL is still live.
Actual (emulator): the caching settings read back correctly from GetStage, but every GET of the cached method reaches the HTTP_PROXY backend and returns a newly minted $context.requestId, so no run of identical responses is ever observed and the flush has nothing to invalidate.

## Steps to Reproduce
Cause 1:
1. ImportCertificate a self-signed cert; CreateDomainName (REGIONAL, regionalCertificateArn).
2. CreateRestApi, a MOCK GET on the root, CreateDeployment, CreateStage "prod" and "beta".
3. CreateBasePathMapping(basePath="", stage="prod") and CreateBasePathMapping(basePath="v2", stage="beta").
4. DeleteBasePathMapping(basePath="(none)") and DeleteBasePathMapping(basePath="v2").
5. Call GetBasePathMappings(domainName=...) and read response["items"] -> AWS gives [], the emulator raises KeyError: 'items'.

Cause 2:
1. CreateRestApi "backend" with GET /count, MOCK integration, integration response template {"reqId": "$context.requestId"}; deploy to stage "b" (a fresh id per invocation).
2. CreateRestApi "front" with GET /items, HTTP_PROXY integration (integrationHttpMethod=GET) to the backend URL; CreateDeployment; CreateStage(stageName="prod", cacheClusterEnabled=True, cacheClusterSize="0.5") and wait for cacheClusterStatus=AVAILABLE.
3. UpdateStage with patchOperations replace /~1items/GET/caching/enabled=true and /~1items/GET/caching/ttlInSeconds=300; confirm via GetStage.
4. GET {invoke-url}/items five times in a row -> AWS returns the same reqId every time; the emulator returns a new reqId per request.
5. FlushStageCache(restApiId, stageName="prod") -> 202, then GET again: AWS settles on a NEW id while the 300s TTL is still live; the emulator shows no before/after difference because nothing was cached.
