Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: appsync__cognito-idp__lambda.iam-directive-field-rejects-lambda-and-user-pool-callers appsync__cognito-idp__lambda.lambda-directive-field-answers-authorizer-resolver-context
Issue-Key: appsync__cognito-idp__lambda.iam-directive-field-rejects-lambda-and-user-pool-callers|_send#43|Timeout|return resp.status_code, resp.json()
Issue-Key: appsync__cognito-idp__lambda.lambda-directive-field-answers-authorizer-resolver-context|_ask#39|Timeout|return resp.status_code, resp.json()
Issue-Commit: aa2091dda4cbd2ff69401ecdce8268fdf5b203f5

# appsync__cognito-idp__lambda: @aws_iam and @aws_lambda per-field directive authorization never answers — both checks time out at 60s

> _Note: this issue was identified against the code base at commit `aa2091dda4cbd2ff69401ecdce8268fdf5b203f5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateGraphqlApi

## Description
Cause 1 of 1: a GraphQL API created with additionalAuthenticationProviders (AWS_LAMBDA + AMAZON_COGNITO_USER_POOLS) never answers a request against a field carrying an auth directive, so neither the @aws_iam refusal path nor the @aws_lambda resolverContext path can be exercised. Failing check ids for this cause: appsync__cognito-idp__lambda.iam-directive-field-rejects-lambda-and-user-pool-callers, appsync__cognito-idp__lambda.lambda-directive-field-answers-authorizer-resolver-context.

NOTE: the open issue 20261127T155934Z-appsync-cognito-idp-lambda-all-three-directive-authorization.md describes the same family of hangs and lists these two check ids in its Issue-Trace-Ids, but the replay report does NOT mark either of these two checks as OWNED by it (only user-pools-directive-field-answers-pool-user-identity is owned), so its replay keys no longer bind them. Filing here so these two surviving checks are carried by an issue; a fixer should treat this as the same root-cause area as that issue.

AWS: Smithy (appsync) CreateGraphqlApi accepts authenticationType plus additionalAuthenticationProviders (AWS_LAMBDA with lambdaAuthorizerConfig.authorizerUri/authorizerResultTtlInSeconds, AMAZON_COGNITO_USER_POOLS with userPoolConfig.userPoolId/awsRegion); errors are modeled as BadRequestException/UnauthorizedException (401)/InternalFailureException (500) — the control plane and the published GRAPHQL endpoint always answer. For the data plane the model says nothing about per-field directives, so: recorded behavior only. The recordings show that a POST to the published GRAPHQL endpoint always returns promptly, and that per-field authorization is expressed in the body, not by withholding a response: a caller authenticated under one mode reading a field restricted to a different mode gets HTTP 200 with the field nulled and exactly one entry in `errors` whose errorType is the fixed text `Unauthorized`, whose path is the single requested field name, and whose message is the template `Not Authorized to access <fieldName> on type <typeName>` — `Not Authorized to access` and `on type` are fixed text, `<fieldName>` and `<typeName>` come from the request's query (e.g. the field `ledger`/`plain`/`badge` on type `Query`). A token the Lambda authorizer refuses (isAuthorized false) is answered HTTP 401 with no `data` and one error whose errorType is the fixed text `UnauthorizedException` and whose message is the fixed text `You are not authorized to make this call.`. A caller reading a field its own mode owns gets HTTP 200 with the resolver's value — the authorizer's resolverContext value for an @aws_lambda field, the pool user's username for an @aws_cognito_user_pools field, the resolver literal for an @aws_iam field read over SigV4.

Emulator: both checks end with `Error: Check timed out after 60.0s`. No HTTP status, no error code and no body is produced for any of the GraphQL POSTs, so the emulator never settles the request: neither the happy-path read nor the directive refusal nor the 401 for a refused authorizer token is ever delivered. Hypothesis: the per-field authorization path for additionalAuthenticationProviders blocks (e.g. the Lambda-authorizer invocation or the user-pool token verification it performs per field never completes) instead of returning a response.

Why: a client that issues a GraphQL request to an API with additional authentication providers hangs indefinitely. It receives neither the data it is entitled to, nor the `Unauthorized` per-field denial that tells it the field is outside its auth mode, nor the 401 `UnauthorizedException` that tells it its token was refused — there is no status to branch on and nothing to retry, so SDK and browser clients stall until their own socket timeout.

Fix: the GraphQL data-plane request handler and its per-field auth-directive evaluation for additionalAuthenticationProviders (the AWS_LAMBDA authorizer invocation and the AMAZON_COGNITO_USER_POOLS token verification), plus the serializer that emits the per-field `errors` entries and the 401 refusal — that path must always answer, never block.

Traces: appsync__cognito-idp__lambda.iam-directive-field-rejects-lambda-and-user-pool-callers (SigV4 read of the @aws_iam field, then the Lambda-authorized and user-pool callers' refused reads of it), appsync__cognito-idp__lambda.lambda-directive-field-answers-authorizer-resolver-context (Lambda-authorized read of the @aws_lambda field, the unmarked IAM-default field's refusal, the user-pool token's refusal, and the 401 for a token the authorizer refuses).

## Evidence
Both failing checks under the `### appsync__cognito-idp__lambda` heading report only:
  [mismatch] appsync__cognito-idp__lambda.iam-directive-field-rejects-lambda-and-user-pool-callers — Error: Check timed out after 60.0s
  [mismatch] appsync__cognito-idp__lambda.lambda-directive-field-answers-authorizer-resolver-context — Error: Check timed out after 60.0s
Service pass rate: appsync__cognito-idp__lambda 0/3 (0%).

Expected (AWS, per the recordings):
  - GET of an @aws_lambda field with an accepted authorizer token -> HTTP 200, {"data": {"badge": "<resolverContext holder>"}}
  - read of a field restricted to another auth mode -> HTTP 200, data has the field null, errors == [{errorType: "Unauthorized", message: "Not Authorized to access <fieldName> on type Query", path: ["<fieldName>"]}]
  - read with a token the Lambda authorizer refuses -> HTTP 401, no data, errors == [{errorType: "UnauthorizedException", message: "You are not authorized to make this call."}]

Actual (emulator): no response at all within the 60s check budget for any of those requests; the check is killed before any assertion runs.

## Steps to Reproduce
1. Create an IAM role trusted by lambda.amazonaws.com and a Lambda function that returns {"isAuthorized": True, "resolverContext": {"holder": token[6:]}} for tokens prefixed allow-/pass- and {"isAuthorized": False} otherwise; wait for it to go Active.
2. Create a Cognito user pool + app client with ALLOW_ADMIN_USER_PASSWORD_AUTH, create and confirm a user, and mint an IdToken via AdminInitiateAuth.
3. CreateGraphqlApi with authenticationType=AWS_IAM and additionalAuthenticationProviders = [{AWS_LAMBDA, lambdaAuthorizerConfig:{authorizerUri: fn_arn, authorizerResultTtlInSeconds: 0}}, {AMAZON_COGNITO_USER_POOLS, userPoolConfig:{userPoolId, awsRegion}}]; AddPermission on the function for appsync.amazonaws.com.
4. StartSchemaCreation with a schema whose Query fields are marked @aws_iam, @aws_lambda and @aws_cognito_user_pools (plus one unmarked field); poll GetSchemaCreationStatus to SUCCESS; CreateDataSource type=NONE and a CreateResolver per field.
5. POST to the api's uris.GRAPHQL: (a) `query { ledger }` with SigV4, (b) `query { badge }` with Authorization: allow-<holder>, (c) `query { ledger }` with that Lambda token, (d) `query { ledger }` with the pool IdToken, (e) `query { badge }` with Authorization: stop-<holder>.
6. Every POST hangs; the check is killed at 60s with no HTTP response. Re-replay the two checks in trace_ids to confirm a fix.
