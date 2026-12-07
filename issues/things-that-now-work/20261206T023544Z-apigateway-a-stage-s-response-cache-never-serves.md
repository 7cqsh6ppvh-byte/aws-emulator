Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: apigateway.flush-caches-bypass-ttl
Issue-Shape-Id: com.amazonaws.apigateway#BackplaneControlService
Issue-Key: apigateway.flush-caches-bypass-ttl|_poll_for_stable_id#30|AssertionError|raise AssertionError(
Issue-Commit: 09186d3293151cd634f4407b201881fa6ccfef8e

# apigateway: a stage's response cache never serves a repeated GET from cache, so the FlushStageCache-within-a-live-TTL contract reaches no verdict

> _Note: this issue was identified against the code base at commit `09186d3293151cd634f4407b201881fa6ccfef8e`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
FlushStageCache

## Description
Cause 1 of 1: a REGIONAL REST stage created with cacheClusterEnabled=true / cacheClusterSize=0.5 and per-method caching turned on never serves a repeated GET from its response cache, so neither the cache hit nor FlushStageCache's invalidation of a still-live entry can be observed.

AWS: Smithy (apigateway backplanecontrolservice) models FlushStageCache as DELETE /restapis/{restApiId}/stages/{stageName}/cache/data with http code 202 and an empty output, FlushStageAuthorizersCache as DELETE /restapis/{restApiId}/stages/{stageName}/cache/authorizers with http code 202, and Stage carries cacheClusterEnabled, cacheClusterSize, cacheClusterStatus and methodSettings (per-method cachingEnabled / cacheTtlInSeconds, patchable through UpdateStage at /<resource-path>/<METHOD>/caching/enabled and /caching/ttlInSeconds). The cache semantics themselves are recorded behavior only: once GetStage reports cacheClusterStatus AVAILABLE and methodSettings for the method report cachingEnabled=true with the configured cacheTtlInSeconds, repeated GETs of that stage path are answered from the cache with one identical response for the whole TTL window (the integration is NOT reached again, so an integration-minted value such as $context.requestId stays constant across consecutive requests); FlushStageCache is accepted 202 immediately and, asynchronously but well inside the entry's TTL, invalidates the entry so the next request reaches the integration and the cache settles on a NEW response; FlushStageAuthorizersCache is a separate cache, accepted 202 back-to-back with no cooldown and leaving cacheClusterStatus AVAILABLE.

Emulator: the data-plane leg produces no cached response at all. The positive control — polling GET <stage-url>/items for a run of 5 consecutive responses carrying one id — fails with `AssertionError: the cache never settled on one response for 5 consecutive GETs within 1s; last ids ['<one id>']`. Only a single GET was issued because the poll's bound had collapsed to the 1 s floor: every leg before it (creating/deploying the MOCK backend API and stage, the first data-plane GET of that backend, waiting for the front stage's cacheClusterStatus to reach AVAILABLE, and the UpdateStage that turns per-method caching on) had already consumed the check's entire wall-clock budget. Consequently FlushStageCache's 202, its invalidation inside the live TTL, the post-flush return to AVAILABLE, and FlushStageAuthorizersCache's independence from the response cache cluster are never exercised. Hypothesis: a freshly created deployment/stage is only servable after a long settle on the execute-api path (the backend's first GET is given a 120 s retry budget) and/or per-method response caching is simply not implemented in the execute-api path, so repeated responses can never settle on one id.

Why: a client that enables stage response caching gets no caching — every request is billed to and served by the integration, cached-vs-fresh behaviour and TTL semantics cannot be exercised, and FlushStageCache appears to do nothing because there is nothing to flush. Anything verifying cache invalidation (deploy-then-flush workflows, cache-key/TTL tuning) cannot be tested against the emulator at all.

Fix: the execute-api data plane's stage response cache — the per-method cachingEnabled/cacheTtlInSeconds lookup-and-store on the stage's invoke path — together with the FlushStageCache and FlushStageAuthorizersCache handlers that must invalidate it (and keep cacheClusterStatus AVAILABLE across an authorizer-cache flush); plus whatever makes a just-created deployment/stage slow to answer on the invoke path, since that is what consumes the check's budget before the caching legs run.

Traces: apigateway.flush-caches-bypass-ttl

## Evidence
Failing check apigateway.flush-caches-bypass-ttl [mismatch]:
  File "check_apigateway_flush_caches_bypass_ttl.py", line 117, in run
    cached_id, cached_since = _poll_for_stable_id(...)
  File "check_apigateway_flush_caches_bypass_ttl.py", line 246, in _poll_for_stable_id
    raise AssertionError(
  AssertionError: the cache never settled on one response for 5 consecutive GETs within 1s; last ids ['e68b114b-a3e4-49c9-acf0-2be242080b98']

Expected (AWS): with caching enabled on ~1items/GET at a 300 s TTL, 5 consecutive GETs return the same $context.requestId (served from cache), then FlushStageCache (202) makes a later run settle on a different id while the flushed entry's 300 s TTL is still live, and cacheClusterStatus stays/returns AVAILABLE; FlushStageAuthorizersCache answers 202 twice back-to-back without disturbing it.
Actual (emulator): only one GET could be made before the check's budget was exhausted by the preceding legs, and no run of identical responses was ever observed — the single id shown is the per-run value that filled the message, not a requirement.

## Steps to Reproduce
1. CreateRestApi (REGIONAL), add resource /count with a MOCK GET integration whose integration response template is {"reqId": "$context.requestId"}; CreateDeployment + CreateStage 'b'.
2. CreateRestApi (REGIONAL), add resource /items with an HTTP_PROXY GET integration pointed at the stage-b /count URL; CreateDeployment and CreateStage 'prod' with cacheClusterEnabled=true, cacheClusterSize='0.5'.
3. Poll GetStage until cacheClusterStatus is AVAILABLE.
4. UpdateStage with patchOperations replace /~1items/GET/caching/enabled=true and /~1items/GET/caching/ttlInSeconds=300; confirm GetStage reports cachingEnabled=true and cacheTtlInSeconds=300 for key '~1items/GET'.
5. GET <prod-stage-url>/items repeatedly: AWS returns the same reqId for consecutive requests (cache hit). The emulator never settles on one id (and the preceding legs consume the whole check budget, leaving the poll a 1 s bound).
6. Call FlushStageCache (expect 202), then GET again: AWS settles on a NEW reqId while the 300 s TTL is still live. Then call FlushStageAuthorizersCache twice (expect 202 each) and re-read cacheClusterStatus (expect AVAILABLE).
