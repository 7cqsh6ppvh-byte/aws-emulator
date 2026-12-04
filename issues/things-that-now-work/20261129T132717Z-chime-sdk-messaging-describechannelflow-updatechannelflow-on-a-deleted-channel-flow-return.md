Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: chime-sdk-messaging.list-channel-flows-reflects-update-and-delete
Issue-Shape-Id: com.amazonaws.chimesdkmessaging#ChimeMessagingService
Issue-Key: chime-sdk-messaging.list-channel-flows-reflects-update-and-delete|run#32|AssertionError|assert got == ("ForbiddenException", _DENIED), (
Issue-Commit: 75be77e0b4bbfe92b027c920d2ee311766ebe31c

# DescribeChannelFlow/UpdateChannelFlow on a deleted channel flow return the App-Instance-ARN sentence instead of AWS's insufficient-access ForbiddenException message

> _Note: this issue was identified against the code base at commit `75be77e0b4bbfe92b027c920d2ee311766ebe31c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeChannelFlow

## Description
One net-new root cause in the Chime SDK messaging emulator's channel-flow resolution path.

Cause 1 of 1: after DeleteChannelFlow, a later DescribeChannelFlow (and the identical UpdateChannelFlow) on that flow ARN is refused with the correct error class and status but with the WRONG message — the emulator emits the "invalid App Instance ARN" input-validation sentence for what is actually an access/resolution refusal.

AWS: Smithy models DescribeChannelFlow with a single required @httpLabel member ChannelFlowArn (target ChimeArn, @length 5..1600, pattern ^arn:[a-z0-9-\.]{1,63}:[a-z0-9-\.]{0,63}:[a-z0-9-\.]{0,63}:[a-z0-9-\.]{0,63}:[^/].{0,1023}$) and declares BadRequestException(400), ForbiddenException(403), UnauthorizedClientException(401), ThrottledClientException(429), ServiceFailureException(500), ServiceUnavailableException(503) — notably NO NotFoundException. ForbiddenException is documented "The client is permanently forbidden from making the request." and its body members are Code (ErrorCode enum) and Message. UpdateChannelFlow (PUT /channel-flows/{ChannelFlowArn}) declares the same ForbiddenException. Recorded behavior: a flow ARN that was deleted is answered HTTP 403 with Code 'Forbidden' and the message whose leading clause is AWS's generic insufficient-access sentence, i.e. it begins exactly "You do not have sufficient access" (AWS's full sentence for this error class is "You do not have sufficient access to perform this action."). The whole sentence is FIXED text: AWS interpolates no ARN, id, name or other request/state value into it — only the error class's own prose. The emulator's chosen HTTP status (403) and Code ('Forbidden') are already correct; only the Message diverges.

Emulator: the deleted flow is refused 403 / Code 'Forbidden' / Message 'An invalid App Instance ARN was supplied for the input parameter.' — the input-ARN-validation sentence, and one that names an App Instance ARN member the operation does not even have (its only input member is ChannelFlowArn). The suite's assertion reports got ('ForbiddenException', 'An invalid App Instance ARN was supplied for the input parameter.') where ('ForbiddenException', 'You do not have sufficient access...') was recorded.

Why: the message is the only part of a 403 that tells a caller WHICH problem it has. AWS's sentence says "the resource is not reachable for you / it is gone"; the emulator's says "the ARN you supplied is malformed, and specifically your App Instance ARN is". A client or operator reading the emulator's refusal re-derives or re-validates an AppInstanceArn it never sent, instead of concluding the channel flow no longer exists; and any log-scraping/alerting keyed on AWS's insufficient-access wording never matches, so the post-delete refusal is invisible to it. Because this operation models no NotFoundException, this message is the ONLY signal distinguishing a deleted flow from a mis-built ARN, and the emulator makes the two indistinguishable.

Fix: the channel-flow resolution refusal in DescribeChannelFlow's handler and in UpdateChannelFlow's handler. Both reach for the crate's shared UNRESOLVABLE_APP_INSTANCE constant when the store holds no channel flow for the requested ARN; the resolution-failure refusal for a channel-flow ARN must carry the ForbiddenException class's own insufficient-access sentence, not the App-Instance input-validation sentence. UpdateChannelFlow refuses this way in two places (the pre-resolve guard and the re-resolve under the write lock), so both must change together. This is NOT an input-validation change: the status and Code stay 403/'Forbidden'.

Related but NOT covering: open issue 20261128T173922Z-chime-sdk-messaging-input-arn-and-chimebearer-refusals.md bundles ten input-ARN/ChimeBearer misclassifications in other operations (AssociateChannelFlow, ListChannelModerators, GetChannelMessage, ListChannelBans, ListChannelsAssociatedWithChannelFlow, SearchChannels). It names neither DescribeChannelFlow nor UpdateChannelFlow, and its causes are all wrong-status/wrong-code refusals of malformed INPUT, whereas this one is a correct-status refusal of a RESOLVED-then-deleted resource carrying the wrong sentence.

Traces: behavioral check chime-sdk-messaging.list-channel-flows-reflects-update-and-delete. Handler sites: services/service-com-amazonaws-chimesdkmessaging-chimemessagingservice/src/ops/describe_channel_flow.rs:170-173 and .../src/ops/update_channel_flow.rs:185 and :204.

## Evidence
Behavioral suite replay against the emulator built from this checkout: 37/59 passed, this check reported [mismatch].

Check chime-sdk-messaging.list-channel-flows-reflects-update-and-delete, at the post-delete refusal assertion:

  AssertionError: DescribeChannelFlow on the deleted flow answered ('ForbiddenException', 'An invalid App Instance ARN was supplied for the input parameter.')

  expected (code, message[:len("You do not have sufficient access")]) == ("ForbiddenException", "You do not have sufficient access")

So:
  status:                     expected 403, got 403        (correct)
  $.Code:                     expected 'Forbidden', got 'Forbidden'  (correct)
  $headers.x-amzn-errortype:  expected 'ForbiddenException', got 'ForbiddenException'  (correct)
  $.Message:                  expected a sentence whose leading clause is 'You do not have sufficient access' (AWS: 'You do not have sufficient access to perform this action.'),
                              got 'An invalid App Instance ARN was supplied for the input parameter.'

The divergence is the Message alone. Every word of the expected message is FIXED text of the ForbiddenException class — no ARN, flow id, app-instance id, account id, region, name or timestamp from the request or from state appears in it, so nothing in it is environment- or run-specific. The emulator's actual message is likewise wholly fixed text; it is simply the wrong sentence (and names an App Instance ARN parameter that DescribeChannelFlow has no member for).

Source of the emulator's sentence, in the checkout:
  services/service-com-amazonaws-chimesdkmessaging-chimemessagingservice/src/ops/describe_channel_flow.rs:170-173 — ForbiddenException { code: Some("Forbidden"), message: Some(crate::state::UNRESOLVABLE_APP_INSTANCE) } when store.channel_flows.get(&input.channel_flow_arn) misses.
  services/service-com-amazonaws-chimesdkmessaging-chimemessagingservice/src/ops/update_channel_flow.rs:185 and :204 — forbidden(crate::state::UNRESOLVABLE_APP_INSTANCE) on the same miss, both before and under the write lock. The check asserts the same AWS sentence for UpdateChannelFlow immediately after the DescribeChannelFlow assertion, so that site fails the same way once the first is fixed.

Smithy (services/service-com-amazonaws-chimesdkmessaging-chimemessagingservice/smithy-model/com-amazonaws-chimesdkmessaging-chimemessagingservice.json):
  DescribeChannelFlow — GET /channel-flows/{ChannelFlowArn}; input { ChannelFlowArn: ChimeArn, @required, @httpLabel } (no App Instance member); errors BadRequestException(400), ForbiddenException(403), ServiceFailureException(500), ServiceUnavailableException(503), ThrottledClientException(429), UnauthorizedClientException(401); NO NotFoundException.
  ForbiddenException — doc 'The client is permanently forbidden from making the request.', members Code, Message.
  UpdateChannelFlow — PUT /channel-flows/{ChannelFlowArn}; same ForbiddenException(403) declared.

## Steps to Reproduce
Region us-east-1 (Chime SDK messaging is not served in us-west-2).

1. chime-sdk-identity: CreateAppInstance -> <instance>.
2. Create an invokable processor Lambda in the same region (role + function + lambda:InvokeFunction permission for principal messaging.chime.amazonaws.com) -> <fn_arn>.
3. chime-sdk-messaging: CreateChannelFlow(AppInstanceArn=<instance>, Name=<any>, Processors=[{Name:'redactor', Configuration:{Lambda:{ResourceArn:<fn_arn>, InvocationType:'ASYNC'}}, ExecutionOrder:1, FallbackAction:'ABORT'}]) -> <flow>.
4. UpdateChannelFlow(ChannelFlowArn=<flow>, Name=<new name>, Processors=[{Name:'scrubber', ..., FallbackAction:'CONTINUE'}]) — succeeds, and ListChannelFlows/DescribeChannelFlow reflect it.
5. DeleteChannelFlow(ChannelFlowArn=<flow>). ListChannelFlows(AppInstanceArn=<instance>) then lists no flows (the emulator gets this right).
6. DescribeChannelFlow(ChannelFlowArn=<flow>)  — the same, now-deleted ARN.
   Expected: HTTP 403, x-amzn-errortype 'ForbiddenException', Code 'Forbidden', Message beginning 'You do not have sufficient access' (AWS: 'You do not have sufficient access to perform this action.').
   Actual:   HTTP 403, 'ForbiddenException', Code 'Forbidden', Message 'An invalid App Instance ARN was supplied for the input parameter.'
7. UpdateChannelFlow(ChannelFlowArn=<flow>, Name=<new name>, Processors=<the same scrubber list that succeeded at step 4>) — the same expectation and the same divergence.

Or replay the behavioral check directly: chime-sdk-messaging.list-channel-flows-reflects-update-and-delete.
