Issue-Severity: CRITICAL
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: bedrock-runtime.invoke-model-with-response-stream-stop-sequence-cuts-the-stream
Issue-Shape-Id: com.amazonaws.bedrockruntime#AmazonBedrockFrontendService
Issue-Key: bedrock-runtime.invoke-model-with-response-stream-stop-sequence-cuts-the-stream|run#4|AssertionError|assert at >= 0, f"the unbounded request never produced {_STOP!r}: {full!r}"
Issue-Commit: ea996eb8b374c09abecbc74cf0c4b4e68ff15053

# bedrock-runtime InvokeModelWithResponseStream: the streamed native Nova generation is the constant emulator-notice string, so a stopSequences-bounded stream can never be the unbounded text cut at the sequence

> _Note: this issue was identified against the code base at commit `ea996eb8b374c09abecbc74cf0c4b4e68ff15053`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
InvokeModelWithResponseStream

## Description
Cause 1 of 1: the streamed native (InvokeModelWithResponseStream) generation stage emits a constant notice sentence instead of text responsive to the request's `messages`, so the native-body `inferenceConfig.stopSequences` contract on the streaming path cannot be exercised at all.

This is the SAME root cause already filed as 20261028T194707Z-bedrock-runtime-generation-stage-serves-a-constant-emulator.md (its Cause 1, 'every text block on every inference entry point carries a constant emulator-notice sentence'). That issue does NOT carry this check's replay key — the replay report did not mark this check as owned — so it is filed here to add the key to the record. A fixer should treat it as the same defect and close it together with that issue; it is not a second, independent defect.

AWS: Smithy (services/service-com-amazonaws-bedrockruntime-amazonbedrockfrontendservice/smithy-model/com-amazonaws-bedrockruntime-amazonbedrockfrontendservice.json) models InvokeModelWithResponseStream -> POST /model/{modelId}/invoke-with-response-stream, 200, output `body` (required, ResponseStream, @streaming, httpPayload) plus required `contentType` header. The frames of that stream carry the model's native response; for Amazon Nova the request body is {messages, inferenceConfig} and the stream delivers contentBlockDelta frames with delta.text plus exactly one messageStop frame carrying stopReason. The model does not word the generated text (recorded behavior only for its content), so the requirement is the RULE the recording shows: (a) the text is responsive to the prompt — a prompt 'Write the integers from 1 to 12 in ascending order, separated by single spaces. Output nothing else.' with temperature 0.0 / topK 1 comes back as those integers; and (b) with `inferenceConfig.stopSequences = ['7']` the streamed text is the unbounded text truncated at (and including) the first occurrence of that sequence, and nothing after it — the documented Nova request schema (https://docs.aws.amazon.com/nova/latest/userguide/complete-request-schema.html) makes stopSequences a generation-halting rule, not a post-filter.

Emulator: the stream's reassembled deltas are the fixed string 'No language model runs in this emulator. <modelId> generated no text for this request. The request carried <n> message(s) and <m> input token(s).' Its FIXED text is those two sentences; the only variable parts are the modelId echoed from the request and the two counts derived from the request. The status is 200 and one messageStop frame is emitted with a stopReason, so the reply is presented as a successful, complete generation — but the digits the prompt asked for never appear, hence the unbounded stream contains no '7' to cut at and the stopSequences differential is ungradable.

Why: a client cannot exercise the streaming native-inference data plane. It cannot validate prompt construction, cannot test instruction following over the event stream, and specifically cannot test that stopSequences bounds a streamed generation — the bounded and unbounded streams are byte-identical apart from token counts, so a client's own stop-sequence handling bug is indistinguishable from the emulator producing no generation.

Fix: the shared generation stage the InvokeModelWithResponseStream handler calls to produce the native Nova response content and the deltas the event-stream serializer fragments — it must derive the text from the request's `messages` rather than emit a constant notice, and the existing stop-sequence truncation must then be applied to that derived text on the streaming path exactly as on the unary path. (The sibling issue records that no model runtime exists in this platform and that a rule-based text synthesiser was refused at the merge gate, so closing this needs the platform-level capability, not a service-crate patch.)

Traces: bedrock-runtime.invoke-model-with-response-stream-stop-sequence-cuts-the-stream.

## Evidence
Behavioral suite simparity-behavioral-aws-v1, check bedrock-runtime.invoke-model-with-response-stream-stop-sequence-cuts-the-stream, verdict [mismatch]:

  File "check_bedrock_runtime_invoke_model_with_response_stream_stop_sequence_cuts_the_stream.py", line 53, in run
    assert at >= 0, f"the unbounded request never produced {_STOP!r}: {full!r}"
  AssertionError: the unbounded request never produced '7': 'No language model runs in this emulator. amazon.nova-lite-v1:0 generated no text for this request. The request carried 1 message(s) and 22 input token(s).'

Expected (AWS): the unbounded stream's reassembled deltas contain the integers 1..12 separated by single spaces, so '7' is present; the stream requested with inferenceConfig.stopSequences=['7'] reassembles to exactly that text truncated through its first '7' and nothing after it.

Observed (emulator): HTTP 200, one messageStop frame with a stopReason, reassembled text = the constant two-sentence notice above. The only parts of that message that vary are the modelId ('amazon.nova-lite-v1:0', echoed from the request) and the counts ('1 message(s)', '22 input token(s)', derived from the request); the two sentences themselves are fixed text the emulator always serves. No prompt content, and in particular no digit from the requested sequence, ever appears, so the stopSequences differential the check performs can never be reached.

Model evidence (smithy_query, services/service-com-amazonaws-bedrockruntime-amazonbedrockfrontendservice/smithy-model/com-amazonaws-bedrockruntime-amazonbedrockfrontendservice.json): InvokeModelWithResponseStream -> 200 POST /model/{modelId}/invoke-with-response-stream; output.body required ResponseStream (streaming, httpPayload), output.contentType required header; errors include ValidationException (400), ModelStreamErrorException (424).

## Steps to Reproduce
1. git_clone the repo and let the behavioral suite build and boot the emulator.
2. Re-replay bedrock-runtime.invoke-model-with-response-stream-stop-sequence-cuts-the-stream.
3. Unbounded call: invoke_model_with_response_stream(modelId='amazon.nova-lite-v1:0', contentType='application/json', accept='application/json', body=json.dumps({'messages':[{'role':'user','content':[{'text':'Write the integers from 1 to 12 in ascending order, separated by single spaces. Output nothing else.'}]}],'inferenceConfig':{'maxTokens':64,'temperature':0.0,'topK':1}}).encode()). Concatenate contentBlockDelta.delta.text over the event stream. Expected: the integers 1..12 space-separated (so '7' occurs). Observed: 'No language model runs in this emulator. amazon.nova-lite-v1:0 generated no text for this request. The request carried 1 message(s) and 22 input token(s).'
4. Bounded call: repeat step 3 with inferenceConfig additionally carrying stopSequences=['7']. Expected: the step-3 text truncated through its first '7' and nothing after it. Observed: the same constant notice, so the two reassembled streams are indistinguishable apart from the echoed token count.
