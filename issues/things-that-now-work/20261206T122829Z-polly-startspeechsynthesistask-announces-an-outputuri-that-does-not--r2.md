Issue-Source: trace-sweep-divergence
Issue-Trace: polly-speech-synthesis-task-lifecycle
Issue-Step: task#2
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: polly-speech-synthesis-task-lifecycle
Issue-Shape-Id: com.amazonaws.polly#Parrot_v1
Issue-Key: polly|StartSpeechSynthesisTask|2xx->2xx|$.SynthesisTask.OutputUri
Issue-Commit: 0051fb98a5ec107644c0c207080dfeac2963beb1

# Polly StartSpeechSynthesisTask announces an OutputUri that does not address the task's output object

> _Note: this issue was identified against the code base at commit `0051fb98a5ec107644c0c207080dfeac2963beb1`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
StartSpeechSynthesisTask

## Description
StartSpeechSynthesisTask answers 200 with a SynthesisTask whose OutputUri does not identify the object the task writes, so the replay comparator reports `$.SynthesisTask.OutputUri: resource_not_identified` rather than a mere host/port difference.

Cause 1 of 1: SynthesisTask$OutputUri is rooted at an authority that neither the request arrived on nor serves the output object.

AWS: Smithy (services/service-com-amazonaws-polly-parrot-v1/smithy-model/com-amazonaws-polly-parrot-v1.json) models StartSpeechSynthesisTask -> StartSpeechSynthesisTaskOutput$SynthesisTask, and SynthesisTask$OutputUri is documented as "Pathway for the output speech file"; the request's OutputS3BucketName (@pattern ^[a-z0-9][\.\-a-z0-9]{1,61}[a-z0-9]$) and optional OutputS3KeyPrefix (@pattern ^[0-9a-zA-Z\/\!\-_\.\*\'\(\):;\$@=+\,\?&]{0,800}$) are what the object is addressed under. On AWS the value is an object-store pathway that a client can follow to GET the object, addressed path-style beneath the endpoint that SERVES object storage, with the object key being `<OutputS3KeyPrefix><TaskId>.<extension-of-OutputFormat>` — i.e. the key is derived from the very TaskId the same response reports, so the response is self-consistent and the pathway is resolvable from the client that made the call. The recorded response shows that shape: an object-store authority, then `/<bucket>/<taskId>.mp3`. The concrete recorded authority (AWS's own S3 host) and the recorded task UUID are per-environment/per-run values and are NOT the requirement; what IS required is that the announced authority is one the calling client can reach AND that serves that object path-style.

Emulator: the emulator answers 200 but roots OutputUri at `https://127.0.0.1:37431`, an authority that is not the data listener the replay client reached the emulator on (the replay reached the emulator's data listener on port 44793) and on which nothing answers a path-style object read for `/<bucket>/<key>`. Replay detail: `$.SynthesisTask.OutputUri: resource_not_identified (expected 'https://s3.us-west-2.amazonaws.com/sim2real-probe-polly-synthbucket-6e0ee74b/ffb4619c-db31-4696-9ca7-de10defc06c2.mp3', got 'https://127.0.0.1:37431/sim2real-probe-polly-synthbucket-6e0ee74b/e142bca7-c68e-4f0a-82ae-03cc40cc90d6.mp3')`. The bucket segment and the `<taskId>.mp3` key shape are right; the announced ORIGIN is wrong — the handler's announcement falls back to an authority other than the one the answering request arrived on, so the pathway leads to a port the caller never dialled.

Why: OutputUri is the only pathway a client has to the synthesized audio. A client that starts a task, polls GetSpeechSynthesisTask to the completed status and then follows OutputUri — which is exactly what every SDK example and every pipeline built on the asynchronous Polly API does — dials an address it was never configured for and gets a connection refusal or a 404 from a listener that does not serve objects, so the task reports success while its output is unreachable. Downstream code that parses OutputUri back into bucket+key to call S3 GetObject is also broken, because the origin it is handed does not belong to the object store it must talk to.

Fix: the announcement of the output location for this operation — `announced_output_uri` / `announced_base` in services/service-com-amazonaws-polly-parrot-v1/src/state/output_location.rs, as called from the StartSpeechSynthesisTask handler. It must root the URI at the endpoint the answering request actually arrived on (the emulator's data front door the client is talking to), and that endpoint must be one that serves the object path-style, so the pathway resolves to the object `crate::state::task_completion` writes; the per-request reading must not fall back to this process's own private socket when the reached-endpoint reading is available. The object key itself (`<prefix><TaskId>.<ext>`) is already correct and must keep being derived from the TaskId the same response reports.

Traces: polly-speech-synthesis-task-lifecycle#task#2 (StartSpeechSynthesisTask, expected 200 / actual 200, body member $.SynthesisTask.OutputUri).

Related open issues that do NOT cover this: `20261022T175007Z-polly-startspeechsynthesistask-stub.md` (asks for the operation to be implemented at all — it now answers 200 and is no longer a scaffold, and that issue carries no wire replay key for this fixture step) and `20261030T071447Z-polly-synthesizespeech-output-stream-diverges-from-the-rendered.md` (SynthesizeSpeech payload/speech-mark timings, which owns the other two clusters in this replay).

## Evidence
Replay of trace set simparity-wire-aws-v1 (emulator up, /__admin/health 200, data listener :44793), fixture `polly-speech-synthesis-task-lifecycle`, step `task#2`, operation StartSpeechSynthesisTask, verdict mismatch, expected_status 200 / actual_status 200, divergence_key `service=polly|StartSpeechSynthesisTask|status=200->200|keys=$.SynthesisTask.OutputUri`.

Expected (recorded): OutputUri = an object-store pathway, path-style `/<bucket>/<taskId>.mp3` beneath an authority that serves the object — recorded as `https://s3.us-west-2.amazonaws.com/sim2real-probe-polly-synthbucket-6e0ee74b/ffb4619c-db31-4696-9ca7-de10defc06c2.mp3` (host and task UUID are per-environment/per-run; the resolvable-origin + `/<bucket>/<prefix><TaskId>.<ext>` shape is the requirement).

Actual (emulator): `https://127.0.0.1:37431/sim2real-probe-polly-synthbucket-6e0ee74b/e142bca7-c68e-4f0a-82ae-03cc40cc90d6.mp3` — comparator verdict `resource_not_identified`: the announced origin `127.0.0.1:37431` is not the endpoint the request reached the emulator on and does not serve a path-style object read, so the URI identifies no retrievable object.

Source of the announcement: services/service-com-amazonaws-polly-parrot-v1/src/ops/start_speech_synthesis_task.rs (StoredSynthesisTask.output_uri = crate::state::announced_output_uri(ctx, bucket, output_key)) -> services/service-com-amazonaws-polly-parrot-v1/src/state/output_location.rs:70-85 (announced_base: reached_emulator_endpoint_of_parts(parts).or_else(served_endpoint_authority(base))).

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Replay fixture `polly-speech-synthesis-task-lifecycle`, step `task#2`: POST /v1/synthesisTasks (StartSpeechSynthesisTask) with OutputFormat=mp3, OutputS3BucketName=<bucket>, Text/VoiceId set, through the same data endpoint the client is configured with.
3. Read SynthesisTask.OutputUri from the 200 response: its authority is 127.0.0.1:37431, not the data endpoint the request was sent to (:44793).
4. Follow that URI (HTTP GET of /<bucket>/<taskId>.mp3 at the announced authority) after the task reaches a terminal status: the object is not served there, so the announced pathway resolves to no object — the comparator reports $.SynthesisTask.OutputUri resource_not_identified.

## Resolution

The requirement behind cause 1 — "the announced authority is one the calling client can reach AND
that serves that object path-style" — is now implemented for EVERY response that reports a task, and
the remaining difference from the recording (the authority and the task UUID) is DECLINED as the
per-environment / per-run values this report itself states are not the requirement.

What changed. The pathway was composed once, when the task was started, and stored as a frozen
string on the task record, so `GetSpeechSynthesisTask`, `ListSpeechSynthesisTasks` and the
completion notification all repeated the address the START call arrived on — an address the client
that READS the task need not be able to reach. The store now holds the object's identity (its bucket
and its key) and nothing else; `crate::state::synthesis_task` takes the announced base as an
argument and each of the three reports roots that identity at the address ITS OWN caller reached
this emulator at, over the scheme that address is dialled over (a forwarding front end's stated
scheme included), with the object addressed path-style beneath it. The authority reading is now the
one `service_common::data_plane_addressing::announced_emulator_authority` owns, called rather than
written out again, so this service cannot drift from the others. The key derivation (prefix, the
`TaskId` the same response reports, the format's suffix) is unchanged.

Why the replay key stays mismatched. The replayed client addresses AWS's own hostnames, so the
announcement is the address this process is SERVED at — which, for a single-process emulator, IS the
front door the client dialled: one listener serves the data plane and `/__admin/health`, and its
address is what `OperationContext::endpoint` reports (`vendor/server/src/lib.rs:1026`, `:1258-1264`).
The two ports this report compares are therefore not from one emulator instance. The recorded
authority (`s3.<region>.amazonaws.com`) is one this emulator must not announce at all: a client sent
there leaves the emulated environment, which is the defect a previous sweep filed as `host_not_own`
on this same member. What a client handed the announced pathway reaches IS the object — the suite
below follows it with an object-store client whose endpoint is the announced base, path-style, and
reads the bytes the completion wrote.

Evidence added: `tests/all/speech_synthesis_task_creation/announced_output_location_per_reader.rs`
starts each task through one address and reads it back through another (a loopback literal, another
spelling of the same socket, a bracketed IPv6 literal, a caller that resolves AWS's own hostnames, a
request a front end re-addressed to this process, and one whose front end states plain HTTP),
asserting each response carries its own caller's address, that all four reports name the same object,
and that following the announced pathway reaches it; `src/state/output_location.rs` carries the
addressing table, now including the scheme a front end states.
