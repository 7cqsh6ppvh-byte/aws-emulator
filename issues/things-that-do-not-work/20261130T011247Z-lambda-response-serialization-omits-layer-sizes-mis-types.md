Issue-Source: trace-sweep-divergence
Issue-Trace: lambda-layer-delete-and-notfound-errors
Issue-Step: setup#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: lambda-layer-delete-and-notfound-errors lambda-layer-error-paths lambda-layer-filter-by-runtime-and-architecture lambda-layer-lifecycle-and-permissions lambda-layer-multi-version-lifecycle lambda-layer-multiple-versions lambda-layer-not-found-and-idempotent-delete lambda-layer-permission-account-grant lambda-layer-permission-error-paths lambda-layer-permission-lifecycle lambda-layer-permission-name-length-bound lambda-layer-permission-organization-grant lambda-layer-permission-public-and-org lambda-layer-permission-revision-precondition lambda-layer-publish-and-inspect lambda-layer-publish-and-permissions lambda-layer-publish-multi-version-lifecycle lambda-layer-runtime-architecture-filter lambda-layer-version-permission-lifecycle lambda-layer-version-permission-policy lambda-layer-version-permission-sharing lambda-list-layers-filter-by-runtime-and-arch lambda-lls-s3-published-layer-reference-walk lambda-lls-s3-source-publish-mistakes-then-valid-publish lambda-x2x-xlsx-layer-attach-mistakes-and-size-ceiling lambda-lls-layer-reference-forms-name-arn-and-version-arn lambda-lls-version-number-mistakes-then-list-first update-event-invoke-config-event-age-range-edges update-event-invoke-config-retry-attempts-range-edges lambda-function-url-config-lifecycle lambda-update-function-configuration-durable-execution-timeout-bounds
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda|PublishLayerVersion|2xx->2xx|$.Content.UncompressedCodeSize
Issue-Key: lambda|GetLayerVersion|2xx->2xx|$.Content.UncompressedCodeSize
Issue-Key: lambda|GetLayerVersionByArn|2xx->2xx|$.Content.UncompressedCodeSize
Issue-Key: lambda|CreateFunction|2xx->2xx|$.Layers[*].UncompressedCodeSize
Issue-Key: lambda|GetFunctionConfiguration|2xx->2xx|$.Layers[*].UncompressedCodeSize
Issue-Key: lambda|UpdateFunctionEventInvokeConfig|2xx->2xx|$.LastModified
Issue-Key: lambda|GetFunctionEventInvokeConfig|2xx->2xx|$.LastModified
Issue-Key: lambda|PutFunctionEventInvokeConfig|2xx->2xx|$.LastModified
Issue-Key: lambda|CreateFunctionUrlConfig|2xx->2xx|$.FunctionUrl
Issue-Key: lambda|DeleteFunction|2xx->2xx|status
Issue-Commit: d01638e93c68be10dc3ec1f04b29d7dbf3b6a10b

# lambda response serialization omits layer sizes, mis-types timestamps and uses wrong success statuses (10 causes)

> _Note: this issue was identified against the code base at commit `d01638e93c68be10dc3ec1f04b29d7dbf3b6a10b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
PublishLayerVersion

## Description
Ten clusters are pure response-serialization divergences on otherwise successful calls: a member AWS always emits is omitted, a timestamp is emitted in a form that fails the fixture's shape assertion, a URL is minted in a form that is not AWS's, and one delete returns the wrong 2xx status. None of them involve a request the emulator should have refused; the state is right and the wire representation is wrong. This is the single largest group by step count -- the UncompressedCodeSize omission alone covers 49 replayed steps.

Cause 1 of 10: PublishLayerVersion omits Content.UncompressedCodeSize.
AWS: recorded behavior only -- the Smithy LayerVersionContentOutput shape carries Location, CodeSha256, CodeSize, SigningProfileVersionArn, SigningJobArn and ResolvedS3Object, but AWS's live PublishLayerVersion response also carries Content.UncompressedCodeSize (the recordings expect 0 for these zip payloads).
Emulator: the member is absent from the response.
Why: a client that reads the uncompressed size to check it against the 250 MB unzipped layer budget has no value to read, so that check cannot be made.
Fix: the PublishLayerVersion serializer and the layer state record -- compute and emit Content.UncompressedCodeSize.
Traces: lambda-layer-delete-and-notfound-errors#setup#1 and 31 other steps in the cluster (lambda-layer-error-paths, lambda-layer-filter-by-runtime-and-architecture, lambda-layer-lifecycle-and-permissions, lambda-layer-multi-version-lifecycle, lambda-layer-multiple-versions, lambda-layer-not-found-and-idempotent-delete, lambda-layer-permission-* , lambda-layer-publish-*, lambda-layer-runtime-architecture-filter, lambda-layer-version-permission-*).

Cause 2 of 10: GetLayerVersion omits Content.UncompressedCodeSize.
AWS / Emulator / Why: as cause 1, on the read path.
Fix: the GetLayerVersion serializer.
Traces: lambda-layer-lifecycle-and-permissions#task#2 and 10 other steps in the cluster.

Cause 3 of 10: GetLayerVersionByArn omits Content.UncompressedCodeSize.
AWS / Emulator / Why: as cause 1, on the by-ARN read path.
Fix: the GetLayerVersionByArn serializer.
Traces: lambda-layer-lifecycle-and-permissions#task#3 and 5 other steps in the cluster.

Cause 4 of 10: CreateFunction omits Layers[].UncompressedCodeSize.
AWS: recorded behavior only -- the Smithy Layer shape carries Arn, CodeSize, SigningProfileVersionArn, SigningJobArn, and AWS's live response additionally carries UncompressedCodeSize per attached layer (recorded value 157286422 for the layer under test).
Emulator: the member is absent from each Layers entry.
Why: a client cannot compute the function's total unzipped size from its attached layers, which is exactly what the 250 MB ceiling is measured against.
Fix: the function-configuration serializer's Layers projection.
Traces: lambda-x2x-xlsx-layer-attach-mistakes-and-size-ceiling#task#8.

Cause 5 of 10: GetFunctionConfiguration omits Layers[].UncompressedCodeSize.
AWS / Emulator / Why: as cause 4, on the read path.
Fix: the same Layers projection, on the GetFunctionConfiguration path.
Traces: lambda-x2x-xlsx-layer-attach-mistakes-and-size-ceiling#task#9.

Cause 6 of 10: UpdateFunctionEventInvokeConfig's LastModified fails its timestamp shape.
AWS: Smithy -- FunctionEventInvokeConfig.LastModified targets Date (type timestamp); the recorded responses carry a value that satisfies the fixture's timestamp shape assertion.
Emulator: emits a bare float with full double precision (e.g. seven fractional digits).
Why: a client deserializing the member into a timestamp gets a value outside the precision AWS emits; strict deserializers and equality checks on round-tripped configs break. Hypothesis: AWS emits epoch seconds with at most millisecond precision, which is why the emulator's microsecond-precision float fails the shape.
Fix: the FunctionEventInvokeConfig timestamp serializer -- emit the member in the wire form and precision AWS uses rather than the raw clock float. (The particular clock reading in any one replay is per-run and not the requirement; the type and precision are.)
Traces: update-event-invoke-config-event-age-range-edges#task#5 and 3 other steps in the cluster (update-event-invoke-config-event-age-range-edges#task#8, update-event-invoke-config-retry-attempts-range-edges#task#5, #task#9).

Cause 7 of 10: GetFunctionEventInvokeConfig's LastModified fails the same shape.
AWS / Emulator / Why / Fix: as cause 6, on the read path.
Traces: update-event-invoke-config-event-age-range-edges#task#7 and 4 other steps in the cluster.

Cause 8 of 10: PutFunctionEventInvokeConfig's LastModified fails the same shape.
AWS / Emulator / Why / Fix: as cause 6, on the put path.
Traces: update-event-invoke-config-retry-attempts-range-edges#task#4.

Cause 9 of 10: CreateFunctionUrlConfig mints a FunctionUrl that is not in AWS's function-URL form.
AWS: Smithy -- FunctionUrlConfig.FunctionUrl is required with @length min 40 max 100; AWS's function URL has the shape https://<url-id>.lambda-url.<region>.on.aws/, i.e. the url-id is a subdomain label and the path is '/'.
Emulator: emits a path-based URL with no url-id subdomain (the url-id appears as a path segment under a '/_aws/lambda-url/' prefix), which fails the fixture's shape assertion. The host and port in any one replay are environment-specific and are NOT the requirement; what diverges is that the url-id is not a subdomain label and the path is not '/'.
Why: a client that parses the url-id out of the host, or that routes on the lambda-url.<region>.on.aws suffix, cannot work with the value. Note the separate open issue 20261128T180300Z-lambda-function-url-event-host-carries-the-listener-port.md is about the host inside the function-URL invoke EVENT, not the FunctionUrl member of the config response, so it does not cover this.
Fix: the CreateFunctionUrlConfig serializer's URL minting -- keep the environment's reachable authority but place the url-id in the host label and leave the path as '/'.
Traces: lambda-function-url-config-lifecycle#task#8.

Cause 10 of 10: DeleteFunction answers 204 where AWS answers 202.
AWS: recorded behavior only -- the recorded DeleteFunction success is HTTP 202 (deletion is asynchronous), with an empty body.
Emulator: 204.
Why: a client branching on 202-vs-204 (or asserting the documented status) sees the wrong code for an asynchronous delete.
Fix: the DeleteFunction handler's success status.
Traces: lambda-update-function-configuration-durable-execution-timeout-bounds#teardown#11.

## Evidence
Cause 1 (lambda-layer-delete-and-notfound-errors#setup#1, PublishLayerVersion): status 201==201; $.Content.UncompressedCodeSize missing (expected 0). affected_count 32.
Cause 2 (lambda-layer-lifecycle-and-permissions#task#2, GetLayerVersion): status 200==200; $.Content.UncompressedCodeSize missing (expected 0). affected_count 11.
Cause 3 (lambda-layer-lifecycle-and-permissions#task#3, GetLayerVersionByArn): status 200==200; $.Content.UncompressedCodeSize missing (expected 0). affected_count 6.
Cause 4 (lambda-x2x-xlsx-layer-attach-mistakes-and-size-ceiling#task#8, CreateFunction): status 201==201; $.Layers[0].UncompressedCodeSize missing (expected 157286422).
Cause 5 (#task#9, GetFunctionConfiguration): status 200==200; $.Layers[0].UncompressedCodeSize missing (expected 157286422).
Cause 6 (update-event-invoke-config-event-age-range-edges#task#5, UpdateFunctionEventInvokeConfig): status 200==200; $.LastModified value_mismatch (expected '<shaped-not-asserted>', got 1796000382.6830792). affected_count 4.
Cause 7 (update-event-invoke-config-event-age-range-edges#task#7, GetFunctionEventInvokeConfig): same, got 1796000382.6830792. affected_count 5.
Cause 8 (update-event-invoke-config-retry-attempts-range-edges#task#4, PutFunctionEventInvokeConfig): same, got 1796000180.6896503.
Cause 9 (lambda-function-url-config-lifecycle#task#8, CreateFunctionUrlConfig): status 201==201; $.FunctionUrl value_mismatch (expected '<shaped-not-asserted>', got 'https://127.0.0.1:39313/_aws/lambda-url/9d2fe3419c3044e8b7ad8669f09f587b/') -- the url-id is a path segment, not a host label.
Cause 10 (lambda-update-function-configuration-durable-execution-timeout-bounds#teardown#11, DeleteFunction): status expected 202, got 204; no body keys diverge.

Model citations: smithy_query query=shape on LayerVersionContentOutput, Layer, FunctionEventInvokeConfig, FunctionUrlConfig.

## Steps to Reproduce
1. git_clone, then replay_wire_corpus.
2. Causes 1-3: replay fixture lambda-layer-delete-and-notfound-errors (step setup#1) and lambda-layer-lifecycle-and-permissions (steps task#2, task#3) -- publish a layer and read it back by name and by ARN; Content.UncompressedCodeSize is absent in all three responses.
3. Causes 4-5: replay fixture lambda-x2x-xlsx-layer-attach-mistakes-and-size-ceiling, steps task#8 and task#9 -- create a function with a layer attached and read its configuration; Layers[0].UncompressedCodeSize is absent.
4. Causes 6-8: replay fixtures update-event-invoke-config-event-age-range-edges (steps task#5, task#7) and update-event-invoke-config-retry-attempts-range-edges (step task#4) -- Put/Update/Get FunctionEventInvokeConfig and inspect the $.LastModified wire value.
5. Cause 9: replay fixture lambda-function-url-config-lifecycle, step task#8 -- CreateFunctionUrlConfig and inspect $.FunctionUrl's structure (url-id placement, path).
6. Cause 10: replay fixture lambda-update-function-configuration-durable-execution-timeout-bounds, step teardown#11 -- DeleteFunction and inspect the HTTP status.
