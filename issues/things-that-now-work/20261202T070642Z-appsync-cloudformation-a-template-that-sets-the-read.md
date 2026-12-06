Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: appsync__cloudformation.deploy-appsync-api-key-template-sets-read-only-api-key-id-rejected
Issue-Key: appsync__cloudformation.deploy-appsync-api-key-template-sets-read-only-api-key-id-rejected|run#18|AssertionError|assert stack["StackStatus"] == "UPDATE_ROLLBACK_COMPLETE", (
Issue-Commit: 7898aa9cd63821ecb0bd6e42995b23e094e72f50

# appsync__cloudformation: a template that sets the read-only ApiKeyId of AWS::AppSync::ApiKey is accepted — the update settles UPDATE_COMPLETE instead of failing the resource and rolling back

> _Note: this issue was identified against the code base at commit `7898aa9cd63821ecb0bd6e42995b23e094e72f50`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
UpdateStack

## Description
One net-new cause in the CloudFormation deployment of AppSync API keys.

Cause 1 of 1: the read-only ApiKeyId property of AWS::AppSync::ApiKey is silently accepted on an UpdateStack, so a template CloudFormation refuses is deployed successfully.

AWS: ApiKeyId of AWS::AppSync::ApiKey is a read-only attribute of the resource — it is the id the service mints and is readable only through Fn::GetAtt (<logical-id>.ApiKeyId). Smithy corroborates that the id is service-assigned and not client-settable: CreateApiKey's input is only {apiId (httpLabel, required), description, expires} — there is no member that names the key id — and UpdateApiKey takes the existing id solely as the {id} URI label of POST /v1/apis/{apiId}/apikeys/{id}. Per the recording, an UpdateStack whose AWS::AppSync::ApiKey Properties carry ApiKeyId (alongside a changed Description) is accepted by UpdateStack itself but then fails the resource: the stack reaches the terminal status UPDATE_ROLLBACK_COMPLETE, the stack events contain an UPDATE_FAILED event for that resource's logical id (the check's own resource is logical id AccessKey; the logical id is a value from the request, the status string UPDATE_FAILED is the fixed part), and the rollback leaves the previously minted key untouched — Fn::GetAtt ApiKeyId still resolves to the original id and ListApiKeys still shows that one key with its original description. The identical update with ApiKeyId removed applies in place (UPDATE_COMPLETE), keeps the same key id and only changes the description, which proves the refusal is specifically about the read-only property and not about the description change.

Emulator: the same update settles UPDATE_COMPLETE. The replay reports `update setting ApiKeyId ended 'UPDATE_COMPLETE'; failed events []; outputs key id changed: False` — no resource-level *_FAILED event is recorded at all, so the forged ApiKeyId is simply dropped and the stack is reported as a successful update.

Note the already-resolved issue 20261127T155934Z-appsync-cloudformation-5-net-new-causes-appsync-event.md, whose Cause 1 required read-only properties of AWS::AppSync::{ChannelNamespace,DataSource,Api} (ChannelNamespaceArn / DataSourceArn / ApiId) to be ignored rather than rejected. That fix does not cover this resource: for AWS::AppSync::ApiKey the recorded AWS behavior is the opposite — the read-only ApiKeyId makes the resource update FAIL and the stack roll back. The per-resource schema must decide this, not one blanket 'ignore every read-only property' rule.

Why: a client gets a false success verdict. CloudFormation tells it the template it wrote was applied, while the value it declared for ApiKeyId was never honoured; drift detection, change sets and any downstream automation that keys off UPDATE_COMPLETE proceed on a template AWS would have rejected, and the client never learns its template is invalid until it is run against AWS.

Fix: the AWS::AppSync::ApiKey resource provider's property validation / update path in the CloudFormation resource-schema layer — ApiKeyId (like Arn) must be declared read-only for this resource and its presence in Properties must fail the resource update (emitting the resource UPDATE_FAILED event and driving the stack to UPDATE_ROLLBACK_COMPLETE), while the rollback leaves the minted key and its description unchanged.

Traces: appsync__cloudformation.deploy-appsync-api-key-template-sets-read-only-api-key-id-rejected

## Evidence
Failing check appsync__cloudformation.deploy-appsync-api-key-template-sets-read-only-api-key-id-rejected:

Expected (AWS): after UpdateStack with AWS::AppSync::ApiKey Properties {ApiId: GetAtt Gql.ApiId, Description: 'second', ApiKeyId: '<forged well-formed da2- id>'} — stack StackStatus == 'UPDATE_ROLLBACK_COMPLETE'; DescribeStackEvents contains (<ApiKey logical id>, 'UPDATE_FAILED'); Outputs KeyId still the originally minted key id; ListApiKeys still {<minted id>: 'first'}.

Actual (emulator): AssertionError at check line 151 — "update setting ApiKeyId ended 'UPDATE_COMPLETE'; failed events []; outputs key id changed: False". The stack reported a successful update, and no resource event ending in _FAILED was recorded.

## Steps to Reproduce
1) CreateStack with AWS::AppSync::GraphQLApi (AuthenticationType API_KEY) + AWS::AppSync::GraphQLSchema + AWS::AppSync::ApiKey {ApiId: Fn::GetAtt [Gql, ApiId], Description: 'first'}, with Outputs ApiId, Fn::GetAtt [AccessKey, Arn] and Fn::GetAtt [AccessKey, ApiKeyId]; wait for CREATE_COMPLETE.
2) UpdateStack with the same template but the ApiKey Properties changed to Description: 'second' plus the read-only ApiKeyId set to a well-formed id the service never minted (e.g. a 'da2-' prefixed value).
3) Poll DescribeStacks until the stack leaves *_IN_PROGRESS: expected UPDATE_ROLLBACK_COMPLETE with an UPDATE_FAILED event for the ApiKey resource; observed UPDATE_COMPLETE with no failed events.
4) Re-run the identical update with ApiKeyId omitted: this one must settle UPDATE_COMPLETE, keep the same key id and change only the description (ListApiKeys -> {<minted id>: 'second'}).
Replay the check in trace_ids.
