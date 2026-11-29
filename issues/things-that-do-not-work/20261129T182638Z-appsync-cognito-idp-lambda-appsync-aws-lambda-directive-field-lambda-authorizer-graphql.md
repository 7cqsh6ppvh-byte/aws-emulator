Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: appsync__cognito-idp__lambda.lambda-directive-field-answers-authorizer-resolver-context
Issue-Key: appsync__cognito-idp__lambda.lambda-directive-field-answers-authorizer-resolver-context|_wait#39|Timeout|answer = read()
Issue-Commit: 651135b49fea19905577d11cbca330c9c55975b3

# appsync @aws_lambda directive field: Lambda-authorizer GraphQL requests never answer (check times out at 60s)

> _Note: this issue was identified against the code base at commit `651135b49fea19905577d11cbca330c9c55975b3`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateGraphqlApi

## Description
Cause 1 of 1: a GraphQL request to an API whose additionalAuthenticationProviders include AWS_LAMBDA never settles — the per-field auth-directive path hangs instead of answering.

NOTE: the open issue 20261127T155934Z-appsync-cognito-idp-lambda-all-three-directive-authorization.md names this same check in its Issue-Trace-Ids, but the replay no longer binds this check's key to it (it is reported as a plain failure, not OWNED), so it is filed here so the cause is not lost. A fixer closing both should re-replay the check id below.

AWS: Smithy (appsync) models AuthenticationType with AWS_LAMBDA and AMAZON_COGNITO_USER_POOLS, and AdditionalAuthenticationProvider.lambdaAuthorizerConfig -> LambdaAuthorizerConfig{authorizerUri (required), authorizerResultTtlInSeconds (range 0..3600, default 0 = caching disabled, overridable by the function's ttlOverride)}. With such an API, every GraphQL POST is answered promptly: AppSync invokes the authorizer function once per request (ttl 0), and
  - a token the authorizer admits (isAuthorized true, resolverContext {"holder": ...}) reads a field marked @aws_lambda and gets HTTP 200 with that resolverContext value exposed as $ctx.identity.resolverContext;
  - the same Lambda-authorized caller reading a field left on the API's primary (IAM) mode gets HTTP 200, data null for that field and one error entry errorType "Unauthorized", message "Not Authorized to access <fieldName> on type <typeName>" (fixed text "Not Authorized to access" / "on type", with the field and type names taken from the request), path [<fieldName>];
  - a user-pool id token reading the @aws_lambda field gets the same 200 + "Unauthorized" refusal shape for that field;
  - a token the authorizer refuses (isAuthorized false) gets HTTP 401 with no data and a single error errorType "UnauthorizedException", message "You are not authorized to make this call." (fixed text, no variable parts).
Emulator: none of this is reached. The check ends with "Error: Check timed out after 60.0s" while polling the first Lambda-authorized read (`_wait` on `_ask(... "query { badge }", "pass-<holder>")`), i.e. the data-plane request produces neither a 200 answer nor a refusal within the budget. Hypothesis: the multi-provider authorization path blocks when it must call the AWS_LAMBDA authorizer, so no response is ever serialized.
Why: a client issuing a GraphQL request against an API with an AWS_LAMBDA additional authentication provider hangs — it never receives data, never receives the "Unauthorized" per-field error, and never receives the 401 UnauthorizedException for a denied token, so it has nothing to branch or retry on and ties up its connection until its own timeout.
Fix: the GraphQL data-plane request authorization path for additionalAuthenticationProviders (the AWS_LAMBDA authorizer invocation and the per-field @aws_lambda / primary-mode directive evaluation) must always produce a response; and the resolver pipeline must surface the authorizer's resolverContext on $ctx.identity.resolverContext.
Traces: appsync__cognito-idp__lambda.lambda-directive-field-answers-authorizer-resolver-context

## Evidence
Suite report, service heading `appsync__cognito-idp__lambda` (0/3 passed):
  [mismatch] appsync__cognito-idp__lambda.lambda-directive-field-answers-authorizer-resolver-context
  Error: Check timed out after 60.0s
No HTTP status, error code or body was produced — the hang occurs in the check's `_wait(lambda: _ask(ctx, url, "query { badge }", "pass-<holder>"), lambda r: r[0] == 200 and "data" in r[1], ...)` loop.
Expected at that point: HTTP 200 and body {"data": {"badge": "<holder>"}}, where <holder> is the suffix the authorizer derived from the request's Authorization token. Later in the same check, expected HTTP 200 with data {"plain": null} plus error ("Unauthorized", "Not Authorized to access plain on type Query", ["plain"]) for the primary-mode field, and HTTP 401 with error ("UnauthorizedException", "You are not authorized to make this call.") for a token the authorizer denies.
Actual: no response at all.

## Steps to Reproduce
1. Create an IAM role trusted by lambda.amazonaws.com and a Lambda function that returns {"isAuthorized": True, "resolverContext": {"holder": <token suffix>}, "ttlOverride": 0} for tokens starting "pass-" and {"isAuthorized": False, "ttlOverride": 0} otherwise.
2. Create a Cognito user pool + app client (ALLOW_ADMIN_USER_PASSWORD_AUTH) and obtain an id token for a user.
3. CreateGraphqlApi with authenticationType AWS_IAM and additionalAuthenticationProviders = [{AWS_LAMBDA, lambdaAuthorizerConfig {authorizerUri: fn arn, authorizerResultTtlInSeconds: 0}}, {AMAZON_COGNITO_USER_POOLS, userPoolConfig {userPoolId, awsRegion}}]; lambda:AddPermission for principal appsync.amazonaws.com.
4. StartSchemaCreation with `type Query { badge: String @aws_lambda  plain: String }`, create a NONE data source and unit resolvers (response template `$util.toJson($ctx.identity.resolverContext.holder)` for badge, `"plain"` for plain).
5. POST {"query":"query { badge }"} to the GRAPHQL uri with header Authorization: pass-<holder>. The request never returns a 200/data body (nor any refusal) — the check's 60s budget expires.
Replay: appsync__cognito-idp__lambda.lambda-directive-field-answers-authorizer-resolver-context
