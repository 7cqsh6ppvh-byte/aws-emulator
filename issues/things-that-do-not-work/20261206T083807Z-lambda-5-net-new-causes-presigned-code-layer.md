Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda.code-location-download-requires-signature lambda.layer-content-download-requires-signature lambda.layer-download-signature-is-bound-to-the-object-key lambda.invoke-capacity-provider-function-latest-qualifier-rejected lambda.invoke-unpublished-capacity-provider-function-rejected-no-published-version lambda.invoke-recursion-depth-exceeded-rejected lambda.stream-self-invocation-chain-stopped-by-recursion-guardrail-rejected lambda.invoke-snapstart-after-restore-hook-that-raises-is-rejected
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda.code-location-download-requires-signature|run#15|AssertionError|assert refusal == (403, "SignatureDoesNotMatch", _SIGNATURE_DOES_NOT_MATCH), (
Issue-Key: lambda.layer-content-download-requires-signature|run#16|AssertionError|assert refusal == (400, "AuthorizationQueryParametersError", _MISSING_QUERY_AUTH), (
Issue-Key: lambda.layer-download-signature-is-bound-to-the-object-key|run#12|AssertionError|assert refusal == (403, "SignatureDoesNotMatch", _SIGNATURE_DOES_NOT_MATCH), (
Issue-Key: lambda.invoke-capacity-provider-function-latest-qualifier-rejected|run#32|AssertionError|assert by_qualifier == ("InvalidParameterValueException", _LATEST_REFUSED), (
Issue-Key: lambda.invoke-unpublished-capacity-provider-function-rejected-no-published-version|run#32|AssertionError|assert got == ("NoPublishedVersionException", _NO_VERSION), (
Issue-Key: lambda.invoke-recursion-depth-exceeded-rejected|_metrics_when_settled#31|Timeout|return sums
Issue-Key: lambda.stream-self-invocation-chain-stopped-by-recursion-guardrail-rejected|_start_chain#10|AssertionError|assert failure is None, f"the top-level invocation failed with {failure!r}: {payload[:300]!r}"
Issue-Key: lambda.invoke-snapstart-after-restore-hook-that-raises-is-rejected|_refusal#6|AssertionError|raise AssertionError(f"expected the invoke to be refused, it answered {out.get('StatusCode')!r}"
Issue-Commit: 4244e46840969813395df9c98c44f62e48170853

# lambda: 5 net-new causes — presigned Code/Layer downloads are refused without an S3 error document, capacity-provider invoke refusal texts are wrong, the recursion guardrail never stops a chain, and a failing SnapStart afterRestore hook is served 200

> _Note: this issue was identified against the code base at commit `4244e46840969813395df9c98c44f62e48170853`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Invoke

## Description
Five net-new root causes on the lambda surface, all grounded in failing behavioral checks that the replay report does NOT mark ALREADY FILED or OWNED. A fixer must close all five before submitting.

Cause 1 of 5: the presigned download URL served for GetFunction's Code.Location and GetLayerVersion's Content.Location is not answered with an S3 error document, and the missing-query-parameter class gets the wrong status.
AWS: GetFunction returns Code (Smithy: GetFunction.Code -> FunctionCodeLocation) and GetLayerVersion returns Content (Smithy: GetLayerVersion.Content -> LayerVersionContentOutput); each carries a SigV4 query-signed GET URL served by S3. That endpoint validates the presigned query. A presign whose X-Amz-Signature has been altered (zeroed) is refused HTTP 403 with error code SignatureDoesNotMatch and message "The request signature we calculated does not match the signature you provided. Check your key and signing method." The same issued signature replayed against a DIFFERENT object key is refused identically (the signature binds its key). A presign with X-Amz-Signature removed is refused HTTP 400 with error code AuthorizationQueryParametersError and message "Query-string authentication version 4 requires the X-Amz-Algorithm, X-Amz-Credential, X-Amz-Signature, X-Amz-Date, X-Amz-SignedHeaders, and X-Amz-Expires parameters." All three messages are fixed text for their class — they interpolate nothing from the request.
Emulator: all three GETs come back as (403, no error code, no message). The replay reads status 403 with no Code and no Message parsed out of the body for the forged-signature and rebound-key cases, and 403 instead of 400 AuthorizationQueryParametersError for the stripped-signature case.
Why: a client cannot tell a tampered presign from a malformed one; every SDK, CLI and HTTP tool reads the S3 <Error><Code/><Message/></Error> document to classify the refusal and here gets nothing, so retry/branch logic on SignatureDoesNotMatch vs AuthorizationQueryParametersError never fires.
Fix: the presigned-download endpoint that serves Code.Location / Content.Location — its query-auth validation and its S3-style XML error serializer.
Traces: lambda.code-location-download-requires-signature, lambda.layer-content-download-requires-signature, lambda.layer-download-signature-is-bound-to-the-object-key.

Cause 2 of 5: Invoke with Qualifier=$LATEST on a capacity-provider function is refused with the wrong message text.
AWS: Smithy: Invoke error InvalidParameterValueException, errorKind client, httpError 400. AWS words this class "Functions configured with capacity provider configuration can't be invoked with $LATEST qualifier. To invoke this function, specify a published version qualifier or $LATEST.PUBLISHED." — entirely fixed text, with no value taken from the request or from state.
Emulator: the right code (InvalidParameterValueException) with the message "The $LATEST version of a function that runs on a capacity provider cannot be invoked. Invoke a published version of the function instead."
Why: the status and code match but the message does not, so any client or test that surfaces or matches AWS's refusal text sees a message AWS never emits.
Fix: Invoke's validation path for functions carrying a CapacityProviderConfig — the refusal message it builds.
Traces: lambda.invoke-capacity-provider-function-latest-qualifier-rejected.

Cause 3 of 5: Invoke of a capacity-provider function that has no published version is refused with the wrong message text.
AWS: Smithy: Invoke error NoPublishedVersionException, errorKind client, httpError 400, documented "The function has no published versions available." AWS words this class "The function can't be invoked because no published version exists. For functions with capacity provider configuration, either publish a version to $LATEST.PUBLISHED, or specify a published version qualifier." — fixed text.
Emulator: NoPublishedVersionException with "The invoked function has no published version. Publish a version of the function and try again."
Why: same as cause 2 — correct classification, non-AWS wording, so the guidance a caller is shown (publish to $LATEST.PUBLISHED, or name a published qualifier) is lost.
Fix: Invoke's no-published-version refusal for capacity-provider functions — the message it builds.
Traces: lambda.invoke-unpublished-capacity-provider-function-rejected-no-published-version.

Cause 4 of 5: the recursion guardrail never stops a synchronous self-invocation chain, on Invoke or on InvokeWithResponseStream.
AWS: Smithy: Invoke error RecursiveInvocationException, errorKind client, httpError 400, documented "Lambda has detected your function being invoked in a recursive loop with other Amazon Web Services resources and stopped your function's invocation." With the default recursion configuration (Terminate), a function invoking itself synchronously is refused at approximately 16 levels: that level's Invoke fails with RecursiveInvocationException and the chain unwinds. InvokeWithResponseStream is subject to the same guardrail.
Emulator: no level is ever refused. The Invoke chain (24 levels deep) never settles and the replay ends with "Error: Check timed out after 60.0s". The InvokeWithResponseStream twin's top-level call comes back with FunctionError 'Unhandled' and payload {"errorType":"Runtime.ExitError","errorMessage":"the invocation took more host time than one run may take"} — the chain ran until host time was exhausted rather than being terminated by the guardrail.
Why: a client depending on the guardrail to break a runaway loop gets an unbounded chain instead of a 400 RecursiveInvocationException, and a runtime-exit error that AWS never produces for this situation. (20261026T065236Z-cloudwatch-lambda-lambda-s-recursion-guardrail-is-inert... and 20261128T011751Z-lambda-tenant-isolation-client-context-oversize-payload-and.md are both recorded fixed and both touch recursion limits; neither of these two checks passes, and neither issue carries their replay keys.)
Fix: the Invoke / InvokeWithResponseStream handler's recursion-depth accounting and propagation, and the RecursiveInvocationException refusal it must raise under RecursionConfig Terminate.
Traces: lambda.invoke-recursion-depth-exceeded-rejected, lambda.stream-self-invocation-chain-stopped-by-recursion-guardrail-rejected.

Cause 5 of 5: Invoke of a SnapStart version whose afterRestore runtime hook raises is served a successful 200 instead of being refused.
AWS: Smithy: Invoke error SnapStartException, errorKind client, httpError 400, documented "The afterRestore() runtime hook encountered an error. For more information, check the Amazon CloudWatch logs." AWS words the refusal "Runtime restore hook has encountered an error during the execution. Please see your CloudWatch logs for more detail" — fixed text.
Emulator: the invoke of the published SnapStart version answers StatusCode 200 with no FunctionError, i.e. the handler is treated as having run cleanly.
Why: a broken restore hook silently looks healthy, so a client never learns the version is unusable and its retry/rollback path never runs. (The open issue 20261204T094839Z-lambda-2-causes-the-snapstart-restore-phase-is.md reports the restore phase not being performed at all; it does not carry this check's replay key and this cause is the missing SnapStartException refusal.)
Fix: Invoke's SnapStart restore path — a failing afterRestore hook must fail the invoke with SnapStartException.
Traces: lambda.invoke-snapstart-after-restore-hook-that-raises-is-rejected.

## Evidence
Cause 1 — expected (403, "SignatureDoesNotMatch", "The request signature we calculated does not match the signature you provided. Check your key and signing method.") for a zeroed signature on Code.Location; got (403, None, None). Expected (400, "AuthorizationQueryParametersError", "Query-string authentication version 4 requires the X-Amz-Algorithm, X-Amz-Credential, X-Amz-Signature, X-Amz-Date, X-Amz-SignedHeaders, and X-Amz-Expires parameters.") for a Content.Location presign with the signature stripped; got (403, None, None). Expected (403, "SignatureDoesNotMatch", same message) for the issued signature applied to a different object key; got (403, None, None).

Cause 2 — expected ("InvalidParameterValueException", "Functions configured with capacity provider configuration can't be invoked with $LATEST qualifier. To invoke this function, specify a published version qualifier or $LATEST.PUBLISHED."); got ("InvalidParameterValueException", "The $LATEST version of a function that runs on a capacity provider cannot be invoked. Invoke a published version of the function instead.").

Cause 3 — expected ("NoPublishedVersionException", "The function can't be invoked because no published version exists. For functions with capacity provider configuration, either publish a version to $LATEST.PUBLISHED, or specify a published version qualifier."); got ("NoPublishedVersionException", "The invoked function has no published version. Publish a version of the function and try again.").

Cause 4 — expected the chain to be refused at ~16 levels with 400 RecursiveInvocationException; got no refusal at any level: the Invoke check ends "Error: Check timed out after 60.0s", and the InvokeWithResponseStream twin's top-level call ends 'Unhandled' with b'{"errorType":"Runtime.ExitError","errorMessage":"the invocation took more host time than one run may take"}'.

Cause 5 — expected the invoke to be refused 400 SnapStartException with "Runtime restore hook has encountered an error during the execution. Please see your CloudWatch logs for more detail"; got StatusCode 200 with FunctionError None ("expected the invoke to be refused, it answered 200 None").

## Steps to Reproduce
1. Build and boot the emulator and replay the behavioral suite.
2. Cause 1: CreateFunction, then GetFunction and read Code.Location; GET it once with X-Amz-Signature replaced by zeros, once with X-Amz-Signature removed, and once with the issued query applied to a different object key. PublishLayerVersion, then GetLayerVersion and repeat against Content.Location. Inspect the status and the error Code/Message of each refusal.
3. Cause 2: create a function with a CapacityProviderConfig and call Invoke with Qualifier=$LATEST; read the error code and message.
4. Cause 3: create a capacity-provider function with no published version and call Invoke (RequestResponse) on it; read the error code and message.
5. Cause 4: create a function that synchronously self-invokes up to 24 levels (and a twin using InvokeWithResponseStream) with the default recursion configuration; invoke the top level and observe whether any level is refused with RecursiveInvocationException.
6. Cause 5: create a SnapStart-enabled function whose afterRestore hook raises, publish a version, and Invoke that version; observe StatusCode and FunctionError.
7. Re-replay the check ids in trace_ids to confirm.
