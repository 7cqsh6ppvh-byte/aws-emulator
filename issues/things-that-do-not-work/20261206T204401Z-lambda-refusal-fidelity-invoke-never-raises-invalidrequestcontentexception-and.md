Issue-Source: trace-sweep-divergence
Issue-Trace: lambda-function-invocation-paths
Issue-Step: task#5
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: lambda-function-invocation-paths lambda-x2x-xlsx-layer-attach-mistakes-and-size-ceiling
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda|Invoke|4xx->4xx|$.message
Issue-Key: lambda|CreateFunction|4xx->4xx|$.message
Issue-Related: 20261205T160816Z-lambda-createfunction-refuses-a-valid-python3-12-zip.md
Issue-Commit: 273547f37c6706ea3c3e01cbe7b566b93949d081

# lambda refusal fidelity: Invoke never raises InvalidRequestContentException and the layer size-ceiling text is emulator-authored (2 causes)

> _Note: this issue was identified against the code base at commit `273547f37c6706ea3c3e01cbe7b566b93949d081`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
Invoke

## Description
Two net-new causes in how the lambda emulator refuses malformed or over-quota requests. Both are refusal-fidelity defects: the emulator reaches a different error class than AWS in one case, and authors its own sentence instead of AWS's in the other. Neither replay key is carried by any open issue.

Cause 1 of 2 — Invoke with a body that is not JSON is never refused with InvalidRequestContentException (fixture lambda-function-invocation-paths, step task#5, operation Invoke, POST /2015-03-31/functions/{FunctionName}/invocations).
  AWS: Smithy: Invoke models InvalidRequestContentException (errorKind client, httpError 400), documented as "The request body could not be parsed as JSON, or a request header is invalid." The recorded response is HTTP 400 with header x-amzn-errortype: InvalidRequestContentException and a message of the form "Could not parse request body into json: Could not parse payload into json: Unrecognized token '<token>': was expecting (JSON String, Number, Array, Object or token 'null', 'true' or 'false')\n at [Source: REDACTED (`StreamReadFeature.INCLUDE_SOURCE_IN_LOCATION` disabled); line: <line>, column: <column>]". Fixed text of that template: "Could not parse request body into json: Could not parse payload into json: Unrecognized token ", ": was expecting (JSON String, Number, Array, Object or token 'null', 'true' or 'false')", and the trailing " at [Source: REDACTED (`StreamReadFeature.INCLUDE_SOURCE_IN_LOCATION` disabled); line: , column: ]" frame. Variable parts taken from the request body: the offending token (the recording's 'this' is one request's value, not part of the template) and the line/column at which parsing failed. The ordering is also part of the requirement: AWS parses and validates the invocation payload before it resolves the function, so a non-JSON payload is a 400 regardless of whether the named function exists.
  Emulator: answers HTTP 404 with x-amzn-errortype: ResourceNotFoundException and no $.message member at all (expected 400 / InvalidRequestContentException / the parse message). The emulator resolves FunctionName first and emits no InvalidRequestContentException on any path, so the payload is never parsed and the modeled 400 is unreachable. (The absent function in this fixture originates in open issue 20261205T160816Z-lambda-createfunction-refuses-a-valid-python3-12-zip.md, which owns the other steps of this fixture but does NOT carry this step's replay key — and that issue is about CreateFunction accepting a valid zip, not about Invoke's validation order or its missing error class, so fixing it alone still leaves this step diverging: the content check must precede function resolution.)
  Why: a client that sends a malformed body gets told the function does not exist. SDK error handling branches on the error code, so retry/validation logic written against InvalidRequestContentException (a 400, non-retryable, caller must fix its payload) instead takes the ResourceNotFoundException path and goes looking for a missing deployment, and the real fault — an unparseable payload — is never surfaced.
  Fix: Invoke's request validation in the lambda handler — parse/validate the invocation payload as JSON and raise InvalidRequestContentException (400) before resolving FunctionName, and add the InvalidRequestContentException error class with AWS's parse-failure message template to the serializer.
  Traces: lambda-function-invocation-paths#task#5.

Cause 2 of 2 — the code+layers size-ceiling refusal message is the emulator's own wording (fixture lambda-x2x-xlsx-layer-attach-mistakes-and-size-ceiling, step task#7, operation CreateFunction, POST /2015-03-31/functions).
  AWS: recorded behavior only for the exact sentence (the Smithy model types the refusal — CreateFunction models InvalidParameterValueException, errorKind client, httpError 400 — but carries no message text). The recorded response is HTTP 400 whose message has the form "Function code combined with layers exceeds the maximum allowed size of <limit> bytes. The actual size is <actual> bytes." Fixed text: "Function code combined with layers exceeds the maximum allowed size of ", " bytes. The actual size is ", " bytes." Variable parts: <limit>, the unzipped code+layers quota in bytes, and <actual>, the combined size of the deployment package plus the attached layers computed from the request and the referenced layer versions. The recording's 262144000 and 263192930 fill that template for one request; they are not themselves the requirement.
  Emulator: same status (400) and same error code, but the message is "Layers consume more than the available size of <limit> bytes" — different wording, and it drops the actual-size clause entirely, so the caller is never told how far over the ceiling it is.
  Why: the ceiling is a quota a client must act on, and the actionable number is the actual size. Callers (and the SAM/CDK/serverless packagers that surface Lambda's message verbatim) parse or display this sentence to tell the user how much to trim; against the emulator they see a sentence AWS never emits and no size to trim to, and any assertion or log-scrape keyed to AWS's text fails.
  Fix: CreateFunction's layer/code size validation in the lambda handler — emit AWS's combined-size sentence, including the computed actual size, instead of the emulator's own "Layers consume more than the available size" string.
  Traces: lambda-x2x-xlsx-layer-attach-mistakes-and-size-ceiling#task#7.

## Evidence
Cause 1 — lambda-function-invocation-paths#task#5, Invoke:
  expected status 400, actual 404
  $headers.x-amzn-errortype: value_mismatch (expected 'InvalidRequestContentException', got 'ResourceNotFoundException')
  $.message: missing (expected "Could not parse request body into json: Could not parse payload into json: Unrecognized token 'this': was expecting (JSON String, Number, Array, Object or token 'null', 'true' or 'false')\n at [Source: REDACTED (`StreamReadFeature.INCLUDE_SOURCE_IN_LOCATION` disabled); line: 1, column: 1]", got None)
  divergence_key: service=lambda|Invoke|status=400->404|keys=$.message,$headers.x-amzn-errortype,status
  Smithy (services/service-com-amazonaws-lambda-awsgirapiservice): Invoke errors include InvalidRequestContentException {errorKind: client, httpError: 400}; its documentation: "The request body could not be parsed as JSON, or a request header is invalid."

Cause 2 — lambda-x2x-xlsx-layer-attach-mistakes-and-size-ceiling#task#7, CreateFunction:
  expected status 400, actual 400 (status and error code agree)
  $.message: value_mismatch (expected 'Function code combined with layers exceeds the maximum allowed size of 262144000 bytes. The actual size is 263192930 bytes.', got 'Layers consume more than the available size of 262144000 bytes')
  divergence_key: service=lambda|CreateFunction|status=400->400|keys=$.message
  Smithy: CreateFunction errors include InvalidParameterValueException {errorKind: client, httpError: 400}; no message text is modeled, so the sentence above is taken from the recording.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from it.
2. Replay the wire corpus simparity-wire-aws-v1.
3. Cause 1: replay fixture lambda-function-invocation-paths, step task#5 — POST /2015-03-31/functions/<fn>/invocations with a request body that is not valid JSON (the recording sends a bare bareword token). AWS answers 400 with x-amzn-errortype: InvalidRequestContentException and the "Could not parse request body into json: ..." message; the emulator answers 404 ResourceNotFoundException with no message member. Note that AWS returns the 400 whether or not the named function exists, because the payload is parsed before the function is resolved.
4. Cause 2: replay fixture lambda-x2x-xlsx-layer-attach-mistakes-and-size-ceiling, step task#7 — CreateFunction whose deployment package plus attached layer versions together exceed the unzipped code+layers quota. Both AWS and the emulator answer 400, but compare $.message: AWS emits "Function code combined with layers exceeds the maximum allowed size of <limit> bytes. The actual size is <actual> bytes." while the emulator emits "Layers consume more than the available size of <limit> bytes".
