Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: appsync__cognito-idp__lambda.user-pools-directive-field-answers-pool-user-identity
Issue-Key: appsync__cognito-idp__lambda.user-pools-directive-field-answers-pool-user-identity|_call#34|Timeout|return resp.status_code, resp.json()
Issue-Commit: 27a450e7d8be4467fa4eda103f11a7109b8dd402

# appsync__cognito-idp__lambda: a field marked @aws_cognito_user_pools never answers a pool ID token — the GraphQL request hangs past the check budget

> _Note: this issue was identified against the code base at commit `27a450e7d8be4467fa4eda103f11a7109b8dd402`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateGraphqlApi

## Description
Cause 1 of 1: a per-field @aws_cognito_user_pools authorization request on a multi-provider GraphQL API never settles.

NOTE: the open issue 20261127T155934Z-appsync-cognito-idp-lambda-all-three-directive-authorization.md describes the same family of hangs and even names this check in its prose, but the replay report did NOT mark this check as owned by it (its recorded replay key for this check no longer matches), so this check is still unowned and is filed here. The two sibling checks in that service ARE marked owned and are not re-filed.

AWS: CreateGraphqlApi accepts `additionalAuthenticationProviders` entries for AMAZON_COGNITO_USER_POOLS (with `userPoolConfig.userPoolId`/`awsRegion`) and AWS_LAMBDA (with `lambdaAuthorizerConfig.authorizerUri`) alongside a primary `authenticationType` of AWS_IAM (Smithy: CreateGraphqlApi input members `authenticationType` (required, enum AuthenticationType), `additionalAuthenticationProviders` (list of AdditionalAuthenticationProvider), `userPoolConfig`, `lambdaAuthorizerConfig`; HTTP POST /v1/apis, 200; modeled errors ApiLimitExceededException/BadRequestException/ConcurrentModificationException/InternalFailureException/LimitExceededException/UnauthorizedException). The per-field authorization directives themselves are data-plane behavior the model does not describe — recorded behavior only: every GraphQL POST to the API's GRAPHQL URI is answered promptly, and the answer depends on the caller's auth mode and the field's directive:
  * a field marked `@aws_cognito_user_pools`, read with a user-pool ID token, is answered HTTP 200 with `data` holding the resolver's value — here the resolver renders `ctx.identity.username` and `ctx.identity.sub`, i.e. the authenticated pool user's username and sub taken from the presented token, not any fixed string;
  * an unmarked field on an AWS_IAM-default API, read with that same pool token, is answered HTTP 200 with `data` = {"<field>": null} and one entry in `errors` whose `errorType` is the fixed text `Unauthorized`, whose `message` is the fixed template `Not Authorized to access <fieldName> on type <typeName>` with the field and type names taken from the request's selection set, and whose `path` is that field's path;
  * the `@aws_cognito_user_pools` field read by a Lambda-authorizer-authorized caller is likewise answered HTTP 200 with `data` = {"<field>": null} and the same `Unauthorized` / `Not Authorized to access <fieldName> on type <typeName>` error for that field.
In all three cases the service ANSWERS; a denial is an in-band GraphQL error, not a hang and not a transport failure.

Emulator: the check reports only `Error: Check timed out after 60.0s`. The GraphQL POST for the `@aws_cognito_user_pools`-marked field never produces a 200 response carrying a `data` member (the check polls for exactly that), so no status, no error code and no body are ever observed, and none of the three assertions above are reached. Hypothesis: the authorization path for `additionalAuthenticationProviders` (resolving the Cognito user-pool provider, and/or invoking the Lambda authorizer for the other provider configured on the same API) blocks instead of returning a decision.

Why: a client that issues a GraphQL request against an API with additional authentication providers gets neither data nor a denial — the request simply never returns. There is no status to branch on, no `Unauthorized` error to surface to the user, and no error to retry on; a browser or SDK caller stalls until its own socket timeout, and per-field authorization (the whole point of @aws_cognito_user_pools / @aws_lambda / @aws_iam directives) cannot be relied on at all.

Fix: the GraphQL data plane's per-request authorization stage for APIs carrying `additionalAuthenticationProviders` — the AMAZON_COGNITO_USER_POOLS token verification path and the AWS_LAMBDA authorizer invocation path must always terminate with a decision, and the field-directive evaluation must then answer 200 with either the resolver's data or an `Unauthorized` error entry for the denied field.

Traces: appsync__cognito-idp__lambda.user-pools-directive-field-answers-pool-user-identity (the two sibling checks iam-directive-field-rejects-lambda-and-user-pool-callers and lambda-directive-field-answers-authorizer-resolver-context fail the same way but are marked owned by the issue named above).

## Evidence
Failing check: [mismatch] appsync__cognito-idp__lambda.user-pools-directive-field-answers-pool-user-identity
Reported detail: `Error: Check timed out after 60.0s` — no HTTP status, error code or body was produced.
Service pass rate in the suite: appsync__cognito-idp__lambda 0/3 (0%).

Expected (AWS):
  POST <api GRAPHQL uri>  Authorization: <pool ID token>   body {"query":"query { member }"}
    -> 200 {"data": {"member": "<username>|<sub>"}}   (username and sub are the values of the authenticated pool user, taken from the token/pool state)
  POST <api GRAPHQL uri>  Authorization: <pool ID token>   body {"query":"query { plain }"}
    -> 200 {"data": {"plain": null}, "errors": [{"errorType": "Unauthorized", "message": "Not Authorized to access plain on type Query", "path": ["plain"]}]}
       (fixed text: "Unauthorized", "Not Authorized to access " ... " on type "; variable parts: the field name `plain` and type name `Query` from the request)
  POST <api GRAPHQL uri>  Authorization: <lambda-authorizer token>  body {"query":"query { member }"}
    -> 200 {"data": {"member": null}, "errors": [{"errorType": "Unauthorized", "message": "Not Authorized to access member on type Query", "path": ["member"]}]}

Actual (emulator): the first of those POSTs never returns a 200 response containing a `data` member; the check is killed at its 60 s budget with no response recorded.

## Steps to Reproduce
1. Create an IAM role assumable by lambda.amazonaws.com and a Lambda function (python3.13) whose handler grants any `authorizationToken` starting with "grant-" and refuses the rest (`{"isAuthorized": ..., "ttlOverride": 0}`); wait for the function to be Active.
2. CreateUserPool, CreateUserPoolClient with ExplicitAuthFlows ALLOW_ADMIN_USER_PASSWORD_AUTH + ALLOW_REFRESH_TOKEN_AUTH, AdminCreateUser + AdminSetUserPassword(Permanent=true), then AdminInitiateAuth(ADMIN_USER_PASSWORD_AUTH) to obtain an ID token; note the user's `sub` from AdminGetUser.
3. CreateGraphqlApi with authenticationType=AWS_IAM and additionalAuthenticationProviders = [AMAZON_COGNITO_USER_POOLS (userPoolConfig for the pool above), AWS_LAMBDA (lambdaAuthorizerConfig pointing at the function, authorizerResultTtlInSeconds=0)]; AddPermission on the function for principal appsync.amazonaws.com with the API ARN.
4. StartSchemaCreation with `type Query { member: String @aws_cognito_user_pools  plain: String }` and wait for SUCCESS; CreateDataSource type NONE; CreateResolver for `member` with response template `$util.toJson("${ctx.identity.username}|${ctx.identity.sub}")` and for `plain` with `"plain"`.
5. POST `query { member }` to the API's GRAPHQL URI with the pool ID token in the Authorization header. Expected: 200 with data.member = "<username>|<sub>". Actual: the request never yields a 200 with a `data` member; the check times out at 60 s.
6. Also POST `query { plain }` with the pool token and `query { member }` with a "grant-..." Lambda token and compare against the Unauthorized error documented above.
7. Re-replay check appsync__cognito-idp__lambda.user-pools-directive-field-answers-pool-user-identity.
