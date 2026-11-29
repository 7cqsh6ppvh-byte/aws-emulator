Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: polly.start-speech-synthesis-task-generative-speech-marks-rejected
Issue-Shape-Id: com.amazonaws.polly#Parrot_v1
Issue-Key: polly.start-speech-synthesis-task-generative-speech-marks-rejected|run#15|AssertionError|assert keys == [marks_key], f"objects in the check's bucket: {keys!r}"
Issue-Commit: 34b3534f05050f63bbe7bf08922dbda3b89b0e7d

# polly: the speech-mark object a StartSpeechSynthesisTask writes omits the '.' separator between OutputS3KeyPrefix and the TaskId (<prefix><TaskId>.marks instead of <prefix>.<TaskId>.marks)

> _Note: this issue was identified against the code base at commit `34b3534f05050f63bbe7bf08922dbda3b89b0e7d`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartSpeechSynthesisTask

## Description
Cause 1 of 1: the S3 key StartSpeechSynthesisTask writes its output under concatenates OutputS3KeyPrefix with the TaskId with nothing between them, so the object AWS would put at <prefix>.<TaskId>.<suffix> appears at <prefix><TaskId>.<suffix>.
Failing check: polly.start-speech-synthesis-task-generative-speech-marks-rejected.

Note on overlap: this is the same root cause as Cause 2 of the open issue 20261127T095437Z-polly-asynchronous-synthesis-and-billing-diverge-generative-speech.md, but the replay key that issue carries for THIS check is the earlier generative-marks refusal (_refusal#5, "Polly accepted a task it should have refused"), which now passes — the check has moved on to the key-separator assertion and is not marked as owned by the suite. It is filed here so the separator defect is gated by this check id too; a fixer closing that issue's Cause 2 closes this one, and should re-replay this check as well.

AWS: Smithy (services/service-com-amazonaws-polly-parrot-v1/smithy-model/com-amazonaws-polly-parrot-v1.json) models StartSpeechSynthesisTaskInput$OutputS3KeyPrefix as a string with pattern ^[0-9a-zA-Z\/\!\-_\.\*\'\(\):;\$@=+\,\?&]{0,800}$ and documents SynthesisTask$OutputUri only as "Pathway for the output speech file", so the key template is recorded behavior only. The recording shows a completed task writing exactly ONE object whose key is <OutputS3KeyPrefix>.<TaskId>.<suffix>, where the two '.' characters are the fixed text, OutputS3KeyPrefix comes from the request, TaskId is the id the task was minted with, and the suffix follows OutputFormat ('marks' for OutputFormat=json, 'mp3' for mp3). A request naming no prefix writes <TaskId>.<suffix> at the bucket root. SynthesisTask$OutputUri announces that same key.
Emulator: writes the prefix and the task id with no separator. Replay, for OutputS3KeyPrefix='marks', OutputFormat='json', SpeechMarkTypes=['word'], Engine='neural': the bucket holds ['marks<TaskId>.marks'] where the only object may be 'marks.<TaskId>.marks'. The announced OutputUri carries the same malformed key.
Why: a client that composes the output key itself from the prefix and the TaskId it got back — the documented <prefix>.<TaskId>.<ext> form — gets NoSuchKey from GetObject/HeadObject and never finds the audio or the speech marks; a client that lists by a prefix ending in a delimiter finds the object under a name AWS would not have used, and any key-derived bucket policy or lifecycle rule keyed on the '.' boundary does not match.
Fix: the output-location derivation in the operation's handler (output_key() in services/service-com-amazonaws-polly-parrot-v1/src/ops/start_speech_synthesis_task.rs, which formats "{prefix}{task_id}.{suffix}"), which must insert the '.' when a prefix is present and must stay bare when it is absent; the same derived key feeds the stored task's output delivery and the announced OutputUri, so both move together.
Traces: polly.start-speech-synthesis-task-generative-speech-marks-rejected.

## Evidence
Behavioral suite replay against this checkout: 55/68 passed (80.9%); polly 54/66 (82%), 12 failed. bootstrap_signal=false — the emulator served every call.

polly.start-speech-synthesis-task-generative-speech-marks-rejected [mismatch]
  The generative-engine refusal earlier in the check now PASSES (400 ValidationException "The selected speech mark type - word - is not supported for this engine: generative", no task), and the follow-up neural task completes with Engine='neural'. The check then fails on the object the neural task wrote:
  assert keys == [marks_key]  where marks_key = f"marks.{task_id}.marks"
  AssertionError: objects in the check's bucket: ['marksd28ea1d6-d6b5-4ddc-9f19-9ac0e1987743.marks']
  expected: ['marks.d28ea1d6-d6b5-4ddc-9f19-9ac0e1987743.marks']
  (the task id is a per-run value; the requirement is the '.' between the request's OutputS3KeyPrefix and the TaskId)

Request replayed: StartSpeechSynthesisTask(Engine='neural', OutputFormat='json', OutputS3BucketName=<bucket>, OutputS3KeyPrefix='marks', SpeechMarkTypes=['word'], Text='Every spoken word gets its own mark', VoiceId='Ruth'), polled with GetSpeechSynthesisTask until TaskStatus='completed', then ListObjectsV2 on the bucket.

Assertions the wrong key prevented from running (still required): the marks object's lines are JSON objects of type 'word' whose values spell the words of Text in order and whose start/end byte offsets frame exactly that word in Text.

## Steps to Reproduce
Boot the emulator from this checkout, then:

1. CreateBucket(<bucket>) in the emulator's region.
2. StartSpeechSynthesisTask(Engine='neural', OutputFormat='json', SpeechMarkTypes=['word'], Text='Every spoken word gets its own mark', VoiceId='Ruth', OutputS3BucketName=<bucket>, OutputS3KeyPrefix='marks').
3. Poll GetSpeechSynthesisTask(TaskId=<TaskId>) until TaskStatus='completed'.
4. ListObjectsV2(Bucket=<bucket>). Expected exactly one key, 'marks.<TaskId>.marks'; the emulator writes 'marks<TaskId>.marks'. SynthesisTask$OutputUri must end in that same '/<bucket>/marks.<TaskId>.marks'.
5. Repeat with OutputFormat='mp3' and OutputS3KeyPrefix='narration-drafts/': expected 'narration-drafts/.<TaskId>.mp3'. With no OutputS3KeyPrefix at all the key must remain '<TaskId>.mp3' (no leading '.').
6. GetObject the marks key: each line must be a JSON object with type 'word', value equal to a word of Text, and start/end byte offsets that frame that word in Text.

Re-replay to confirm: polly.start-speech-synthesis-task-generative-speech-marks-rejected.
