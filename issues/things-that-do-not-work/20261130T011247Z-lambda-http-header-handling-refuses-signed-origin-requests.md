Issue-Source: trace-sweep-divergence
Issue-Trace: lambda-http-origin-header-on-signed-requests
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: lambda-http-origin-header-on-signed-requests lambda-unsigned-and-interior-tab-header-requests-to-a-code-signing-config
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda|GetFunction|4xx->4xx|$.Message
Issue-Key: lambda|GetFunction|4xx->4xx|$.Type
Issue-Key: lambda|GetFunction|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: lambda|GetFunction|4xx->4xx|status
Issue-Key: lambda|ListLayerVersions|2xx->4xx|$.LayerVersions
Issue-Key: lambda|ListLayerVersions|2xx->4xx|status
Issue-Key: lambda|GetCodeSigningConfig|4xx->4xx|$.message
Issue-Key: lambda|GetCodeSigningConfig|4xx->4xx|$headers.content-type
Issue-Key: lambda|GetCodeSigningConfig|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: lambda|GetCodeSigningConfig|4xx->4xx|status
Issue-Key: lambda|ListFunctionsByCodeSigningConfig|4xx->4xx|$.message
Issue-Key: lambda|ListFunctionsByCodeSigningConfig|4xx->4xx|$headers.content-type
Issue-Key: lambda|ListFunctionsByCodeSigningConfig|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: lambda|ListFunctionsByCodeSigningConfig|4xx->4xx|status
Issue-Key: lambda|GetCodeSigningConfig|2xx->4xx|$.CodeSigningConfig
Issue-Key: lambda|GetCodeSigningConfig|2xx->4xx|status
Issue-Commit: d01638e93c68be10dc3ec1f04b29d7dbf3b6a10b

# lambda HTTP header handling refuses signed Origin requests and misroutes unsigned ones (5 causes)

> _Note: this issue was identified against the code base at commit `d01638e93c68be10dc3ec1f04b29d7dbf3b6a10b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetFunction

## Description
The front door applies two header policies the Lambda control plane does not have. A SigV4-signed request that merely carries an Origin header is refused outright as a cross-site browser request, and a request that is not SigV4-signed is not routed to Lambda at all -- it fails service resolution and comes back as an unknown-service 404 rather than Lambda's own authentication refusal. Both policies then make the legitimate request in the same scenario fail too.

Cause 1 of 5: a signed GetFunction carrying an Origin header is refused with 403 instead of being served.
AWS: the Lambda control plane authorizes on the SigV4 signature; the Origin header is not an authorization input. In the recording the signed request is processed and answers 404 with $.Type 'User' and "Function not found: <function-arn>" (recorded behavior only for the status/message; the fixed prefix is "Function not found: " and the ARN comes from the request).
Emulator: 403 AccessDenied with "Requests a browser sends from another site are refused".
Why: any SDK or tool that happens to set Origin (browser-based consoles, proxies, test harnesses) is locked out of every Lambda API call, and the refusal blames the caller's site rather than reporting the real outcome.
Fix: the request front door's cross-site/Origin guard -- it must not apply to SigV4-signed control-plane requests; the request should proceed to the GetFunction handler.
Traces: lambda-http-origin-header-on-signed-requests#task#1.

Cause 2 of 5: the same guard breaks a signed ListLayerVersions in the same scenario.
AWS: 200 with "LayerVersions": [] -- an empty list for a layer with no versions.
Emulator: 403, no $.LayerVersions.
Why: as cause 1 -- a successful read becomes an access denial.
Fix: follows from cause 1.
Traces: lambda-http-origin-header-on-signed-requests#task#2.

Cause 3 of 5: an unsigned GetCodeSigningConfig is answered by the router, not by Lambda.
AWS: 403 with Content-Type 'application/json' and the fixed message "Missing Authentication Token" -- the API front end names the missing credential.
Emulator: 404 with Content-Type 'application/x-amz-json-1.1', x-amzn-errortype 'UnknownService' and the message "could not resolve a target service from the request (no SigV4 credential scope, X-Amz-Target, or Host header)" -- service resolution, which depends on the SigV4 credential scope, fails before Lambda is reached.
Why: a client that omits or loses credentials is told the service does not exist instead of that it is unauthenticated, so it retries against a different endpoint instead of fixing its credentials. The status (404 vs 403), the error code, the content type and the message are all wrong.
Fix: the request router -- when a request carries no SigV4 credential scope but its path/method identify a service operation, answer 403 'Missing Authentication Token' as application/json rather than failing service resolution.
Traces: lambda-unsigned-and-interior-tab-header-requests-to-a-code-signing-config#task#2 (cluster also covers #task#3).

Cause 4 of 5: the same for an unsigned ListFunctionsByCodeSigningConfig.
AWS / Emulator / Why: as cause 3, on a different operation of the same resource.
Fix: follows from cause 3.
Traces: lambda-unsigned-and-interior-tab-header-requests-to-a-code-signing-config#task#4.

Cause 5 of 5: a properly signed GetCodeSigningConfig in the same scenario is refused 403 instead of answering 200.
AWS: 200 with the full CodeSigningConfig record (AllowedPublishers.SigningProfileVersionArns, CodeSigningConfigArn, CodeSigningConfigId, CodeSigningPolicies.UntrustedArtifactOnDeployment, Description, LastModified).
Emulator: 403 with no $.CodeSigningConfig -- the request in this step carries a header value with an interior tab, and the front door rejects the whole request rather than treating the header per HTTP field-value rules and letting SigV4 decide.
Why: a legitimate signed read fails, so the scenario can never observe the resource; a client whose header values contain tabs (legal in HTTP field values) is denied.
Fix: the front door's header-value handling and auth decision -- an interior tab in a header value must not by itself produce an access denial on a correctly signed request.
Traces: lambda-unsigned-and-interior-tab-header-requests-to-a-code-signing-config#task#6.

## Evidence
Cause 1 (lambda-http-origin-header-on-signed-requests#task#1, GetFunction): status expected 404, got 403; $.Message expected 'Function not found: arn:aws:lambda:us-west-2:000000000000:function:sim2real-probe-lambda-orig-632df068', got 'Requests a browser sends from another site are refused'; $.Type missing (expected 'User'); x-amzn-errortype got 'AccessDenied'.

Cause 2 (#task#2, ListLayerVersions): status expected 200, got 403; $.LayerVersions missing (expected []).

Cause 3 (lambda-unsigned-and-interior-tab-header-requests-to-a-code-signing-config#task#2, GetCodeSigningConfig): status expected 403, got 404; $.message expected 'Missing Authentication Token', got 'could not resolve a target service from the request (no SigV4 credential scope, X-Amz-Target, or Host header)'; $headers.content-type expected 'application/json', got 'application/x-amz-json-1.1'; x-amzn-errortype got 'UnknownService'. affected_count 2.

Cause 4 (#task#4, ListFunctionsByCodeSigningConfig): identical divergence set -- status expected 403 got 404, same message/content-type/errortype mismatches.

Cause 5 (#task#6, GetCodeSigningConfig): status expected 200, got 403; $.CodeSigningConfig missing (expected {AllowedPublishers {SigningProfileVersionArns ['arn:aws:signer:us-west-2:000000000000:/signing-profiles/sim2real_probe_props/versions/1']}, CodeSigningConfigArn 'arn:aws:lambda:us-west-2:000000000000:code-signing-config:csc-471ddf3999c641e09', CodeSigningConfigId, CodeSigningPolicies {UntrustedArtifactOnDeployment 'Warn'}, Description '', LastModified}).

## Steps to Reproduce
1. git_clone, then replay_wire_corpus.
2. Causes 1-2: replay fixture lambda-http-origin-header-on-signed-requests. Step task#1 is a correctly SigV4-signed GetFunction that also carries an Origin header -- it returns 403 AccessDenied instead of Lambda's 404. Step task#2 is a signed ListLayerVersions with the same header -- 403 instead of 200 with an empty list.
3. Causes 3-4: replay fixture lambda-unsigned-and-interior-tab-header-requests-to-a-code-signing-config, steps task#2 and task#4 -- send GetCodeSigningConfig / ListFunctionsByCodeSigningConfig with no SigV4 credential scope; observe 404 UnknownService (application/x-amz-json-1.1) instead of 403 'Missing Authentication Token' (application/json).
4. Cause 5: same fixture, step task#6 -- a correctly signed GetCodeSigningConfig whose header value contains an interior tab; observe 403 instead of 200 with the CodeSigningConfig record.
