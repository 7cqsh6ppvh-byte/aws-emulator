Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: bedrock-runtime.async-invoke-output-retention-window
Issue-Shape-Id: com.amazonaws.bedrockruntime#AmazonBedrockFrontendService
Issue-Key: bedrock-runtime.async-invoke-output-retention-window|run#10|Timeout|time.sleep(2)
Issue-Commit: 61d970a3dc8fb96dc127442933c4e7c2aea127e0

# bedrock-runtime async invoke never becomes resolvable as Completed with a readable S3 artifact, so the output-retention window cannot be observed

> _Note: this issue was identified against the code base at commit `61d970a3dc8fb96dc127442933c4e7c2aea127e0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetAsyncInvoke

## Description
Cause 1 of 1: an async invocation started with StartAsyncInvoke never becomes a terminal, re-readable Completed record with a non-empty artifact at its s3Uri, so a client polling GetAsyncInvoke never reaches a verdict and the post-completion retention behaviour is unobservable. Failing check: bedrock-runtime.async-invoke-output-retention-window.

AWS: Smithy (com.amazonaws.bedrockruntime#AmazonBedrockFrontendService) models StartAsyncInvoke as `POST /async-invoke` with required `modelId`, `modelInput` (document) and `outputDataConfig`, returning a required `invocationArn` matching `^arn:aws(-[^:]+)?:bedrock:[a-z0-9-]{1,20}:[0-9]{12}:async-invoke/[a-z0-9]{12}$`; and GetAsyncInvoke as `GET /async-invoke/{invocationArn}` returning required `invocationArn`, `modelArn`, `status` (AsyncInvokeStatus enum), `submitTime` and `outputDataConfig`, plus optional `failureMessage`, `lastModifiedTime` and `endTime`. The model does not state a retention duration, so the retention part is recorded behavior only: a submitted invoke leaves `InProgress` for a terminal `Completed`, the writer deposits a non-empty object under the prefix of `outputDataConfig.s3OutputDataConfig.s3Uri` in the caller's bucket, and from then on every re-read of GetAsyncInvoke keeps answering `Completed` with the SAME `s3Uri` while that object stays listable and non-empty for at least the ~60 s the recording observes. Nothing in the recording is per-run-sensitive except the bucket name, the invocation id and the timestamps.

Emulator: the check never returns — `Check timed out after 60.0s` — because the polling loop `while record["status"] == "InProgress"` (GetAsyncInvoke every 15 s) is never satisfied by a terminal status, so the assertions on the stable `s3Uri` and on the artifact's continued presence are never reached. No error is raised by the emulator; the record simply does not progress. Hypothesis: the emulator accepts the submission but runs no inference writer, so the record stays non-terminal and no object is ever written under the s3Uri prefix.

Why: every async-invoke client (video and long-running generation) is a poll-until-terminal client. Against the emulator such a client spins forever, never sees `Completed`, never finds its output artifact, and can neither test its success path nor its post-completion re-read/retention path; code that treats a non-terminal status as "still working" has no timeout other than its own.

Fix: the StartAsyncInvoke/GetAsyncInvoke handlers and the async-invoke state in the bedrock-runtime service — drive the record to a terminal `Completed` (with `endTime` and an unchanged `outputDataConfig.s3OutputDataConfig.s3Uri`) and write a non-empty output object under that s3Uri prefix, keeping both resolvable on subsequent reads. Open issue 20261024T094806Z-bedrock-runtime-async-invoke-startasyncinvoke-over-validates-modelinput.md reports the adjacent "jobs never reach Completed" symptom for StartAsyncInvoke/GetAsyncInvoke, but it does not carry this check as a replay key and says nothing about the S3 artifact or the post-completion re-read window, so closing it would leave this check unrun; if its fix lands first, re-replay this check to see whether the artifact and retention legs are also covered.

Traces: bedrock-runtime.async-invoke-output-retention-window (timeout; the StartAsyncInvoke + GetAsyncInvoke poll + s3 list_objects_v2 sequence below).

## Evidence
From the replayed behavioral suite (simparity-behavioral-aws-v1): 118/183 passed overall; bedrock-runtime 62/113 (55%), 51 failed — this is one of only two surviving clusters marked neither ALREADY FILED nor OWNED by an open issue.

[mismatch] bedrock-runtime.async-invoke-output-retention-window
  Error: Check timed out after 60.0s

The check body: create an output bucket; `start_async_invoke(modelId="luma.ray-v2:0", modelInput={prompt, aspect_ratio, loop, duration, resolution}, outputDataConfig={"s3OutputDataConfig": {"s3Uri": "s3://<bucket>/"}})`; poll `get_async_invoke(invocationArn=...)` every 15 s while status == "InProgress"; then assert `status == "Completed"`, that an object with Size > 0 exists under the prefix of the returned s3Uri, and that across ~60 s of re-reads the status stays `Completed`, the `s3Uri` is byte-identical, and the object remains present.

Observed: the run never gets past the polling loop — no terminal status is ever returned, so none of the retention assertions execute and the check is killed at the harness budget.

Expected: GetAsyncInvoke transitions `InProgress` -> `Completed` (with `endTime` set), `outputDataConfig.s3OutputDataConfig.s3Uri` unchanged from the value first reported, a non-empty object listable under that s3Uri prefix in the caller's bucket, and every subsequent re-read over the observation window answering the same `Completed` status and the same `s3Uri` with the artifact still present.

## Steps to Reproduce
1. `s3 create_bucket` an output bucket in the emulator's region.
2. `bedrock-runtime start_async_invoke(modelId="luma.ray-v2:0", modelInput={"prompt": "Closeup of a cute old steampunk robot. Camera zoom in.", "aspect_ratio": "16:9", "loop": false, "duration": "5s", "resolution": "540p"}, outputDataConfig={"s3OutputDataConfig": {"s3Uri": "s3://<bucket>/"}})` and keep the returned invocationArn.
3. Poll `get_async_invoke(invocationArn=<arn>)`. Expect the status to leave `InProgress` and reach `Completed` with `endTime` set; observe instead that it never becomes terminal (the caller hangs until its own timeout).
4. On reaching `Completed`, `s3 list_objects_v2(Bucket=<bucket>, Prefix=<key prefix of the returned s3Uri>)` and expect at least one object with Size > 0.
5. Re-read `get_async_invoke` every 2 s for ~60 s and expect status `Completed`, an unchanged `s3Uri`, and the artifact still listed each time.
6. Re-replay bedrock-runtime.async-invoke-output-retention-window to confirm.
