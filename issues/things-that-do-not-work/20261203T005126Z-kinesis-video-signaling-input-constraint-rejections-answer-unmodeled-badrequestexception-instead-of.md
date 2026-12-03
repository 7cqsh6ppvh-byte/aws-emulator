Issue-Source: trace-sweep-divergence
Issue-Trace: kinesis-video-signaling-signaling-member-length-and-enum-limits
Issue-Step: task#5
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: kinesis-video-signaling-signaling-member-length-and-enum-limits
Issue-Shape-Id: com.amazonaws.kinesisvideosignaling#AWSAcuitySignalingService
Issue-Key: kinesis-video-signaling|GetIceServerConfig|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: kinesis-video-signaling|SendAlexaOfferToMaster|4xx->4xx|$headers.x-amzn-errortype
Issue-Commit: c544bce4244449f84a384353815c316d68a07d8d

# Input-constraint rejections answer unmodeled BadRequestException instead of InvalidArgumentException

> _Note: this issue was identified against the code base at commit `c544bce4244449f84a384353815c316d68a07d8d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetIceServerConfig, SendAlexaOfferToMaster

## Description
Both of this service's operations reject a request that violates a modeled input constraint (@length / @pattern / enum membership) with an error shape the service model does not declare: the response carries `x-amzn-errortype: BadRequestException`. The HTTP status (400) is correct; the error IDENTITY is not. `BadRequestException` does not exist anywhere in com.amazonaws.kinesisvideosignaling, so no SDK can deserialize it into a modeled exception and every client that branches on the exception type takes its catch-all branch instead. This is 2 causes, one per operation, both from the shared request-boundary validation path.

Cause 1 of 2 - GetIceServerConfig (fixture kinesis-video-signaling-signaling-member-length-and-enum-limits, step task#5; cluster also covers task#6).
AWS: Smithy (services/service-com-amazonaws-kinesisvideosignaling-awsacuitysignalingservice/smithy-model) - GetIceServerConfigRequest members: ChannelARN (ResourceARN, required, @length 1..1024, @pattern ^arn:aws:kinesisvideo:[a-z0-9-]+:[0-9]+:[a-z]+/[a-zA-Z0-9_.-]+/[0-9]+$), ClientId (@length 1..256, @pattern ^[a-zA-Z0-9_.-]+$), Username (@length 1..256, same @pattern), Service (enum, only value TURN). The operation's modeled errors are ClientLimitExceededException (400), InvalidArgumentException (400), InvalidClientException (400), NotAuthorizedException (401), ResourceNotFoundException (404), SessionExpiredException (400). The error class for a member whose value is outside its modeled constraint is InvalidArgumentException, documented "The value for this input parameter is invalid." - HTTP 400, `x-amzn-errortype: InvalidArgumentException`, body member `Message`. Message rule: AWS words this error class as a validation report - fixed text "<n> validation error(s) detected: Value '<value>' at '<memberName>' failed to satisfy constraint: " followed by the constraint clause for the violated trait ("Member must have length less than or equal to <max>" / "Member must have length greater than or equal to <min>" / "Member must satisfy regular expression pattern: <pattern>" / "Member must satisfy enum value set: [TURN]"); the fixed text is the sentence frame and the constraint clauses, and the variable parts are the rejected value, the member name, the bound or pattern taken from the model, and the error count - never a value copied from any one recording. The in-crate handler already words its own enum refusal through InvalidArgumentException (ops/get_ice_server_config.rs), so the two layers disagree with each other as well.
Emulator: status 400 as expected, but `$headers.x-amzn-errortype` is `BadRequestException` - a shape this service's model never declares - rather than `InvalidArgumentException`.
Why: the AWS SDKs map an error by the errortype header to a modeled shape. `BadRequestException` matches nothing, so a caller doing `catch (InvalidArgumentException)` - the documented way to detect and report a bad parameter and to distinguish it from a throttle (ClientLimitExceededException), an unknown viewer (InvalidClientException) or a missing channel (ResourceNotFoundException), all of which also come back 400/404 - never matches it and either retries a permanently invalid request or surfaces an opaque "unknown error". Validation feedback that is the whole point of a 400 becomes unreadable.
Fix: the shared request-boundary validation / error-serialization path for this service (the centralized deserialize -> validate -> handle walk that rejects before the handler runs). A constraint violation must be converted into the operation's modeled InvalidArgumentException and serialized with that shape's name in `x-amzn-errortype` and a `Message` worded per the rule above, not into a generic BadRequestException.
Traces: kinesis-video-signaling-signaling-member-length-and-enum-limits#task#5, kinesis-video-signaling-signaling-member-length-and-enum-limits#task#6.

Cause 2 of 2 - SendAlexaOfferToMaster (fixture kinesis-video-signaling-signaling-member-length-and-enum-limits, step task#8).
AWS: Smithy - SendAlexaOfferToMasterRequest members: ChannelARN (required, @length 1..1024, ARN @pattern as above), SenderClientId (ClientId, required, @length 1..256, @pattern ^[a-zA-Z0-9_.-]+$), MessagePayload (required, @length 1..10000, @pattern ^[a-zA-Z0-9+/=]+$). Modeled errors: ClientLimitExceededException (400), InvalidArgumentException (400), NotAuthorizedException (401), ResourceNotFoundException (404). A value outside a member's modeled @length or @pattern is InvalidArgumentException - HTTP 400, `x-amzn-errortype: InvalidArgumentException`, `Message` worded by the same validation-report rule, with the member name (e.g. the base64 payload member or the sender client id) and the violated bound or pattern taken from the request and the model.
Emulator: status 400 as expected, but `$headers.x-amzn-errortype` is `BadRequestException` instead of the modeled `InvalidArgumentException`.
Why: same client consequence - the Alexa offer path cannot tell a caller that its payload or sender id was malformed in a form any SDK recognizes, so a device that should correct and resend instead sees an unmodeled failure and cannot distinguish it from a throttle or an authorization refusal.
Fix: same component - the shared validation/error-serialization path, which must emit each operation's modeled error shape; SendAlexaOfferToMaster models no BadRequestException either.
Traces: kinesis-video-signaling-signaling-member-length-and-enum-limits#task#8.

Related but distinct open issues (neither covers this fault): 20261130T121751Z-kinesis-video-signaling-geticeserverconfig-iceserverlist-diverges-relay-uris-name-an-authority.md and 20261202T023333Z-kinesis-video-signaling-sendalexaoffertomaster-fabricates-an-sdp-answer-for-a-channel.md - both are about successful (200) response content, not about the error shape used for rejected input.

## Evidence
Replay of trace set simparity-wire-aws-v1, 2 net-new divergence clusters (3 steps), both verdict=mismatch:

1) fixture kinesis-video-signaling-signaling-member-length-and-enum-limits step task#5 (cluster also: task#6), operation GetIceServerConfig, expected_status 400 / actual_status 400.
   detail: $headers.x-amzn-errortype: shape_mismatch (expected '<shaped-not-asserted>', got 'BadRequestException')
   Expected: an errortype naming a shape the service models for this rejection class - InvalidArgumentException (httpError 400, member Message, doc "The value for this input parameter is invalid.").
   Actual: x-amzn-errortype: BadRequestException - not a shape in com.amazonaws.kinesisvideosignaling.

2) fixture kinesis-video-signaling-signaling-member-length-and-enum-limits step task#8, operation SendAlexaOfferToMaster, expected_status 400 / actual_status 400.
   detail: $headers.x-amzn-errortype: shape_mismatch (expected '<shaped-not-asserted>', got 'BadRequestException')
   Expected: InvalidArgumentException (the operation models only ClientLimitExceededException, InvalidArgumentException, NotAuthorizedException, ResourceNotFoundException).
   Actual: x-amzn-errortype: BadRequestException.

Model evidence (smithy_query, services/service-com-amazonaws-kinesisvideosignaling-awsacuitysignalingservice/smithy-model/com-amazonaws-kinesisvideosignaling-awsacuitysignalingservice.json): the service declares exactly 6 error shapes - ClientLimitExceededException, InvalidArgumentException, InvalidClientException, NotAuthorizedException, ResourceNotFoundException, SessionExpiredException. BadRequestException is absent. Status is therefore correct in both steps and only the error identity diverges.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay trace set simparity-wire-aws-v1.
2. Cause 1: POST /v1/get-ice-server-config with a valid ChannelARN for an existing signaling channel but a member outside its modeled constraint - e.g. a ClientId or Username longer than 256 characters or containing a character outside ^[a-zA-Z0-9_.-]+$, or Service set to a value other than TURN (fixture kinesis-video-signaling-signaling-member-length-and-enum-limits, steps task#5 and task#6). Inspect the response's x-amzn-errortype header: it reads BadRequestException; it must name the modeled InvalidArgumentException.
3. Cause 2: POST /v1/send-alexa-offer-to-master with a valid ChannelARN and SenderClientId but a MessagePayload outside its modeled @length 1..10000 / ^[a-zA-Z0-9+/=]+$ constraint (same fixture, step task#8). Same check on x-amzn-errortype.
4. In both cases the status is already 400; only the errortype header (and the error body's shape) must change to the operation's modeled InvalidArgumentException, with a Message worded as the validation report described above.
