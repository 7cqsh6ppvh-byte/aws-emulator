Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: appsync__cognito-idp__lambda.user-pools-directive-field-answers-pool-user-identity
Issue-Key: appsync__cognito-idp__lambda.user-pools-directive-field-answers-pool-user-identity|_poll#34|Timeout|result = read()
Issue-Commit: 9e4c1f58b904a770603b3f339074b550a80833b5

# appsync__cognito-idp__lambda: a @aws_cognito_user_pools field never answers a pool user's ID token — the GraphQL request hangs past 60s

> _Note: this issue was identified against the code base at commit `9e4c1f58b904a770603b3f339074b550a80833b5`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateGraphqlApi

## Description
Related open issue: 20261127T155934Z-appsync-cognito-idp-lambda-all-three-directive-authorization.md names this same check in its prose, but the replay suite does NOT report this check as OWNED by it (its replay key does not match), so it is filed here as its own work item; a triager may merge the two.

Cause 1 of 1: per-field auth-directive evaluation on an API with additionalAuthenticationProviders never answers.
Failing check ids for this cause: appsync__cognito-idp__lambda.user-pools-directive-field-answers-pool-user-identity

AWS: Smithy (services/service-com-amazonaws-appsync-awsdeepdishcontrolplaneservice) models CreateGraphqlApi with POST /v1/apis, required authenticationType (AuthenticationType enum) plus optional additionalAuthenticationProviders (list of AdditionalAuthenticationProvider, each carrying userPoolConfig / lambdaAuthorizerConfig), and StartSchemaCreation with POST /v1/apis/{apiId}/schemacreation returning a SchemaStatus enum. For the data-plane behaviour the model says nothing — recorded behavior only: on real AWS, an API whose primary mode is AWS_IAM and whose additionalAuthenticationProviders include AMAZON_COGNITO_USER_POOLS and AWS_LAMBDA answers every GraphQL POST promptly, with HTTP 200 in all three recorded cases: (a) a field marked @aws_cognito_user_pools queried with that pool's ID token returns 200 with {"data": {"<field>": "<username>|<sub>"}} — the username and sub values come from the request's token and the pool's state, they are not fixed text; (b) an unmarked field (falling back to the API's primary AWS_IAM mode) queried with that same pool token returns 200 with data {"<field>": null} and exactly one error whose errorType is "Unauthorized", whose message is the fixed template "Not Authorized to access <fieldName> on type <typeName>" (only <fieldName> and <typeName> come from the request's query) and whose path is ["<fieldName>"]; (c) the @aws_cognito_user_pools field queried with a Lambda-authorizer token returns 200 with data {"<field>": null} and the same "Unauthorized" / "Not Authorized to access <fieldName> on type <typeName>" error. Also recorded: GetSchemaCreationStatus leaves PROCESSING and reports SUCCESS.

Emulator: the check never completes — the replay reports only "Error: Check timed out after 60.0s". The check's own waits are bounded polls (budget 180s) that return on the first satisfying answer, so a faithful emulator finishes this check in a few seconds; here one of the polled conditions is never satisfied, so no status, errorType or message was ever produced. The polled conditions, in order, are: GetSchemaCreationStatus leaving PROCESSING/NOT_APPLICABLE, then the @aws_cognito_user_pools field POST answering 200 with a "data" key, then the same field answering 200 with an "errors" key for the Lambda-authorizer caller. Hypothesis: the multi-provider per-field authorization path (choosing the provider for a field directive, and the Cognito/Lambda authorizer call it makes) blocks instead of answering, so the request never returns.

Why: a client that issues a GraphQL request against an AppSync API configured with additionalAuthenticationProviders gets neither data nor a denial — the connection hangs, so there is no status code and no error code to branch on and nothing to retry. Per-field authorization (@aws_cognito_user_pools, @aws_iam, @aws_lambda) is therefore unusable, and SDK calls block until the caller's own socket timeout.

Fix: the GraphQL data-plane request path for an API with additionalAuthenticationProviders — the per-field auth-directive evaluation and the provider resolution (Cognito user-pool token verification and the Lambda authorizer invocation) it drives. It must always answer: 200 with data for an authorized field, and 200 with data null plus one "Unauthorized" error per denied field.

Traces: appsync__cognito-idp__lambda.user-pools-directive-field-answers-pool-user-identity (replay to confirm; the two sibling directive checks under the same heading are already carried by the related issue named above).

## Evidence
Suite report, heading `### appsync__cognito-idp__lambda`:

  #### [mismatch] appsync__cognito-idp__lambda.user-pools-directive-field-answers-pool-user-identity
  Error: Check timed out after 60.0s

Service pass rate: appsync__cognito-idp__lambda 0/3 (0%) 3 failed. No HTTP status, error code or response body was produced for this check at all — the emulator never answered.

Expected (recorded AWS behaviour asserted by the check):
  - query { member } with the pool user's ID token -> HTTP 200, body {"data": {"member": "<username>|<sub>"}}
  - query { plain } with the same token -> HTTP 200, data {"plain": null}, errors [("Unauthorized", "Not Authorized to access plain on type Query", ["plain"])]
  - query { member } with a Lambda-authorizer token -> HTTP 200, data {"member": null}, errors [("Unauthorized", "Not Authorized to access member on type Query", ["member"])]
(the fixed text is "Not Authorized to access " + field + " on type " + type; username/sub/field/type are values from the request and pool state)

Actual: no response — the check's bounded polls never saw a satisfying answer and the check was cut off at the 60s budget.

## Steps to Reproduce
1. Create an IAM role trusted by lambda.amazonaws.com and a python3.13 Lambda authorizer function returning {"isAuthorized": token.startswith("grant-"), "ttlOverride": 0}; wait for function_active_v2.
2. CreateUserPool + CreateUserPoolClient (ALLOW_ADMIN_USER_PASSWORD_AUTH), AdminCreateUser + AdminSetUserPassword(Permanent=true), then AdminInitiateAuth(ADMIN_USER_PASSWORD_AUTH) to obtain an ID token; note the user's sub from AdminGetUser.
3. CreateGraphqlApi with authenticationType=AWS_IAM and additionalAuthenticationProviders=[{AMAZON_COGNITO_USER_POOLS, userPoolConfig}, {AWS_LAMBDA, lambdaAuthorizerConfig{authorizerUri, authorizerResultTtlInSeconds:0}}]; Lambda AddPermission for principal appsync.amazonaws.com scoped to the API ARN.
4. StartSchemaCreation with `type Query { member: String @aws_cognito_user_pools  plain: String }` and poll GetSchemaCreationStatus until it leaves PROCESSING (expect SUCCESS).
5. CreateDataSource(type=NONE) and CreateResolver for both fields with request template {"version":"2018-05-29","payload":{}} and response templates $util.toJson("${ctx.identity.username}|${ctx.identity.sub}") and "plain".
6. POST {"query":"query { member }"} to the API's GRAPHQL URI with Authorization: <ID token>. Expect HTTP 200 with the username|sub data; observe the request never answers.
7. Repeat with query { plain } and the same token, and with query { member } and Authorization: grant-<anything>, expecting the 200 + "Unauthorized" / "Not Authorized to access <field> on type Query" shapes.
Replay: appsync__cognito-idp__lambda.user-pools-directive-field-answers-pool-user-identity
