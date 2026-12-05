Issue-Source: trace-sweep-divergence
Issue-Trace: lambda-function-invocation-paths
Issue-Step: setup#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: lambda-function-invocation-paths lambda-invoke-modes-comparison
Issue-Shape-Id: com.amazonaws.lambda#AWSGirApiService
Issue-Key: lambda|CreateFunction|2xx->4xx|$.Architectures
Issue-Key: lambda|CreateFunction|2xx->4xx|$.CodeSha256
Issue-Key: lambda|CreateFunction|2xx->4xx|$.CodeSize
Issue-Key: lambda|CreateFunction|2xx->4xx|$.Description
Issue-Key: lambda|CreateFunction|2xx->4xx|$.EphemeralStorage
Issue-Key: lambda|CreateFunction|2xx->4xx|$.FunctionArn
Issue-Key: lambda|CreateFunction|2xx->4xx|$.FunctionName
Issue-Key: lambda|CreateFunction|2xx->4xx|$.Handler
Issue-Key: lambda|CreateFunction|2xx->4xx|$.LastModified
Issue-Key: lambda|CreateFunction|2xx->4xx|$.LoggingConfig
Issue-Key: lambda|CreateFunction|2xx->4xx|$.MemorySize
Issue-Key: lambda|CreateFunction|2xx->4xx|$.PackageType
Issue-Key: lambda|CreateFunction|2xx->4xx|$.RevisionId
Issue-Key: lambda|CreateFunction|2xx->4xx|$.Role
Issue-Key: lambda|CreateFunction|2xx->4xx|$.Runtime
Issue-Key: lambda|CreateFunction|2xx->4xx|$.RuntimeVersionConfig
Issue-Key: lambda|CreateFunction|2xx->4xx|$.SnapStart
Issue-Key: lambda|CreateFunction|2xx->4xx|$.State
Issue-Key: lambda|CreateFunction|2xx->4xx|$.StateReason
Issue-Key: lambda|CreateFunction|2xx->4xx|$.StateReasonCode
Issue-Key: lambda|CreateFunction|2xx->4xx|$.Timeout
Issue-Key: lambda|CreateFunction|2xx->4xx|$.TracingConfig
Issue-Key: lambda|CreateFunction|2xx->4xx|$.Version
Issue-Key: lambda|CreateFunction|2xx->4xx|status
Issue-Key: lambda|Invoke|2xx->4xx|$.statusCode
Issue-Key: lambda|Invoke|2xx->4xx|status
Issue-Key: lambda|Invoke|2xx->4xx|$
Issue-Key: lambda|InvokeAsync|2xx->4xx|$
Issue-Key: lambda|InvokeAsync|2xx->4xx|status
Issue-Key: lambda|Invoke|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: lambda|Invoke|4xx->4xx|status
Issue-Key: lambda|DeleteFunction|2xx->4xx|status
Issue-Key: lambda|Invoke|2xx->4xx|$.body
Issue-Key: lambda|InvokeAsync|4xx->4xx|$.message
Issue-Key: lambda|InvokeAsync|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: lambda|InvokeAsync|4xx->4xx|status
Issue-Related: 20261202T014717Z-lambda-two-violation-validationexception-renders-the-pattern-clause.md
Issue-Commit: 081dfdde299a912df348ac91c20c4423b15a749c

# lambda CreateFunction refuses a valid python3.12 Zip create with 400, so the whole invocation path is unserved (8 causes)

> _Note: this issue was identified against the code base at commit `081dfdde299a912df348ac91c20c4423b15a749c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateFunction

## Description
Eight wire causes in the lambda service, bundled as one work item. All eight must be closed before submitting. Cause 1 is the root: CreateFunction refuses an ordinary Zip-packaged python3.12 function with HTTP 400, so in both invocation fixtures no function ever exists and every later step of the scenario (RequestResponse invoke, Event invoke, InvokeAsync, the non-JSON-payload refusal and the teardown delete) answers ResourceNotFoundException. Causes 2-8 are the steps that are consequently unserved; each one carries its own AWS contract that is currently unexercised, so each must be re-replayed and seen to pass, not assumed to follow.

Cause 1 of 8: CreateFunction answers 400 where AWS answers 201 for a plain inline-Zip python3.12 function.
AWS: Smithy: CreateFunction POST /2015-03-31/functions, success code 201, output shape FunctionConfiguration; required members FunctionName (@length 1-140, @pattern name/ARN grammar), Role (RoleArn @pattern ^arn:(aws[a-zA-Z-]*)?:iam::\d{12}:role/?[a-zA-Z_0-9+=,.@\-_/]+$) and Code; Handler @length 0-128; MemorySize @range 128-32768; Timeout @range 1-5400; refusals are InvalidParameterValueException (400), ResourceNotFoundException (404), CodeStorageExceededException (400), ResourceConflictException (409). The recorded request is in-grammar on every one of those members (Runtime python3.12, PackageType Zip, Handler index.handler, MemorySize 128, Timeout 3, an inline ZipFile of a couple of hundred bytes, the harness's pre-provisioned execution role) and AWS answers 201 with the full FunctionConfiguration: State 'Pending', StateReasonCode 'Creating', StateReason 'The function is being created.', Version '$LATEST', PackageType 'Zip', TracingConfig {Mode: 'PassThrough'}, SnapStart {OptimizationStatus: 'Off', ApplyOn: 'None'}, EphemeralStorage {Size: 512}, Architectures ['x86_64'], LoggingConfig with LogFormat 'Text' and LogGroup '/aws/lambda/<function-name>', RuntimeVersionConfig.RuntimeVersionArn, plus FunctionName/FunctionArn/Role/Handler/Runtime/CodeSize/CodeSha256/RevisionId/LastModified/Description.
Emulator: HTTP 400. None of the FunctionConfiguration members above is present, and the replay reports no error-envelope members in the body either - no __type, no Message/message, no Type - so the refusal is not one of the operation's modeled errors and names no member or reason. Hypothesis: a guard in the create path (execution-role resolution, or the inline deployment-package reader rejecting a small stored-entry zip) fires on this request shape; the emulator must either accept the create or refuse with a modeled, named error, and the 400 as served is neither.
Why: a client cannot create a function at all on this path. Because the refusal carries no error code and no message, an SDK surfaces an unmodeled 400 with an empty body: tooling cannot branch on it, cannot retry the IAM-propagation case, and cannot report which input is at fault. Everything downstream of a create - invoke, delete, any CI step that provisions a function - is unavailable.
Fix: the CreateFunction handler and its validation for PackageType=Zip inline code (the guard that refuses must be identified and either dropped or turned into a modeled InvalidParameterValueException/ResourceNotFoundException with AWS's wording).
Traces: lambda-function-invocation-paths#setup#1, lambda-invoke-modes-comparison#setup#1.

Cause 2 of 8: Invoke with InvocationType=RequestResponse serves 404 instead of the handler's result.
AWS: Smithy: Invoke POST /2015-03-31/functions/{FunctionName}/invocations, success code 200, Payload is the httpPayload blob. A synchronous invoke of an Active function returns 200 with the handler's JSON document as the body (here an object carrying statusCode 200).
Emulator: 404 ResourceNotFoundException with 'Function not found: <function-arn>' - the function from cause 1 does not exist, and $.statusCode is absent.
Why: the synchronous invoke contract is wholly unserved on this path; a client gets not-found for a function it successfully created on AWS.
Fix: follows from cause 1 (the Invoke handler's success path must then serve the handler's payload with status 200).
Traces: lambda-function-invocation-paths#task#2.

Cause 3 of 8: Invoke with InvocationType=Event serves 404 instead of 202 with an empty body.
AWS: an asynchronous invoke is accepted with HTTP 202 and an empty payload (no body members at all).
Emulator: 404 with body {'__type': 'ResourceNotFoundException', 'Message': 'Function not found: <function-arn>', 'Type': 'User'}.
Why: fire-and-forget invocation cannot be acknowledged, so event-driven callers see a hard failure where AWS queues the invocation.
Fix: follows from cause 1 (Invoke's Event branch must answer 202 with an empty payload).
Traces: lambda-function-invocation-paths#task#3.

Cause 4 of 8: InvokeAsync serves 404 instead of 202.
AWS: Smithy: InvokeAsync POST /2014-11-13/functions/{FunctionName}/invoke-async, success code 202, output member Status is the httpResponseCode and the response has no body. (The operation is @deprecated but still served.)
Emulator: 404 with the ResourceNotFoundException envelope above.
Why: the legacy invoke-async endpoint is unusable for clients that still call it.
Fix: follows from cause 1 (the InvokeAsync route must answer 202 with an empty body).
Traces: lambda-function-invocation-paths#task#4, lambda-invoke-modes-comparison#task#3.

Cause 5 of 8: Invoke with a payload that is not JSON must be refused InvalidRequestContentException, not ResourceNotFoundException.
AWS: Smithy: Invoke models InvalidRequestContentException as a 400 client error. For a body that is not parseable JSON AWS answers 400 with x-amzn-errortype 'InvalidRequestContentException' and the message "Could not parse request body into json: Could not parse payload into json: Unrecognized token '<token>': was expecting (JSON String, Number, Array, Object or token 'null', 'true' or 'false')\n at [Source: REDACTED (`StreamReadFeature.INCLUDE_SOURCE_IN_LOCATION` disabled); line: <line>, column: <column>]". Fixed text: everything except <token>, which is the first unparseable token taken from the request payload, and <line>/<column>, which are the position of the parse failure.
Emulator: 404 with x-amzn-errortype 'ResourceNotFoundException' and no $.message at all.
Why: a client sending a malformed payload is told the function does not exist, so it retries creation or re-resolves the name instead of fixing its body; the whole InvalidRequestContentException class is unreachable on this path.
Fix: the Invoke handler's request-content validation must parse the payload and serve InvalidRequestContentException with AWS's message template; reachable only once cause 1 is fixed.
Traces: lambda-function-invocation-paths#task#5.

Cause 6 of 8: DeleteFunction serves 404 instead of the recorded 204 No Content.
AWS: Smithy: DeleteFunction DELETE /2015-03-31/functions/{FunctionName}; the model's success code is defaulted (200) but the recording shows AWS answering 204 with no body for a successful delete of an existing function.
Emulator: 404.
Why: teardown of a function reports failure, so provisioning tooling treats a successful cleanup as an error.
Fix: follows from cause 1; DeleteFunction's success path must answer 204 with an empty body.
Traces: lambda-function-invocation-paths#teardown#6, lambda-invoke-modes-comparison#teardown#7.

Cause 7 of 8: in the invoke-modes fixture the RequestResponse invoke likewise serves 404 instead of 200 with the handler's document.
AWS: 200 with the handler's JSON body, here an object with statusCode 200 and body 'hello'.
Emulator: 404; $.statusCode and $.body are both absent.
Why: as cause 2 - the comparison of invocation modes cannot be performed at all because the synchronous leg never answers.
Fix: follows from cause 1.
Traces: lambda-invoke-modes-comparison#task#2.

Cause 8 of 8: InvokeAsync with a non-JSON payload must be refused InvalidRequestContentException, not ResourceNotFoundException.
AWS: Smithy: InvokeAsync models InvalidRequestContentException as a 400 client error. AWS answers 400 with x-amzn-errortype 'InvalidRequestContentException' and the same message template as cause 5, the <token> being the first unparseable token of the InvokeArgs payload.
Emulator: 404 with x-amzn-errortype 'ResourceNotFoundException' and no $.message.
Why: as cause 5, on the invoke-async route: the malformed-content refusal is indistinguishable from a missing function.
Fix: the InvokeAsync handler's request-content validation (same template as Invoke); reachable only once cause 1 is fixed.
Traces: lambda-invoke-modes-comparison#task#5.

## Evidence
Cause 1 (lambda-function-invocation-paths#setup#1 and lambda-invoke-modes-comparison#setup#1, CreateFunction): status expected 201, got 400. Every expected output member is missing: Description (expected ''), TracingConfig ({'Mode': 'PassThrough'}), SnapStart ({'OptimizationStatus': 'Off', 'ApplyOn': 'None'}), RevisionId, LastModified, FunctionName, Runtime ('python3.12'), Version ('$LATEST'), PackageType ('Zip'), FunctionArn, MemorySize (128), Timeout (3), Handler ('index.handler'), CodeSha256, Role, RuntimeVersionConfig, CodeSize (174), State ('Pending'), StateReason ('The function is being created.'), StateReasonCode ('Creating'), LoggingConfig ({'LogFormat': 'Text', 'ApplicationLogLevel': None, 'LogGroup': '/aws/lambda/<function-name>', 'SystemLogLevel': None}), EphemeralStorage ({'Size': 512}), Architectures (['x86_64']). No extra/error-envelope body member is reported in the 400. (The generated names, ARNs, RevisionId, LastModified and CodeSha256 in the recording are this run's values filling the template, not requirements.)

Cause 2 (#task#2, Invoke RequestResponse): status expected 200, got 404; $.statusCode missing (expected 200).

Cause 3 (#task#3, Invoke InvocationType=Event): status expected 202, got 404; body expected {} (empty payload), got {'__type': 'ResourceNotFoundException', 'Message': 'Function not found: arn:aws:lambda:<region>:<account>:function:<function-name>', 'Type': 'User'}.

Cause 4 (#task#4 and lambda-invoke-modes-comparison#task#3, InvokeAsync): status expected 202, got 404; body expected {}, got the same ResourceNotFoundException envelope.

Cause 5 (#task#5, Invoke with a non-JSON payload): status expected 400, got 404; x-amzn-errortype expected 'InvalidRequestContentException', got 'ResourceNotFoundException'; $.message missing (expected "Could not parse request body into json: Could not parse payload into json: Unrecognized token 'this': was expecting (JSON String, Number, Array, Object or token 'null', 'true' or 'false')\n at [Source: REDACTED (`StreamReadFeature.INCLUDE_SOURCE_IN_LOCATION` disabled); line: 1, column: 1]" - 'this' is the token from the request payload).

Cause 6 (#teardown#6 and lambda-invoke-modes-comparison#teardown#7, DeleteFunction): status expected 204, got 404.

Cause 7 (lambda-invoke-modes-comparison#task#2, Invoke RequestResponse): status expected 200, got 404; $.statusCode missing (expected 200); $.body missing (expected 'hello').

Cause 8 (lambda-invoke-modes-comparison#task#5, InvokeAsync with a non-JSON payload): status expected 400, got 404; x-amzn-errortype expected 'InvalidRequestContentException', got 'ResourceNotFoundException'; $.message missing (expected the same template with token 'not').

## Steps to Reproduce
1. git_clone(), then replay_wire_corpus().
2. Cause 1: replay fixture lambda-function-invocation-paths (step setup#1) or lambda-invoke-modes-comparison (step setup#1). Each sends CreateFunction with FunctionName=<probe name>, Runtime='python3.12', Handler='index.handler', PackageType Zip via an inline Code.ZipFile of ~174 bytes, Role=the pre-provisioned lambda execution role, MemorySize 128, Timeout 3. AWS answers 201 with the FunctionConfiguration above; the emulator answers 400 with no modeled error envelope.
3. Causes 2-6: continue replaying lambda-function-invocation-paths. task#2 Invoke (RequestResponse) -> expect 200 + the handler document, observe 404. task#3 Invoke with X-Amz-Invocation-Type: Event -> expect 202 + empty body, observe 404. task#4 InvokeAsync (POST /2014-11-13/functions/<name>/invoke-async) -> expect 202, observe 404. task#5 Invoke with a body that is not JSON (payload starting with the bare token 'this') -> expect 400 InvalidRequestContentException with AWS's parse message, observe 404 ResourceNotFoundException with no message. teardown#6 DeleteFunction -> expect 204, observe 404.
4. Causes 7-8: replay lambda-invoke-modes-comparison. task#2 Invoke (RequestResponse) -> expect 200 with statusCode 200 and body 'hello', observe 404. task#5 InvokeAsync with a body starting with the bare token 'not' -> expect 400 InvalidRequestContentException, observe 404.
5. After fixing cause 1, re-replay both fixtures end to end: causes 2-4, 6 and 7 must pass and causes 5 and 8 must then produce the InvalidRequestContentException refusal, not a 2xx and not a 404.
