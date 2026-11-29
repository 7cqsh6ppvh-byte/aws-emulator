Issue-Severity: LOW
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: appsync__cloudformation.deploy-appsync-apicache-cfn-round-trip-and-delete
Issue-Key: appsync|GetApiCache|NotFoundException
Issue-Commit: 631d3efe0a51cfb245a792593992c203bf9758fd

# GetApiCache after the cache is deleted returns the "has been deleted" wording instead of AWS's "doesn't exist" message

> _Note: this issue was identified against the code base at commit `631d3efe0a51cfb245a792593992c203bf9758fd`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetApiCache

## Description
Cause 1 of 1: the NotFoundException message for GetApiCache on an API whose cache was removed (here by deleting the AWS::AppSync::ApiCache resource with its stack) does not match AWS's wording.

AWS: Smithy (appsync): GetApiCache (GET /v1/apis/{apiId}/ApiCaches) declares NotFoundException (client, HTTP 404) whose payload is a free-form message, so the text is recorded behavior only. The recording shows the fixed text "Unable to get the cache as it doesn't exist, please create the cache first." with code NotFoundException — the message carries no per-request values, it is fixed text for this error class, and AWS does not distinguish "never created" from "deleted".

Emulator: answers code NotFoundException with "Unable to get the cache as it has been deleted, please re-create the cache." — a second, invented wording for the deleted case.

Why: clients that branch on the message (AppSync's own console/CDK flows and any cache-teardown assertion) see a message AWS never sends; retry/recreate logic keyed on the documented text does not fire, and a client cannot rely on one wording for "no cache".

Fix: the GetApiCache handler's not-found branch in the AppSync service — one message for an absent cache, matching AWS's text.

Traces: appsync__cloudformation.deploy-appsync-apicache-cfn-round-trip-and-delete.

## Evidence
deploy-appsync-apicache-cfn-round-trip-and-delete — AssertionError: expected ('NotFoundException', "Unable to get the cache as it doesn't exist, please create the cache first."), got ('NotFoundException', 'Unable to get the cache as it has been deleted, please re-create the cache.')

## Steps to Reproduce
1. Deploy a stack with an AWS::AppSync::GraphQLApi and an AWS::AppSync::ApiCache; wait for CREATE_COMPLETE.
2. DeleteStack and wait for DELETE_COMPLETE.
3. Call appsync GetApiCache(apiId=<api id>): the error code is NotFoundException in both AWS and the emulator, but the message differs from "Unable to get the cache as it doesn't exist, please create the cache first."
