Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__lexv2-models__lexv2-runtime.dialog-hook-speech-event-transcriptions-carry-resolved-slot-original-value
Issue-Key: lambda__lexv2-models__lexv2-runtime.dialog-hook-speech-event-transcriptions-carry-resolved-slot-original-value|_unpack#11|JSONDecodeError|return json.loads(gzip.decompress(base64.b64decode(header)).decode("utf-8"))
Issue-Commit: 13ffb087901bb029711d86e90f13db40df171c4f

# RecognizeUtterance speech turn with a dialog code hook returns a non-JSON value where AWS returns gzip+base64 JSON

> _Note: this issue was identified against the code base at commit `13ffb087901bb029711d86e90f13db40df171c4f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RecognizeUtterance

## Description
One net-new root cause, surviving after every other failure in this service group was skipped as OWNED by an already-filed issue.

Cause 1 of 1: a spoken RecognizeUtterance turn against a bot whose intent has an enabled dialog code hook produces a response whose JSON-carrying values cannot be parsed. Every json.loads the check performs is on a value AWS guarantees is JSON: the gzip+base64 response headers x-amz-lex-input-transcript (inputTranscript) and x-amz-lex-session-state (sessionState), and the hookPicks session attribute the Lambda hook writes with json.dumps. The replay dies inside Python's json decoder with "Expecting value: line 1 column 1 (char 0)", i.e. the decoded value was empty or was not JSON at all.

AWS: Smithy (lexruntimev2, RecognizeUtterance) binds the output members inputTranscript, sessionState, messages, interpretations and requestAttributes to response headers x-amz-lex-input-transcript, x-amz-lex-session-state, x-amz-lex-messages, x-amz-lex-interpretations and x-amz-lex-request-attributes, each target NonEmptyString @length min 1. The model's own documentation for RecognizeUtteranceResponse$inputTranscript states: "The inputTranscript field is compressed with gzip and then base64 encoded. Before you can use the contents of the field, you must decode and decompress the contents." The same gzip-then-base64 encoding applies to the other JSON-valued headers of this operation (see the lexv2 lambda-input-format and transcript-confidence-score docs the check cites). So after base64-decoding and gunzipping a header, a client gets a well-formed JSON document: a JSON string for inputTranscript (a bare quoted string, not raw text) and a JSON object for sessionState. Session attributes written by a code hook are returned verbatim, so a hook that stores json.dumps(list) must read back as that exact JSON text. The call itself succeeds (HTTP 200); there is no error code involved.

Emulator: the call returns 200, but one of those values is not JSON once decoded — base64 and gzip evidently succeed (no binascii.Error and no BadGzipFile is raised), and the decoder then fails at the very first character. That is the signature of a payload that is either empty or raw, unquoted text (for example the transcript emitted as `I would like a banana smoothie` instead of `"I would like a banana smoothie"`), or of a session attribute stored/returned as an empty string where the hook wrote a JSON array.

Why: a client cannot read the turn at all. Every AWS SDK example for RecognizeUtterance base64-decodes, gunzips and JSON-parses these headers; a non-JSON payload makes the documented decode throw, so the caller can never obtain inputTranscript, cannot inspect sessionState.intent/slots to decide the next turn, and cannot recover values its own code hook round-tripped through sessionAttributes. The failure is unconditional for speech turns, not a tolerable formatting variance.

Fix: the RecognizeUtterance response serializer for the lexv2-runtime (lexruntimev2) service — the code that encodes the header-bound members inputTranscript/sessionState/messages/interpretations/requestAttributes. Each must JSON-serialize the member value first (string members as JSON strings, structures as JSON objects), then gzip, then base64, and must never emit an empty payload for a header it sets at all (the members are @length min 1, so an absent value means the header is omitted, not sent empty). If the diverging value is instead the hook's session attribute, the fix belongs in the dialog-code-hook reply handling that merges sessionState.sessionAttributes back into stored session state, which must preserve the attribute's exact string value.

Traces: lambda__lexv2-models__lexv2-runtime.dialog-hook-speech-event-transcriptions-carry-resolved-slot-original-value.

Note on scope: the suite reports this failure's detail from its tail, so only the json/decoder.py frames are visible and the exact diverging field is not pinned down by the replay output. The three candidates above are all json.loads call sites in that one check; whichever is diverging, the requirement is the same — the value must be valid JSON after the documented decode.

## Evidence
Check: lambda__lexv2-models__lexv2-runtime.dialog-hook-speech-event-transcriptions-carry-resolved-slot-original-value — verdict [error].

Expected (AWS): RecognizeUtterance returns HTTP 200; base64-decoding then gunzipping x-amz-lex-input-transcript yields a JSON string containing the recognized text, and the same decode of x-amz-lex-session-state yields a JSON object with intent.name and intent.slots.<SlotName>.value.interpretedValue filled from the spoken audio. A dialog code hook's sessionAttributes entry is returned byte-identical to what the hook wrote (here a json.dumps'd list of transcription picks).

Actual (emulator): the replay raises while parsing one of those values:
  File "decoder.py", line 338, in decode
    obj, end = self.raw_decode(s, idx=_w(s, 0).end())
  File "decoder.py", line 356, in raw_decode
    raise JSONDecodeError("Expecting value", s, err.value) from None
  json.decoder.JSONDecodeError: Expecting value: line 1 column 1 (char 0)

"char 0" means the decoded payload began with something that is not a JSON value — an empty payload or raw unquoted text. base64 and gzip did not raise, so the transport encoding is present and only the JSON layer underneath it is wrong/missing.

The check's decode helper, matching the AWS-documented procedure:
  def _unpack(header):
      """A RecognizeUtterance header: gzip, then base64, of JSON."""
      return json.loads(gzip.decompress(base64.b64decode(header)).decode("utf-8"))

Model citation: Smithy lexruntimev2 RecognizeUtterance — output inputTranscript -> httpHeader x-amz-lex-input-transcript (NonEmptyString, @length min 1); sessionState -> httpHeader x-amz-lex-session-state (NonEmptyString, @length min 1); http {method: POST, uri: /bots/{botId}/botAliases/{botAliasId}/botLocales/{localeId}/sessions/{sessionId}/utterance, code: 200}. Doc for RecognizeUtteranceResponse$inputTranscript: "compressed with gzip and then base64 encoded".

## Steps to Reproduce
1. Create an IAM role assumable by lambda.amazonaws.com and a python3.13 Lambda function whose handler returns {"sessionState": {"dialogAction": {"type": "Delegate"}, "intent": <event intent>, "sessionAttributes": {... "hookPicks": json.dumps([...]) , "hookTranscript": event["inputTranscript"], "hookMode": event["inputMode"], "hookSource": event["invocationSource"]}}}; wait for it to be Active.
2. Create a lexv2-models bot with an en_US locale, a custom slot type (TopResolution) with values mango/banana/strawberry, an intent with dialogCodeHook.enabled = true and sample utterances containing {Fruit}, and a Required slot Fruit with a prompt. BuildBotLocale and wait for Built.
3. Grant lambda:InvokeFunction to lexv2.amazonaws.com for the bot alias, then UpdateBotAlias with botAliasLocaleSettings[en_US].codeHookSpecification.lambdaCodeHook pointing at the function (codeHookInterfaceVersion 1.0); wait for the alias to be Available.
4. Synthesize 8 kHz PCM audio of "I would like a banana smoothie" (polly SynthesizeSpeech, OutputFormat pcm, SampleRate 8000).
5. Call lexv2-runtime RecognizeUtterance with that audio, requestContentType "audio/lpcm; sample-rate=8000; sample-size-bits=16; channel-count=1; is-big-endian=false" and a fresh sessionId.
6. Decode the returned inputTranscript and sessionState headers the documented way: json.loads(gzip.decompress(base64.b64decode(header)).decode("utf-8")). Then GetSession for the same sessionId and json.loads the hookPicks session attribute.
7. Observe json.decoder.JSONDecodeError: Expecting value: line 1 column 1 (char 0) instead of a JSON string / JSON object / JSON array.
