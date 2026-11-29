Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda.function-url-missing-permission-not-invoked lambda.deep-lambda-3-url-auth-without-invoke-function-grant-denied
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda.function-url-missing-permission-not-invoked|run#22|AssertionError|assert granted is not None, (
Issue-Key: lambda.deep-lambda-3-url-auth-without-invoke-function-grant-denied|_poll_until#20|TimeoutError|raise TimeoutError(f"{description}: the run budget ended first; not graded")
Issue-Commit: 76f746b5965121353b22ae227b995a601e952faf

# lambda: anonymous access to a function URL is decided on lambda:InvokeFunctionUrl alone

> _Filed out of `20261107T135301Z-lambda-9-net-new-root-causes-in-durable.md` (the part of
> cause 3 of 9 that is not the error-code mapping, which is resolved). The keys above are that
> bundle's._

## Operation
Invoke

## Description
AWS: anonymous access to a function URL whose `AuthType` is `NONE` needs BOTH
`lambda:InvokeFunctionUrl` and `lambda:InvokeFunction` granted to the wildcard principal by the
function's resource-based policy; a URL granted only the first is refused 403, and revoking
`lambda:InvokeFunction` must start refusing 403 on the next request.

Emulator: the decision is taken on `lambda:InvokeFunctionUrl` alone
(`crate::state::invoke_authorization::admits_function_url_request` in
`services/service-com-amazonaws-lambda-awsgirapiservice/src/state/invoke_authorization.rs`,
whose anonymous branch asks the function policy for `INVOKE_FUNCTION_URL_ACTION` and nothing
else), so a URL granted only that action is served, and removing the invoke grant changes
nothing.

Why: a client cannot model the two-grant rule at all — a URL it believes is closed is open, and
a revocation it made is not honoured.

What makes it more than one line: roughly fifteen suites of this crate grant only
`lambda:InvokeFunctionUrl` to the wildcard principal and assert the anonymous request is
SERVED (`tests/all/function_url_data_plane.rs`, `function_url_cors.rs`,
`function_url_unsigned_public_invocation.rs`, `function_url_caller_admission.rs` and the rest
of the `function_url_*` family, plus `environment_key_invocation_entries.rs` and
`invocation_concurrency.rs`). Landing the second required action means every one of those
fixtures grants both, in the same change.

Fix: the anonymous branch of `admits_function_url_request` — require a grant for the invoke
action beside the endpoint's own — with the crate's public-URL fixtures granting both.

## Evidence
'expected 403 Forbidden for an anonymous GET with only lambda:InvokeFunctionUrl granted:
anonymous access to a function URL also needs lambda:InvokeFunction granted'; TimeoutError
'three consecutive 403s after revoking lambda:InvokeFunction'.

## Steps to Reproduce
1. `CreateFunctionUrlConfig(AuthType='NONE')`, then `AddPermission` for the wildcard principal
   with `Action='lambda:InvokeFunctionUrl'` and `FunctionUrlAuthType='NONE'` only.
2. GET the URL anonymously: it is served, where AWS refuses 403 until
   `lambda:InvokeFunction` is granted too.
3. Grant both, then `RemovePermission` for the invoke grant: the URL keeps serving.
