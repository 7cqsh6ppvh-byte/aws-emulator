Issue-Source: trace-sweep-divergence
Issue-Trace: chime-sdk-messaging-channel-flow-create-with-uninvokable-lambda-rejected
Issue-Step: task#5
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: chime-sdk-messaging-channel-flow-create-with-uninvokable-lambda-rejected chime-sdk-messaging-list-sub-channels-on-standard-channel-rejected
Issue-Shape-Id: com.amazonaws.chimesdkmessaging#ChimeMessagingService
Issue-Key: chime-sdk-messaging|DescribeChannelFlow|4xx->4xx|$.Message
Issue-Key: chime-sdk-messaging|ListSubChannels|4xx->2xx|$.Code
Issue-Key: chime-sdk-messaging|ListSubChannels|4xx->2xx|$.Message
Issue-Key: chime-sdk-messaging|ListSubChannels|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: chime-sdk-messaging|ListSubChannels|4xx->2xx|status
Issue-Commit: 0afab37b3305ac228de7541d98ec2d8d06084f33

# chime-sdk-messaging: 2 net-new causes — channel-resource ForbiddenException refusals carry the generic access-denied sentence or are not served at all

> _Note: this issue was identified against the code base at commit `0afab37b3305ac228de7541d98ec2d8d06084f33`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeChannelFlow

## Description
Two net-new root causes in the chime-sdk-messaging emulator's HTTP 403 ForbiddenException channel for channel-scoped resource reads. Both are about the refusal AWS owes when the ARN in the request names a channel resource the caller may not read (or a channel that is the wrong KIND of channel): the emulator either serves the generic account-level access sentence in place of AWS's per-condition wording, or serves no refusal at all. No open issue carries either replay key: the chime-sdk-messaging issues currently open are scaffold-stub issues (BatchCreateChannelMembership, GetMessagingStreamingConfigurations, ListChannelsModeratedByAppInstanceUser, DescribeChannelMembershipForAppInstanceUser) and the behavioral bundle 20261204T071905Z-chime-sdk-messaging-2-net-new-causes-batchcreatechannelmembership.md (BatchCreateChannelMembership per-entry Errors, and GetChannelMembershipPreferences on an elastic channel) — neither covers DescribeChannelFlow nor ListSubChannels.

Cause 1 of 2: DescribeChannelFlow refuses an unresolvable ChannelFlowArn with the generic insufficient-access sentence instead of AWS's invalid-App-Instance-ARN sentence.
AWS: Smithy — DescribeChannelFlow, GET /channel-flows/{ChannelFlowArn}, input ChannelFlowArn target ChimeArn @required @httpLabel (@length 5..1600, @pattern ^arn:...); modeled errors BadRequestException(400), ForbiddenException(403), ThrottledClientException(429), UnauthorizedClientException(401), ServiceFailureException(500), ServiceUnavailableException(503) — notably NO NotFoundException, so an ARN that resolves to no channel flow is answered on the ForbiddenException channel. ForbiddenException members are Code (enum com.amazonaws.chimesdkmessaging#ErrorCode, which includes 'Forbidden') and Message. Recorded behavior only for the sentence: a well-formed channel-flow ARN that names no channel flow the caller can read (one never created — e.g. because its CreateChannelFlow was itself rejected — one deleted, or one held under another app instance) is refused with HTTP 403, Code 'Forbidden' and Message 'An invalid App Instance ARN was supplied for the input parameter.' That whole sentence is FIXED text: it interpolates no ARN, id, name or limit from the request or from state, so nothing in it is a per-run value.
Emulator: the status (403) and Code ('Forbidden') are right, but the Message is the service's generic access sentence 'You do not have sufficient access to perform this action.' — the refusal is minted in the DescribeChannelFlow handler from whatever sentence the channel-flow lookup hands back (services/service-com-amazonaws-chimesdkmessaging-chimemessagingservice/src/ops/describe_channel_flow.rs:174-187 maps store.resolve_channel_flow's message straight into ForbiddenException.message), i.e. the unresolved-channel-flow condition shares the generic insufficient-access wording rather than owning its own.
Why: a client cannot tell the two conditions apart. 'You do not have sufficient access to perform this action.' reads as an authorization problem for a channel flow that exists, so a caller retries with different credentials, surfaces a permissions error to its user, or escalates to an IAM/app-instance-admin path, when AWS is in fact telling it the ARN it supplied does not resolve and must be corrected. Error-message matching in SDK retry/branching logic and in test fixtures keyed on AWS's sentence therefore takes the wrong branch.
Fix: the DescribeChannelFlow handler's refusal construction (its 403 ForbiddenException path) — the unresolvable-channel-flow condition must carry its own fixed sentence instead of forwarding the shared insufficient-access sentence from the channel-flow resolver in state; the genuinely-unauthorized case must keep the generic sentence.
Traces: chime-sdk-messaging-channel-flow-create-with-uninvokable-lambda-rejected#task#5.

Cause 2 of 2: ListSubChannels answers HTTP 200 with an empty listing for a non-elastic (standard) channel instead of refusing it.
AWS: Smithy — ListSubChannels, GET /channels/{ChannelArn}/subchannels, documented 'Lists all the SubChannels in an elastic channel when given a channel ID. Available only to the app instance admins and channel moderators of elastic channels.'; input ChannelArn (ChimeArn, @required, @httpLabel) documented 'The ARN of elastic channel', ChimeBearer header x-amz-chime-bearer @required; modeled errors include ForbiddenException(403). Recorded behavior only for the wording: a ChannelArn that resolves to a channel created WITHOUT an ElasticChannelConfiguration is a refusal, not an empty page — HTTP 403 with body Code 'Forbidden', Message 'The Channel ARN supplied is not an Elastic Channel.' and the x-amzn-errortype header the ForbiddenException shape binds. The sentence is entirely fixed text; it does not quote the supplied ARN, so no part of it comes from the request or from state.
Emulator: the precondition is never weighed. The handler resolves the channel, checks app-instance-admin/moderator access, and then pages channel.sub_channels — which is empty for a standard channel — so the call returns HTTP 200 with ChannelArn and SubChannels: [] and no Code, no Message and no x-amzn-errortype header (services/service-com-amazonaws-chimesdkmessaging-chimemessagingservice/src/ops/list_sub_channels.rs:209-264; the module doc at lines 15-16 states the empty-listing behavior as intended, so this is a design-level omission, not a dropped branch).
Why: a success with an empty list is indistinguishable from an elastic channel that currently has no sub-channels, so a client treats a standard channel as a valid but idle elastic one: it will show a zero sub-channel count, drive sub-channel placement/paging logic over a channel that can never have sub-channels, and never surface the documented 403 that tells it the channel is the wrong kind. Code that branches on the refusal to fall back to the non-elastic membership APIs never takes that branch.
Fix: the ListSubChannels handler's precondition check — after the channel is resolved (and alongside the existing admin/moderator decision), a channel whose stored record carries no elastic configuration must be refused with the modeled ForbiddenException carrying Code 'Forbidden' and that fixed sentence, before any sub-channel page is built; elastic channels must keep the current paging behavior.
Traces: chime-sdk-messaging-list-sub-channels-on-standard-channel-rejected#task#6.

## Evidence
Replay of trace set simparity-wire-aws-v1 against the emulator built from this checkout (emulator_up=true, 240 steps, 230 passed, 10 mismatched, 2 divergence clusters — both of them these).

Cause 1 — DescribeChannelFlow, fixture chime-sdk-messaging-channel-flow-create-with-uninvokable-lambda-rejected, step task#5 (divergence_key service=chime-sdk-messaging|DescribeChannelFlow|status=403->403|keys=$.Message):
  expected: HTTP 403, $.Code 'Forbidden', $.Message 'An invalid App Instance ARN was supplied for the input parameter.'
  actual:   HTTP 403, $.Code 'Forbidden', $.Message 'You do not have sufficient access to perform this action.'
  replay detail: "$.Message: value_mismatch (expected 'An invalid App Instance ARN was supplied for the input parameter.', got 'You do not have sufficient access to perform this action.')"
  Status and Code already agree; the ONLY divergence is the sentence, and both sentences are fixed text with no request- or run-derived parts, so this is a straight wording defect and not a per-run value difference.

Cause 2 — ListSubChannels, fixture chime-sdk-messaging-list-sub-channels-on-standard-channel-rejected, step task#6 (divergence_key service=chime-sdk-messaging|ListSubChannels|status=403->200|keys=$.Code,$.Message,$headers.x-amzn-errortype,status):
  expected: HTTP 403, $.Code 'Forbidden', $.Message 'The Channel ARN supplied is not an Elastic Channel.', and the x-amzn-errortype response header present (shape asserted, value not).
  actual:   HTTP 200, $.Code absent, $.Message absent, x-amzn-errortype absent — a success body carrying the channel ARN and an empty SubChannels list.
  replay detail: "status: expected 403, got 200 / $.Code: missing (expected 'Forbidden', got None) / $.Message: missing (expected 'The Channel ARN supplied is not an Elastic Channel.', got None) / $headers.x-amzn-errortype: missing (expected '<shaped-not-asserted>', got None)"

Source corroboration (why these are emulator defects, not fixture artifacts): describe_channel_flow.rs forwards the resolver's shared sentence into the 403; list_sub_channels.rs contains no elastic-configuration precondition at all between resolve_channel and the paging block.

## Steps to Reproduce
Cause 1 (DescribeChannelFlow):
1. Boot the emulator from this checkout and replay fixture chime-sdk-messaging-channel-flow-create-with-uninvokable-lambda-rejected; step task#5 is the DescribeChannelFlow call.
2. By hand: chime-sdk-identity CreateAppInstance, then chime-sdk-messaging CreateChannelFlow with a Processor whose Lambda cannot be invoked so the flow is NOT created (any well-formed channel-flow ARN that was never created, or one just deleted, reproduces it equally).
3. Call DescribeChannelFlow with that ChannelFlowArn.
4. Observe HTTP 403 / Code 'Forbidden' / Message 'You do not have sufficient access to perform this action.'. Expected Message: 'An invalid App Instance ARN was supplied for the input parameter.' (fixed text, nothing interpolated). A caller that genuinely lacks access to an existing flow must still get the insufficient-access sentence.

Cause 2 (ListSubChannels):
1. Boot the emulator and replay fixture chime-sdk-messaging-list-sub-channels-on-standard-channel-rejected; step task#6 is the ListSubChannels call.
2. By hand: CreateAppInstance and an AppInstanceUser that administers it (or moderates the channel); CreateChannel WITHOUT any ElasticChannelConfiguration.
3. Call ListSubChannels(ChannelArn=<that standard channel>, x-amz-chime-bearer=<the admin/moderator>).
4. Observe HTTP 200 with SubChannels: []. Expected HTTP 403 with Code 'Forbidden', Message 'The Channel ARN supplied is not an Elastic Channel.' and the x-amzn-errortype header present.
5. Regression check: the same call against a channel created WITH ElasticChannelConfiguration must still return 200 and page its sub-channels, and the existing non-admin/non-moderator refusal must keep its own insufficient-access sentence.
