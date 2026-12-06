Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__lexv2-models.spoken-turn-hook-event-lists-one-to-three-scored-transcriptions
Issue-Key: lambda__lexv2-models.spoken-turn-hook-event-lists-one-to-three-scored-transcriptions|run#25|AssertionError|assert row["kinds"] == {"transcription": "str", "rawTranscription": "str",
Issue-Commit: e24582bdf5eadbb2e17da9b2a6cac93db78f6f7b

# lambda__lexv2-models: a spoken turn's code-hook event lists transcriptions whose rawTranscription is null, so the hook never sees the unformatted transcript

> _Note: this issue was identified against the code base at commit `e24582bdf5eadbb2e17da9b2a6cac93db78f6f7b`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RecognizeUtterance

## Description
1 net-new cause on the Lex V2 speech code-hook event of this heading.

Cause 1 of 1: on a speech (RecognizeUtterance) turn, every entry of the code-hook event's `transcriptions` list is delivered with `rawTranscription` set to null instead of a string.

AWS:      Recorded behavior only — the code-hook event is not a Smithy shape (the lexruntimev2 model has no Transcription shape; `RecognizeUtterance` only models the wire envelope: output members `inputMode` (x-amz-lex-input-mode), `sessionState` (x-amz-lex-session-state), etc.). AWS reference: Lex V2 'Interpreting the input event format' (lambda-input-format) and 'Using transcript confidence scores'. For a spoken turn Lex V2 hands the function one to three transcription alternatives, and EACH entry carries three populated members: `transcription` (the formatted transcript, a string), `rawTranscription` (the same utterance before Lex's formatting/normalisation, a string) and `transcriptionConfidence` (a number in 0..1). Confidence scores and raw transcripts are produced for 8 kHz audio input.

Emulator: the event's `inputMode`, the matched intent and the `transcriptions` list are all present and the confidence is numeric, but `rawTranscription` is absent/None on the entries: the check's handler, which reports the JSON type of each member back through a session attribute, records field types {'transcription': 'str', 'rawTranscription': 'None', 'transcriptionConfidence': 'number'} where {'transcription': 'str', 'rawTranscription': 'str', 'transcriptionConfidence': 'number'} is due. The member is therefore either omitted or serialised as JSON null for every alternative.

Why:      `rawTranscription` is the only statement of what the user actually said before Lex normalised it. A hook that logs the literal utterance, re-ranks alternatives against the raw text, or does its own matching on the unformatted string reads None and either crashes or silently falls back to the formatted text; nothing in the event lets the function recover the raw form.

Fix:      The code-hook event builder on the lexv2-runtime speech path behind RecognizeUtterance — populate each transcription entry's `rawTranscription` alongside the `transcription` and `transcriptionConfidence` it already emits.

Traces:   lambda__lexv2-models.spoken-turn-hook-event-lists-one-to-three-scored-transcriptions.

Related, does not cover this: the open 20261202T030634Z-lambda-lexv2-models-lexv2-runtime-8-net-new-5958f4.md (transcriptions absent entirely) and 20261204T011732Z-lambda-lexv2-models-lexv2-runtime-6-net-new-9124b5.md (entries carry no resolvedContext) describe the same list on the text path under a different heading; neither carries this check's replay key and neither names `rawTranscription`, so this is filed separately and a fixer should read them alongside it.

## Evidence
Check lambda__lexv2-models.spoken-turn-hook-event-lists-one-to-three-scored-transcriptions, mismatch at line 250 of the check:

  assert row["kinds"] == {"transcription": "str", "rawTranscription": "str", "transcriptionConfidence": "number"}
  AssertionError: transcription 0 has field types {'transcription': 'str', 'rawTranscription': 'None', 'transcriptionConfidence': 'number'}

Expected (AWS): each of the 1..3 transcription entries has a non-blank string `transcription`, a non-blank string `rawTranscription`, and a numeric `transcriptionConfidence` in 0..1.
Actual (emulator): `rawTranscription` is None (absent/null) on the entries; the other two members are of the right kind.

The assertions that already pass on the emulator: inputMode == 'Speech', the hook ran for the matched intent, `transcriptions` is a list, and its length is between 1 and 3. The intent name and audio text in this replay are the check's own bot configuration; the requirement is the presence and type of `rawTranscription` on every entry, not those values.

## Steps to Reproduce
1. Create an IAM role assumable by lambda.amazonaws.com and a python3.13 Lambda function whose handler copies each entry of event['transcriptions'] (transcription, rawTranscription, transcriptionConfidence) into a session attribute as JSON and returns sessionState.dialogAction Close with intent state Fulfilled.
2. Create an IAM role assumable by lexv2.amazonaws.com; CreateBot, CreateBotLocale (en_US, nluIntentConfidenceThreshold 0.4), CreateIntent with sample utterances and fulfillmentCodeHook enabled, BuildBotLocale and wait for Built.
3. lambda:AddPermission for principal lexv2.amazonaws.com on the bot-alias ARN, then UpdateBotAlias with botAliasLocaleSettings[en_US].codeHookSpecification.lambdaCodeHook naming the function; wait for the alias to be Available with the code hook.
4. Synthesize 8 kHz PCM audio of one of the sample utterances and call RecognizeUtterance with requestContentType 'audio/lpcm; sample-rate=8000; sample-size-bits=16; channel-count=1; is-big-endian=false'.
5. Gunzip/base64-decode the x-amz-lex-session-state response and read the hook's session attribute: every transcription entry's rawTranscription is null instead of the unformatted transcript string.
Then re-replay lambda__lexv2-models.spoken-turn-hook-event-lists-one-to-three-scored-transcriptions.
