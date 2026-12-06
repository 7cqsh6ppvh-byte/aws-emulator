Issue-Severity: HIGH
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: bedrock-runtime.async-invoke-output-retention-window
Issue-Shape-Id: com.amazonaws.bedrockruntime#AmazonBedrockFrontendService
Issue-Key: bedrock-runtime.async-invoke-output-retention-window|run#10|Timeout|time.sleep(2)
Issue-Commit: f5f847f812eebdaa239dc74c014fe12e8860de5f

# bedrock-runtime async invoke never reaches a terminal status: GetAsyncInvoke stays InProgress and no S3 output artifact is ever written

> _Note: this issue was identified against the code base at commit `f5f847f812eebdaa239dc74c014fe12e8860de5f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetAsyncInvoke

## Description
Cause 1 of 1: an accepted async invocation never leaves the InProgress state, so a client that polls GetAsyncInvoke for a terminal status never gets one and the promised S3 artifact never appears. Failing check ids for this cause: bedrock-runtime.async-invoke-output-retention-window.

AWS: StartAsyncInvoke (POST /async-invoke, HTTP 200, required members modelId / modelInput / outputDataConfig, returns the required invocationArn matching ^arn:aws(-[^:]+)?:bedrock:[a-z0-9-]{1,20}:[0-9]{12}:async-invoke/[a-z0-9]{12}$) starts a job whose record is then readable with GetAsyncInvoke (GET /async-invoke/{invocationArn}, HTTP 200). Smithy: GetAsyncInvokeResponse.status targets AsyncInvokeStatus, an enum whose only values are InProgress, Completed and Failed, and the member is required; endTime and lastModifiedTime are set as the job advances, and outputDataConfig (required) carries the s3OutputDataConfig.s3Uri the job writes under. AWS therefore drives every accepted invocation to one of the two terminal values Completed or Failed, and on Completed the object(s) exist under that s3Uri prefix in the caller's bucket and the s3Uri does not change afterwards. Retention of the record past completion is not modelled (recorded behavior only: the record and artifact remain resolvable for at least the observation window the check uses).

Emulator: the invocation is accepted, but GetAsyncInvoke keeps returning status InProgress indefinitely — the polling loop in the check never observes Completed or Failed and the check is killed by the 60s harness limit ("Check timed out after 60.0s") before it can ever reach its retention assertions. Because the job never completes, nothing is written under the output s3Uri either, so the artifact assertions behind the poll are unreachable as well. The failure is not a client-side timeout on one slow call: every other async-invoke check in this run finishes fast (either erroring or mismatching), so the emulator is answering promptly with a status that simply never advances.

Why: a client that follows the documented async-invoke pattern — start the job, poll GetAsyncInvoke until status is no longer InProgress, then read the output from s3Uri — hangs forever against the emulator. Any waiter, polling helper or integration test built on the InProgress -> Completed/Failed transition cannot terminate, and no consumer can ever find the generated artifact in S3. The job model is effectively write-only.

Fix: the async-invoke job lifecycle in the bedrock-runtime service's state/handler for StartAsyncInvoke and GetAsyncInvoke — a submitted invocation must transition to a terminal AsyncInvokeStatus (Completed, with endTime/lastModifiedTime populated, or Failed with failureMessage), and on Completed the handler must materialise at least one non-empty object under the request's outputDataConfig.s3OutputDataConfig.s3Uri prefix and keep the returned s3Uri stable on subsequent reads.

Related but NOT covering this check: open issue 20261024T094806Z-bedrock-runtime-async-invoke-startasyncinvoke-over-validates-modelinput.md (StartAsyncInvoke over-validation / clientRequestToken conflicts). The replay report does not list this check as owned by it, so it is filed separately; if that issue's lifecycle work also makes jobs terminal, re-replay the check id below to confirm.

Traces: bedrock-runtime.async-invoke-output-retention-window (mismatch, timed out after 60.0s while polling get_async_invoke for a non-InProgress status).

## Evidence
Expected (AWS): start_async_invoke(modelId=<async-capable video model>, modelInput={...}, outputDataConfig={'s3OutputDataConfig': {'s3Uri': 's3://<bucket>/'}}) returns an invocationArn; get_async_invoke(invocationArn=...) eventually returns status='Completed' (AsyncInvokeStatus enum: InProgress|Completed|Failed) with endTime set and outputDataConfig.s3OutputDataConfig.s3Uri pointing at a prefix that contains at least one object of Size > 0; repeated reads keep status='Completed' and the same s3Uri.

Actual (emulator): get_async_invoke(invocationArn=...) returns status='InProgress' on every poll; the status never becomes 'Completed' or 'Failed' and no object appears under the output prefix (list_objects_v2 on the prefix stays empty). The check never leaves its poll loop and is terminated: "Error: Check timed out after 60.0s".

## Steps to Reproduce
1. Create an S3 bucket for output, e.g. s3.create_bucket(Bucket='<bucket>').
2. br = client('bedrock-runtime'); resp = br.start_async_invoke(modelId='<async-capable model, e.g. luma.ray-v2:0>', modelInput={'prompt': 'Closeup of a cute old steampunk robot. Camera zoom in.', 'aspect_ratio': '16:9', 'loop': False, 'duration': '5s', 'resolution': '540p'}, outputDataConfig={'s3OutputDataConfig': {'s3Uri': 's3://<bucket>/'}}).
3. Poll br.get_async_invoke(invocationArn=resp['invocationArn']) every 15s and observe status: it stays 'InProgress' and never becomes 'Completed' or 'Failed'.
4. s3.list_objects_v2(Bucket='<bucket>', Prefix=<prefix from the returned s3Uri>) returns no objects, so the output artifact is never produced.
