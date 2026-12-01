Issue-Source: trace-sweep-divergence
Issue-Trace: connect-contact-media-processing-start-refusals
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: connect-contact-media-processing-start-refusals connect-start-contact-media-processing-failure-mode-first start-contact-media-processing-request-refusals
Issue-Shape-Id: com.amazonaws.connect#AmazonConnectService
Issue-Key: connect|StartContactMediaProcessing|4xx->4xx|$.Message
Issue-Commit: 706ffc80a88d092a3f43c8e9804236f7f428385d

# connect missing-mandatory-parameter refusals always name InstanceId instead of the member actually absent

> _Note: this issue was identified against the code base at commit `706ffc80a88d092a3f43c8e9804236f7f428385d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartContactMediaProcessing

## Description
1 net-new cause (one root fault, 5 replayed steps across 4 fixtures).

Cause 1 of 1 — StartContactMediaProcessing refuses a request that omits a mandatory parameter with the correct error class, status and message TEMPLATE, but fills the template's variable slot with a constant: the member name is always 'InstanceId', whichever member is actually missing.

AWS: Smithy (services/service-com-amazonaws-connect-amazonconnectservice/smithy-model/com-amazonaws-connect-amazonconnectservice.json): StartContactMediaProcessing POST /contact/start-contact-media-processing, input StartContactMediaProcessingRequest with members InstanceId (InstanceId, @length 1..100), ContactId (ContactId, @length 1..256), ProcessorArn (ARN) and FailureMode (enum ContactMediaProcessingFailureMode); modelled 400s are InvalidParameterException and InvalidRequestException, both carrying a single 'Message' member. The model states no message text for a mandatory-parameter omission, so for the wording this is RECORDED BEHAVIOR ONLY: the recording shows HTTP 400 with body member 'Message' = "Missing mandatory parameter ProcessorArn". Message rule: the fixed text is "Missing mandatory parameter "; the single variable part is the NAME OF THE MEMBER THE REQUEST OMITTED, taken from the request (ProcessorArn in this recording, because that recording's body carried InstanceId and ContactId but no ProcessorArn). The member name is reported in the model's casing (the shape member name, e.g. ProcessorArn / ContactId / InstanceId), not the wire-JSON casing.

Emulator: HTTP 400 — the expected status — with 'Message' = "Missing mandatory parameter InstanceId" for every one of these requests, including the ones that DO supply InstanceId and omit a different member. The variable slot is not computed from the request; it is pinned to the first input member.

Why: the whole purpose of this message is to tell the caller which parameter to add. A client (or a human reading an SDK traceback) is told to supply InstanceId, which it already sent, and is never told that ProcessorArn — the member it really omitted — is the problem. Retrying with the advice given reproduces the same 400 forever, and any client or test that asserts on the named parameter to decide what to re-send takes the wrong branch. Status and error class are right, so nothing else flags the mistake.

Fix: StartContactMediaProcessing's request validation in the connect service crate — the presence check must iterate the request's mandatory members and interpolate the name of the member found absent (and refuse on the FIRST absent one in AWS's order) instead of emitting a constant 'InstanceId'. Note the sibling operation StopContactMediaProcessing shows the identical constant (expected "Missing mandatory parameter ContactId", got "Missing mandatory parameter InstanceId", fixture stop-contact-media-processing-request-refusals#task#1); that step is already owned by open issue 20261128T134211Z-connect-request-validation-refusals-answer-an-unmodeled-validationexception.md and is NOT re-filed here, but the same interpolation defect is worth fixing in both handlers. That open issue covers a DIFFERENT fault (the generic '1 validation error detected' / ValidationException envelope leaking for constraint violations) and does not cover this constant-member-name bug.

Traces: connect-contact-media-processing-start-refusals#task#1 (representative), connect-contact-media-processing-start-refusals#task#2, connect-start-contact-media-processing-failure-mode-first#task#1, start-contact-media-processing-request-refusals#task#2, start-contact-media-processing-request-refusals#task#3.

## Evidence
Replay of simparity-wire-aws-v1 against the emulator built from this checkout (emulator_up=true, /__admin/health answered 200). Cluster: divergence_key "service=connect|StartContactMediaProcessing|status=400->400|keys=$.Message", verdict=mismatch, service=connect, stub_path empty, owned_by empty, affected_count=5.

Expected (recorded AWS response): HTTP 400, body $.Message = "Missing mandatory parameter ProcessorArn".
Actual (emulator): HTTP 400, body $.Message = "Missing mandatory parameter InstanceId".
Replay detail, verbatim: "$.Message: value_mismatch (expected 'Missing mandatory parameter ProcessorArn', got 'Missing mandatory parameter InstanceId')".

Status matches (400 -> 400) and no header divergence is reported, so the only divergence is the member name interpolated into the message. The same substitution is observed on all 5 steps of the cluster: connect-contact-media-processing-start-refusals#task#1 and #task#2, connect-start-contact-media-processing-failure-mode-first#task#1, start-contact-media-processing-request-refusals#task#2 and #task#3 — the emulator answers "...InstanceId" regardless of which mandatory member the request left out.

Fixed text vs variable parts of the message: fixed = "Missing mandatory parameter "; variable = the omitted member's name as taken from the request (ProcessorArn here; ContactId and InstanceId are the other possible values for this input shape). The string 'ProcessorArn' is not a per-run value — it is determined by which member the request omits.

Model citations: smithy_query query=operation operation=StartContactMediaProcessing,StopContactMediaProcessing and query=shape shape=StartContactMediaProcessingRequest,InvalidRequestException,InvalidParameterException on services/service-com-amazonaws-connect-amazonconnectservice/smithy-model/com-amazonaws-connect-amazonconnectservice.json.

## Steps to Reproduce
1. Clone this checkout and boot the connect emulator from it; confirm /__admin/health answers 200.
2. Replay the simparity-wire-aws-v1 wire corpus.
3. Representative: fixture connect-contact-media-processing-start-refusals, step task#1 — POST /contact/start-contact-media-processing with InstanceId and ContactId supplied but ProcessorArn omitted. Observe HTTP 400 with $.Message = "Missing mandatory parameter InstanceId"; AWS recorded "Missing mandatory parameter ProcessorArn".
4. Replay the rest of the cluster and compare $.Message against the member each request actually omits: connect-contact-media-processing-start-refusals#task#2, connect-start-contact-media-processing-failure-mode-first#task#1, start-contact-media-processing-request-refusals#task#2, start-contact-media-processing-request-refusals#task#3.
5. Fix is confirmed when, for each of those steps, the response is HTTP 400 and $.Message is "Missing mandatory parameter " followed by the name of the member that request omitted (model casing, e.g. ProcessorArn / ContactId / InstanceId) — never a constant 'InstanceId' for a request that supplied InstanceId.
