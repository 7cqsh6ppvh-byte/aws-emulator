Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: appsync__cognito-idp__lambda.iam-directive-field-rejects-lambda-and-user-pool-callers
Issue-Key: appsync__cognito-idp__lambda.iam-directive-field-rejects-lambda-and-user-pool-callers|_send#43|Timeout|return resp.status_code, resp.json()
Issue-Commit: 5017cea16dca06bfe28405f03dafcc775cc5d1cc

# appsync: a multi-provider GraphQL API never answers a field-level @aws_iam directive query — the data plane hangs past the check window

> _Note: this issue was identified against the code base at commit `5017cea16dca06bfe28405f03dafcc775cc5d1cc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GraphQL (AppSync GraphQL data-plane POST)

## Description
Cause 1 of 1: on a GraphQL API with AWS_IAM as the default authorization mode and AWS_LAMBDA plus AMAZON_COGNITO_USER_POOLS as additional providers, a POST to the published GraphQL endpoint never answers, so the field-level @aws_iam directive's authorization outcome is never produced. The check is cut off at its 60 s cap without grading.

AWS: a schema field annotated @aws_iam is readable only by a SigV4 (AWS_IAM) caller. For a caller authorized by the Lambda authorizer or by a Cognito user pool, AppSync answers HTTP 200 with the field resolved to null and exactly one entry in the `errors` envelope: errorType `Unauthorized` and message `Not Authorized to access <field> on type <Type>` — the fixed text is `Not Authorized to access ` / ` on type `, with the field name and type name taken from the query document (here the `ledger` field on `Query`). Each caller's own mode's field still resolves normally in the same request shape: the @aws_lambda field returns the authorizer's resolverContext value and the @aws_cognito_user_pools field returns the pool user's username. The SigV4 caller reads the @aws_iam field successfully. (Model note: the GraphQL data-plane POST is not a modelled Smithy operation; the directive semantics and refusal wording are AWS-documented behaviour, and the same wording is the requirement recorded in the resolved issue 20261118T202853Z-appsync-2-net-new-causes-util-unauthorized-denial.md.)

Emulator: the request never completes. Replay detail is `Error: Check timed out after 60.0s`; the check's own read helper retries with a 180 s budget, so no answer at all was observed within the window. No status, no errorType and no message were produced, so the per-field authorization contract is entirely unobservable.

Why: a client relying on field-level @aws_* directives to keep an AWS_IAM-only field away from end-user callers gets no answer rather than a 200-with-Unauthorized. Requests hang instead of being refused, which both breaks the documented deny path and makes the API unusable under any of the three providers.

Fix: the appsync GraphQL data plane — the request path that resolves the caller's authorization mode against a multi-provider API and evaluates per-field @aws_iam/@aws_lambda/@aws_cognito_user_pools directives before dispatching the resolver, and whatever in that path never returns a response.

Traces: the failing check below. Open issues 20261128T060818Z-appsync-cognito-idp-lambda-the-aws-iam-directive.md, 20261127T155934Z-appsync-cognito-idp-lambda-all-three-directive-authorization.md, 20261129T182638Z-appsync-cognito-idp-lambda-appsync-aws-lambda-directive-field-lambda-authorizer-graphql.md and 20261129T145516Z-appsync-cognito-idp-lambda-a-aws-cognito-user.md describe neighbouring directive-authorization failures, but the replay report does not mark this check as owned by any of them, so it is filed and they are named here for cross-reference.

## Evidence
Expected (AWS): POST of `query { ledger }` to the API's GraphQL URI answers 200. With SigV4 headers: data.ledger is the resolver's value and no `errors`. With the Lambda authorizer's `allow-<holder>` token, or with a user-pool ID token: data.ledger is null and `errors` carries exactly one entry with errorType `Unauthorized` and message `Not Authorized to access ledger on type Query`; the same request's @aws_lambda field (`badge`) returns the authorizer resolverContext holder and the @aws_cognito_user_pools field (`member`) returns the pool username.

Actual (emulator): no response is produced for any of the three callers. Replay detail: `Error: Check timed out after 60.0s`.

## Steps to Reproduce
1. CreateGraphqlApi with authenticationType AWS_IAM and additionalAuthenticationProviders AWS_LAMBDA (pointing at an authorizer function that returns {"isAuthorized": true, "resolverContext": {"holder": ...}, "ttlOverride": 0} for tokens beginning `allow-`, false otherwise) and AMAZON_COGNITO_USER_POOLS (a Cognito user pool).
2. StartSchemaCreation with `type Query { ledger: String @aws_iam  badge: String @aws_lambda  member: String @aws_cognito_user_pools }`; create a NONE data source and unit resolvers returning a constant for `ledger`, $ctx.identity.resolverContext.holder for `badge` and $ctx.identity.username for `member`.
3. POST `query { ledger }` to the API's GraphQL URI three times: once with SigV4 headers for service `appsync`, once with the Lambda authorizer token header, once with a user-pool ID token.
Observed: no response arrives; the check is killed at 60 s with no graded answer.
