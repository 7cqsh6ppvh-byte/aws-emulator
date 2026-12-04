Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: transcribe.start-call-analytics-job-reused-name-rejected
Issue-Shape-Id: com.amazonaws.transcribe#Transcribe
Issue-Key: transcribe.start-call-analytics-job-reused-name-rejected|run#24|KeyError|assert output["JobName"] == name, f"output names job {output.get('JobName')!r}, not {name!r}"
Issue-Commit: 846fe1b080cebe951cd5e4ad8496c35dbf48d6fe

# A completed Call Analytics job's output document is written in the batch-transcription envelope (lowercase jobName/results), so it carries no top-level JobName and none of the Call Analytics schema

> _Note: this issue was identified against the code base at commit `846fe1b080cebe951cd5e4ad8496c35dbf48d6fe`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartCallAnalyticsJob

## Description
1 cause.

Cause 1 of 1: the JSON document a COMPLETED Call Analytics job serves at the location it reports (CallAnalyticsJob.Transcript.TranscriptFileUri, i.e. <output folder>/analytics/<CallAnalyticsJobName>.json) is built with the BATCH TRANSCRIPTION job's envelope instead of the Call Analytics output schema, so a client reading it cannot find the job the document belongs to: there is no top-level `JobName` member at all. Failing check: transcribe.start-call-analytics-job-reused-name-rejected.

AWS: the Smithy model describes only the LOCATION, not the document — StartCallAnalyticsJob takes `OutputLocation` (target Uri, @length 1..2000, @pattern ^(s3://|http(s*)://).+$) and a finished job reports `CallAnalyticsJob$Transcript` (Transcript$TranscriptFileUri, "The Amazon S3 location of your transcript. You can use this URI to access or download your transcript"). The document's schema is therefore recorded behavior only. What the recording shows is that the Call Analytics output document is a DIFFERENT, PascalCase-keyed document from a batch transcription's: its top level carries `JobName` (the CallAnalyticsJobName the start request named), `JobStatus` (the terminal CallAnalyticsJobStatus, COMPLETED), `AccountId`, `LanguageCode`, the per-turn `Transcript` list, `ChannelDefinitions` as the request named them, `ConversationCharacteristics` and `Categories` (with `MatchedCategories`/`MatchedDetails`). The requirement exercised here is the identity member: the document served at the reported location names its own job, `JobName` == the CallAnalyticsJobName of the job that produced it. The job name, bucket and folder of any one run are values filling that template, never part of it.

Emulator: the Call Analytics completion path reports and serves the document, and it parses as JSON, but it is the batch-transcription envelope: `{"jobName": ..., "accountId": ..., "status": ..., "results": {"transcripts": [{"transcript": ""}], "items": [], "audio_segments": []}}` — lowercase `jobName` and no PascalCase `JobName`, `JobStatus`, `LanguageCode`, `Transcript`, `ChannelDefinitions`, `ConversationCharacteristics` or `Categories` member anywhere. The check reads the document and fails with `KeyError: 'JobName'` at `assert output["JobName"] == name`. Source of the reuse: services/service-com-amazonaws-transcribe-transcribe/src/state/jobs.rs — `impl JobOutputs for CallAnalyticsJobRecord::output_objects` (around line 2216-2230) builds each object with the shared `transcript_object(uri, &self.name, &self.status)`, which bodies it with `transcript_document(job_name, status)` (same file, around line 1823), the transcription-family envelope.

Why: a client that follows the one documented workflow of this family — start a Call Analytics job, poll GetCallAnalyticsJob to COMPLETED, fetch the reported Transcript.TranscriptFileUri (or list the <folder>/analytics/ prefix and read each file) — gets a document in a schema no Call Analytics consumer can read. Every reader keyed on the AWS document crashes with a KeyError/None on `JobName`, `JobStatus`, `Transcript`, `Categories` or `ConversationCharacteristics` rather than reading an empty-but-shaped result, and a consumer that collects several jobs' outputs from one prefix cannot even attribute a document to the job that wrote it, because the only name present is under a key it does not look at. There is no status or error a caller can key on to detect this: the job reports COMPLETED and the fetch succeeds.

Fix: the Call Analytics output-document builder in services/service-com-amazonaws-transcribe-transcribe/src/state/jobs.rs — this family must render its own document rather than reuse `transcript_document`: a sibling builder (e.g. `call_analytics_document`) whose top level carries `JobName` (the record's name), `JobStatus` (the record's terminal status), `AccountId`, `LanguageCode` (the language the record identified), `ChannelDefinitions` as the record stored them, and the `Transcript`, `ConversationCharacteristics` and `Categories` members present and empty rather than absent, wired in from `impl JobOutputs for CallAnalyticsJobRecord::output_objects` (and the redacted twin beside it). The reported-location and S3 write paths are not at fault: the address is served and the bytes stored are the ones this builder produced.

Related but NOT covering this: open issue 20261118T015953Z-transcribe-a-completed-transcription-job-serves-a-transcript-document.md is about the EMPTY transcript text inside the batch transcription document (StartTranscriptionJob), and the s3-side issues 20261112T121939Z / 20261125T014745Z record that same empty transcription document from the wire corpus; none of them names the Call Analytics document's envelope or its missing JobName, and the replay reports this check as owned by no open issue.

Traces: transcribe.start-call-analytics-job-reused-name-rejected.

## Evidence
Check transcribe.start-call-analytics-job-reused-name-rejected, verdict error.

Expected (AWS): the document served at the COMPLETED Call Analytics job's reported Transcript.TranscriptFileUri — stored at <OutputLocation folder>/analytics/<CallAnalyticsJobName>.json — has a top-level `JobName` equal to the CallAnalyticsJobName the start named, alongside the rest of the Call Analytics output schema (`JobStatus`, `AccountId`, `LanguageCode`, `Transcript`, `ChannelDefinitions`, `ConversationCharacteristics`, `Categories`).

Actual (emulator): the object IS at that key and parses as JSON, but it has no `JobName` member; it is the batch-transcription envelope with lowercase `jobName`/`accountId`/`status` and a `results` object. Harness output:

  File "check_transcribe_start_call_analytics_job_reused_name_rejected.py", line 138, in run
    assert output["JobName"] == name, f"output names job {output.get('JobName')!r}, not {name!r}"
  KeyError: 'JobName'

The bucket, folder (`analytics-a/`) and generated job name are this run's values; the requirement is that the document names its own job under `JobName`. Corroborating source: services/service-com-amazonaws-transcribe-transcribe/src/state/jobs.rs, `impl JobOutputs for CallAnalyticsJobRecord` (~line 2216) bodies each output object with `transcript_object(...)` → `transcript_document(job_name, status)` (~line 1823), which emits `{"jobName", "accountId", "status", "results": {"transcripts", "items", "audio_segments"}}`.

Everything the check asserted before this point passed: the duplicate-name ConflictException ("The requested job name already exists. Use a different job name."), the job reaching COMPLETED, its ChannelDefinitions round-trip, and the presence of the object at analytics-a/analytics/<name>.json.

## Steps to Reproduce
1. s3.create_bucket(Bucket=<bucket>) and s3.put_object(Bucket=<bucket>, Key="calls/call.wav", Body=<3 s 8 kHz two-channel PCM WAV>).
2. transcribe.start_call_analytics_job(CallAnalyticsJobName=<name>, Media={"MediaFileUri": "s3://<bucket>/calls/call.wav"}, OutputLocation="s3://<bucket>/analytics-a/", ChannelDefinitions=[{"ChannelId":0,"ParticipantRole":"AGENT"},{"ChannelId":1,"ParticipantRole":"CUSTOMER"}]).
3. Poll transcribe.get_call_analytics_job(CallAnalyticsJobName=<name>) until CallAnalyticsJobStatus is COMPLETED (it is).
4. s3.get_object(Bucket=<bucket>, Key="analytics-a/analytics/<name>.json") and json.loads the body.
5. The parsed document has no "JobName" key (KeyError); it carries lowercase "jobName"/"accountId"/"status" plus "results", where AWS serves the Call Analytics output schema whose top-level JobName is the job's own name.
Replay: transcribe.start-call-analytics-job-reused-name-rejected.
