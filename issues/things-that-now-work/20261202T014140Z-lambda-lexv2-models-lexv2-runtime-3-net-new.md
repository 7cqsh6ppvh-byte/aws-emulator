Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: lambda__lexv2-models__lexv2-runtime.dialog-hook-speech-event-transcriptions-carry-resolved-slot-original-value lambda__lexv2-models__lexv2-runtime.hook-event-response-content-type-follows-the-requested-response-not-the-input-mode lambda__lexv2-models__lexv2-runtime.speech-reply-without-a-locale-voice-rejected-before-the-hook-runs
Issue-Key: lex-runtime-v2|RecognizeUtterance|DependencyFailedException
Issue-Key: lambda__lexv2-models__lexv2-runtime.speech-reply-without-a-locale-voice-rejected-before-the-hook-runs|run#15|AssertionError|assert got == ("ValidationException",
Issue-Commit: 9e23bd1fdfe3ee2cd80684a875e1a5664ccce873

# lambda__lexv2-models__lexv2-runtime: 3 net-new causes on the speech leg of RecognizeUtterance — an audio request body is refused with an emulator-authored 424 instead of transcribed, an audio responseContentType is refused instead of synthesized, and the voiceless-locale case answers that 424 instead of AWS's ValidationException

> _Note: this issue was identified against the code base at commit `9e23bd1fdfe3ee2cd80684a875e1a5664ccce873`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
RecognizeUtterance

## Description
RecognizeUtterance's speech leg is not served: both directions are refused with sentences the emulator writes itself, and the one speech refusal AWS does make is therefore never reachable. Three independent causes; all three must be closed before this issue is submitted. Related, already-fixed issues wrote these refusals down as the emulator's behaviour (20261124T000210Z-lex-runtime-v2-recognizeutterance-error-response.md, 20261124T092509Z-lex-runtime-v2-recognizeutterance-maintainability.md) — neither of them claimed the speech path works, and the three causes below are what the behavioural replay now requires of it.

Cause 1 of 3: an audio request body is refused instead of transcribed.
AWS: Smithy lexv2-runtime RecognizeUtterance — POST .../sessions/{sessionId}/utterance, requestContentType is a required Content-Type header and inputStream is the streaming payload; a PCM/LPCM audio content type (e.g. 'audio/lpcm; sample-rate=8000; sample-size-bits=16; channel-count=1; is-big-endian=false') is an accepted audio input. AWS transcribes it and serves the turn 200: x-amz-lex-input-mode 'Speech', x-amz-lex-input-transcript carrying the recognized text, and the code-hook event for that turn carries inputMode Speech, the transcript and the transcriptions list.
Emulator: the call is refused 424 DependencyFailedException with 'requestContentType audio/lpcm; sample-rate=8000; sample-size-bits=16; channel-count=1; is-big-endian=false declares audio input, which this emulator cannot transcribe; send the utterance as text/plain; charset=utf-8' — a sentence AWS never emits, on a request AWS answers 200.
Why: every voice client is locked out: no speech turn can be exercised at all, and the refusal it does get is an error class (424 DependencyFailedException, 'a dependency failed') that misreports the cause, so client retry/alerting logic takes the wrong branch.
Fix: the RecognizeUtterance handler's audio-input path in the lexv2-runtime crate — accept the modelled audio request content types, produce an input transcript for the body, and run the normal turn (inputMode Speech) instead of refusing.
Traces: check id lambda__lexv2-models__lexv2-runtime.dialog-hook-speech-event-transcriptions-carry-resolved-slot-original-value.

Cause 2 of 3: an audio responseContentType is refused instead of answered with synthesized speech.
AWS: RecognizeUtterance's responseContentType header selects the reply encoding; for 'audio/pcm' AWS answers 200 with contentType 'audio/pcm' and the synthesized speech in audioStream, while the code-hook event for that turn reports responseContentType 'audio/pcm' — i.e. the event's responseContentType follows what the CALLER asked for, independently of the turn's inputMode.
Emulator: the call is refused 424 DependencyFailedException 'responseContentType audio/pcm requests synthesized speech, which this emulator cannot produce; ask for text/plain;charset=utf-8'.
Why: a client that asks for audio replies (an IVR or voice front end) cannot complete a single turn, and cannot observe the documented rule that the hook's responseContentType mirrors the request.
Fix: the RecognizeUtterance response path — honour an audio responseContentType (serve the synthesized payload in audioStream with a matching contentType) and carry the requested responseContentType into the code-hook event.
Traces: check id lambda__lexv2-models__lexv2-runtime.hook-event-response-content-type-follows-the-requested-response-not-the-input-mode.

Cause 3 of 3: asking for speech from a locale with no voice settings answers the emulator's 424 instead of AWS's ValidationException.
AWS: when the addressed bot locale has no voiceSettings, a request for an audio responseContentType is refused — before any code hook runs — with code ValidationException (HTTP 400, modelled on RecognizeUtterance) and the message 'Invalid Request: Speech output is not supported without voice settings'; the whole sentence is fixed text. The turn's hook must not have been invoked.
Emulator: ('DependencyFailedException', 'responseContentType audio/pcm requests synthesized speech, which this emulator cannot produce; ask for text/plain;charset=utf-8') — wrong code (424 instead of 400), wrong class (a dependency failure instead of a request-validation failure) and an emulator-authored message, for every locale regardless of its voiceSettings.
Why: a client validating its bot configuration cannot tell a missing-voice misconfiguration (its own fault, 400) from a dependency failure (retryable, 424); the correct refusal is unreachable while Cause 2 refuses everything.
Fix: the responseContentType validation step of RecognizeUtterance/PutSession — resolve the locale's voiceSettings and refuse a speech response with the ValidationException above, ordered before code-hook invocation.
Traces: check id lambda__lexv2-models__lexv2-runtime.speech-reply-without-a-locale-voice-rejected-before-the-hook-runs.

## Evidence
Cause 1 — expected a 200 speech turn whose hook event carries the transcript and transcriptions. Actual: "botocore.errorfactory.DependencyFailedException: An error occurred (DependencyFailedException) when calling the RecognizeUtterance operation: requestContentType audio/lpcm; sample-rate=8000; sample-size-bits=16; channel-count=1; is-big-endian=false declares audio input, which this emulator cannot transcribe; send the utterance as text/plain; charset=utf-8".

Cause 2 — expected the hook event's responseContentType to be the requested 'audio/pcm' on a 200 turn. Actual: "botocore.errorfactory.DependencyFailedException: An error occurred (DependencyFailedException) when calling the RecognizeUtterance operation: responseContentType audio/pcm requests synthesized speech, which this emulator cannot produce; ask for text/plain;charset=utf-8".

Cause 3 — assertion `assert got == ("ValidationException", "Invalid Request: Speech output is not supported without voice settings")`. Actual: "an audio reply from a voiceless locale was answered ('DependencyFailedException', 'responseContentType audio/pcm requests synthesized speech, which this emulator cannot produce; ask for text/plain;charset=utf-8')".

## Steps to Reproduce
Setup: Lambda function + role; Lex V2 bot with an en_US locale (built), a version, and an alias whose botAliasLocaleSettings[en_US].codeHookSpecification.lambdaCodeHook names the function; the intent's dialog and fulfillment code hooks enabled.

Cause 1: call RecognizeUtterance with requestContentType 'audio/lpcm; sample-rate=8000; sample-size-bits=16; channel-count=1; is-big-endian=false', an audio inputStream and responseContentType 'text/plain; charset=utf-8' — observe the 424 refusal instead of a 200 turn with x-amz-lex-input-mode Speech and an input transcript.

Cause 2: call RecognizeUtterance with a text/plain body and responseContentType 'audio/pcm' on a locale that HAS voiceSettings — observe the 424 refusal instead of a 200 whose contentType is audio/pcm, and the hook event reporting responseContentType 'audio/pcm'.

Cause 3: build a locale with NO voiceSettings and call RecognizeUtterance with responseContentType 'audio/pcm' — compare the refusal to ('ValidationException', 'Invalid Request: Speech output is not supported without voice settings') and confirm the code hook did not run.
