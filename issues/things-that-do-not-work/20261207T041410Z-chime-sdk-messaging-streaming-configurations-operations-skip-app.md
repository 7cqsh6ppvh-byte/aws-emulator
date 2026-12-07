Issue-Source: trace-sweep-divergence
Issue-Trace: chime-sdk-messaging-get-messaging-streaming-configurations-rejected
Issue-Step: task#6
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: chime-sdk-messaging-get-messaging-streaming-configurations-rejected chime-sdk-messaging-streaming-configurations-missing-or-deleted-instance-refused
Issue-Shape-Id: com.amazonaws.chimesdkmessaging#ChimeMessagingService
Issue-Key: chime-sdk-messaging|GetMessagingStreamingConfigurations|4xx->2xx|$.Code
Issue-Key: chime-sdk-messaging|GetMessagingStreamingConfigurations|4xx->2xx|$.Message
Issue-Key: chime-sdk-messaging|GetMessagingStreamingConfigurations|4xx->2xx|$headers.x-amzn-errortype
Issue-Key: chime-sdk-messaging|GetMessagingStreamingConfigurations|4xx->2xx|status
Issue-Key: chime-sdk-messaging|PutMessagingStreamingConfigurations|4xx->4xx|$.Message
Issue-Key: chime-sdk-messaging|GetMessagingStreamingConfigurations|4xx->2xx|$
Issue-Commit: 6a3ed61c7dacf6440d87b2be7d4b32e7833e646a

# chime-sdk-messaging streaming-configurations operations skip App Instance validation

> _Note: this issue was identified against the code base at commit `6a3ed61c7dacf6440d87b2be7d4b32e7833e646a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetMessagingStreamingConfigurations

## Description
The emulator's messaging streaming-configurations surface does not validate the target App Instance at all: it treats every syntactically well-formed ChimeArn as an existing, active App Instance and answers 200 with an empty configuration list, and where it does raise an error it words the message differently from AWS. Three causes, all in the chime-sdk-messaging streaming-configurations handlers.

Cause 1 of 3: GetMessagingStreamingConfigurations accepts an App Instance ARN that is not a valid App Instance ARN for the caller.
AWS: Smithy GetMessagingStreamingConfigurations binds GET /app-instances/{AppInstanceArn}/streaming-configurations with required httpLabel member AppInstanceArn (target ChimeArn, @length min 5 max 1600, @pattern ^arn:[a-z0-9-\.]{1,63}:...). The operation models ForbiddenException (errorKind client, httpError 403) whose members are Code (enum ErrorCode, which includes the value 'Forbidden') and Message (String); doc: 'The client is permanently forbidden from making the request.' The recorded response for an App Instance ARN the caller may not read is HTTP 403 with Code 'Forbidden' and Message 'An invalid App Instance ARN was supplied for the input parameter.', plus the x-amzn-errortype header the protocol requires for the modeled error shape. Message anatomy: the whole string is FIXED text for this error class — AWS deliberately does not echo the supplied ARN here, so there is no variable part to substitute; Code is the fixed enum value 'Forbidden'.
Emulator: answers HTTP 200 with a success body. $.Code, $.Message and the x-amzn-errortype header are all absent (replay: 'status: expected 403, got 200', '$.Code: missing (expected Forbidden, got None)', '$.Message: missing').
Why: a client that asks for the streaming configurations of an App Instance it has no access to is told the call succeeded and that the instance simply has no streaming configurations. Authorization-failure handling (re-auth, surfacing a permissions error, aborting a provisioning run) never fires, and the empty list is indistinguishable from a genuinely unconfigured instance, so callers write back configurations against an ARN they do not own.
Fix: GetMessagingStreamingConfigurations' handler/validation in the chime-sdk-messaging service crate — resolve AppInstanceArn against App Instance state before reading streaming configurations and raise ForbiddenException (403, Code 'Forbidden') when it does not resolve to an App Instance the caller may read, instead of defaulting to an empty StreamingConfigurations list.
Traces: chime-sdk-messaging-get-messaging-streaming-configurations-rejected#task#6 (cluster also covers chime-sdk-messaging-streaming-configurations-missing-or-deleted-instance-refused#task#3).

Cause 2 of 3: PutMessagingStreamingConfigurations uses the wrong message text when the referenced Kinesis stream does not exist.
AWS: Smithy PutMessagingStreamingConfigurations binds PUT /app-instances/{AppInstanceArn}/streaming-configurations with required StreamingConfigurations (StreamingConfigurationList, @length min 1 max 2) and models BadRequestException (errorKind client, httpError 400, members Code: ErrorCode, Message: String); doc: 'The input parameters don't match the service's restrictions.' The recorded response when a configuration names a non-existent Kinesis data stream is HTTP 400 with Message 'Kinesis stream <streamName> not found in account.'. Message anatomy: the fixed text is 'Kinesis stream ' ... ' not found in account.'; the single variable part is the stream name taken from the request's StreamingConfigurations entry. The emulator already returns the correct 400 status and the correct stream name — only the fixed text diverges.
Emulator: returns HTTP 400 but with Message 'Kinesis stream <streamName> does not exist.' ('$.Message: value_mismatch'), i.e. its own phrasing in place of AWS's fixed text.
Why: the status is right but the string is not. Clients and test suites that match on the error text (log scrapers, retry/remediation rules keyed on 'not found in account', recorded-response assertions) do not recognize the condition, and the message no longer tells the operator that the stream is missing *from the account* rather than merely absent.
Fix: the message template in PutMessagingStreamingConfigurations' validation of StreamingConfigurations in the chime-sdk-messaging service crate — emit AWS's fixed text with the request's stream name interpolated.
Traces: chime-sdk-messaging-get-messaging-streaming-configurations-rejected#task#7.

Cause 3 of 3: GetMessagingStreamingConfigurations keeps answering 200 for an App Instance that has been suspended or deleted.
AWS: same operation and same modeled ForbiddenException (403, Code enum value 'Forbidden') as Cause 1. The recorded response once the App Instance is suspended or deleted is HTTP 403 with Code 'Forbidden' and Message 'App Instance has been suspended or deleted.', plus the modeled x-amzn-errortype header. Message anatomy: the entire string is FIXED text for this error class, with no request- or state-derived variable part.
Emulator: answers HTTP 200 with {"StreamingConfigurations": []} and no Code/Message/x-amzn-errortype, and keeps doing so for the whole wait window (replay: 'poll: status 200 not in [403] after 30 attempt(s)'). So this is not a propagation delay the fixture failed to wait out — the emulator never transitions the instance out of a readable state.
Why: deleting or suspending an App Instance has no observable effect on this read path. A client that polls for the 403 to confirm teardown (or that relies on it to stop writing configurations to a dead instance) waits forever and then proceeds as though the instance were live, and lifecycle state in the emulator silently diverges from the state the client believes it set.
Fix: App Instance lifecycle state in the chime-sdk-messaging service crate plus the resolution step in GetMessagingStreamingConfigurations' handler — record suspended/deleted App Instances and have the read path raise ForbiddenException (403, Code 'Forbidden') for them rather than serving an empty list.
Traces: chime-sdk-messaging-streaming-configurations-missing-or-deleted-instance-refused#task#5.

Not covered elsewhere: the only other open chime-sdk-messaging issue is '20261206T050456Z-chime-sdk-messaging-updatechannelreadmarker-stub.md' (UpdateChannelReadMarker scaffold stub), which is a different operation and does not own any of these three replay keys.

## Evidence
Replay of trace set simparity-wire-aws-v1 (24 fixtures, 240 steps, 236 passed, 4 mismatched, score 98.3%, emulator_up=true, bootstrap_signal=false). All 3 divergence clusters are chime-sdk-messaging; none carries a stub_path or owned_by.

Cause 1 — fixture chime-sdk-messaging-get-messaging-streaming-configurations-rejected, step task#6, GetMessagingStreamingConfigurations, verdict mismatch:
  expected: HTTP 403, $.Code = 'Forbidden', $.Message = 'An invalid App Instance ARN was supplied for the input parameter.', header x-amzn-errortype present
  actual:   HTTP 200, $.Code missing, $.Message missing, x-amzn-errortype missing
  also affected: chime-sdk-messaging-streaming-configurations-missing-or-deleted-instance-refused#task#3 (affected_count 2)

Cause 2 — fixture chime-sdk-messaging-get-messaging-streaming-configurations-rejected, step task#7, PutMessagingStreamingConfigurations, verdict mismatch:
  expected: HTTP 400, $.Message = 'Kinesis stream <streamName> not found in account.'
  actual:   HTTP 400, $.Message = 'Kinesis stream <streamName> does not exist.'
  (status and the interpolated stream name match; only the fixed text diverges)

Cause 3 — fixture chime-sdk-messaging-streaming-configurations-missing-or-deleted-instance-refused, step task#5, GetMessagingStreamingConfigurations, verdict mismatch:
  expected: HTTP 403, $.Code = 'Forbidden', $.Message = 'App Instance has been suspended or deleted.', header x-amzn-errortype present
  actual:   HTTP 200, body {"StreamingConfigurations": []}, no Code/Message/x-amzn-errortype; 'poll: status 200 not in [403] after 30 attempt(s)'

Model evidence (services/service-com-amazonaws-chimesdkmessaging-chimemessagingservice/smithy-model/com-amazonaws-chimesdkmessaging-chimemessagingservice.json):
  GetMessagingStreamingConfigurations: GET /app-instances/{AppInstanceArn}/streaming-configurations, http code 200; input AppInstanceArn (ChimeArn, required, httpLabel, length 5..1600, ARN pattern); output StreamingConfigurations (StreamingConfigurationList, length 1..2); errors include ForbiddenException (client, 403), BadRequestException (client, 400), NotFoundException (404).
  PutMessagingStreamingConfigurations: PUT same URI, http code 200; input requires StreamingConfigurations (length 1..2); errors include BadRequestException (client, 400), ForbiddenException (403), ConflictException (409).
  ForbiddenException = structure {Code: ErrorCode, Message: String}, errorKind client, httpError 403, doc 'The client is permanently forbidden from making the request.'
  BadRequestException = structure {Code: ErrorCode, Message: String}, errorKind client, httpError 400, doc 'The input parameters don't match the service's restrictions.'
  ErrorCode enum values include 'Forbidden' and 'BadRequest'.

## Steps to Reproduce
1. git clone the repo and build/boot the emulator from the checkout.
2. Replay trace set simparity-wire-aws-v1 (replay_wire_corpus) and read the chime-sdk-messaging divergences.

Cause 1: replay fixture chime-sdk-messaging-get-messaging-streaming-configurations-rejected, step task#6 — GET /app-instances/{AppInstanceArn}/streaming-configurations with an App Instance ARN that is well-formed per the ChimeArn pattern but is not a readable App Instance for the caller. Observe HTTP 200 with a success body instead of HTTP 403 with Code 'Forbidden' and Message 'An invalid App Instance ARN was supplied for the input parameter.' and an x-amzn-errortype header.

Cause 2: replay the same fixture, step task#7 — PUT /app-instances/{AppInstanceArn}/streaming-configurations with a StreamingConfigurations entry naming a Kinesis data stream that does not exist in the account. Observe HTTP 400 with Message 'Kinesis stream <streamName> does not exist.' instead of AWS's 'Kinesis stream <streamName> not found in account.'

Cause 3: replay fixture chime-sdk-messaging-streaming-configurations-missing-or-deleted-instance-refused, step task#5 — after the App Instance has been suspended/deleted, GET /app-instances/{AppInstanceArn}/streaming-configurations. Observe HTTP 200 with {"StreamingConfigurations": []} on every poll (30 attempts) instead of HTTP 403 with Code 'Forbidden' and Message 'App Instance has been suspended or deleted.'
