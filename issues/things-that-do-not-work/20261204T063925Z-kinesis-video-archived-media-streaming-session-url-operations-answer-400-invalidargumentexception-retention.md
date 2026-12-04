Issue-Source: trace-sweep-divergence
Issue-Trace: kinesisvideoarchivedmedia-get-dash-streaming-session-url-live-and-ondemand
Issue-Step: task#6
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: kinesisvideoarchivedmedia-get-dash-streaming-session-url-live-and-ondemand kinesisvideoarchivedmedia-get-hls-streaming-session-url-retention-transition
Issue-Shape-Id: com.amazonaws.kinesisvideoarchivedmedia#AWSAcuityReader
Issue-Key: kinesis-video-archived-media|GetDASHStreamingSessionURL|4xx->4xx|$.Message
Issue-Key: kinesis-video-archived-media|GetDASHStreamingSessionURL|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: kinesis-video-archived-media|GetDASHStreamingSessionURL|4xx->4xx|status
Issue-Key: kinesis-video-archived-media|GetHLSStreamingSessionURL|4xx->4xx|$
Issue-Key: kinesis-video-archived-media|GetHLSStreamingSessionURL|4xx->4xx|$.Message
Issue-Key: kinesis-video-archived-media|GetHLSStreamingSessionURL|4xx->4xx|$headers.x-amzn-errortype
Issue-Key: kinesis-video-archived-media|GetHLSStreamingSessionURL|4xx->4xx|status
Issue-Commit: e70a8e02624f91821bec499e1a86a7218dd4ab15

# Streaming-session URL operations answer 400 InvalidArgumentException retention refusal instead of 404 ResourceNotFoundException no-fragments

> _Note: this issue was identified against the code base at commit `e70a8e02624f91821bec499e1a86a7218dd4ab15`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetDASHStreamingSessionURL

## Description
Both streaming-session URL operations apply a retention lower-bound gate that pre-empts the fragment-existence rule, so a window that AWS admits and answers with the no-fragments 404 is instead refused as a 400 argument error. 2 causes, one per operation; they share the gate but are two distinct call sites and two distinct wire answers, and BOTH must be closed.

Cause 1 of 2 — GetDASHStreamingSessionURL (fixture kinesisvideoarchivedmedia-get-dash-streaming-session-url-live-and-ondemand, step task#6).
AWS: for a session whose PlaybackMode is ON_DEMAND or LIVE_REPLAY on a stream that holds no fragments within the requested time range, GetDASHStreamingSessionURL answers HTTP 404 with error code ResourceNotFoundException and the message "No fragments found in the stream for the streaming request." — that sentence is entirely FIXED text, with no variable part: it names neither the stream, nor the window, nor any timestamp. Smithy (com-amazonaws-kinesisvideoarchivedmedia-awsacuityreader): GetDASHStreamingSessionURL models ResourceNotFoundException with httpError 404 and InvalidArgumentException with httpError 400, and the modeled documentation of ResourceNotFoundException states exactly this case ("GetHLSStreamingSessionURL and GetDASHStreamingSessionURL throw this error if a session with a PlaybackMode of ON_DEMAND or LIVE_REPLAY is requested for a stream that has no fragments within the requested time range"). The model documents NO rule requiring the range end to fall inside the stream's retention period; the only modeled constraints on the input are the enum/range/pattern constraints on StreamName, StreamARN, PlaybackMode, Expires (300..43200) and MaxManifestFragmentResults (1..5000). The 404 answer is also what the recording shows for this step.
Emulator: answers HTTP 400 with error code InvalidArgumentException and the message "End timestamp <EndTimestamp in epoch milliseconds> is outside of the stream retention period." — fixed text "End timestamp " and " is outside of the stream retention period.", the single variable part being the request's EndTimestamp (the recorded run shows 1796366106000; that is a per-run value, not part of the requirement). The error-type header also diverges in SHAPE, not only in value: the recording carries x-amzn-errortype as "ResourceNotFoundException:https://kinesisvideo.amazonaws.com/doc/2017-09-30/" (code plus the service doc URI), while the emulator emits the bare "InvalidArgumentException" with no doc-URI suffix.
Why: a client cannot tell "nothing is recorded in this window yet" from "you sent a bad parameter". 404 ResourceNotFoundException is the retryable, expected answer a player or pipeline polls on while waiting for media to arrive; a 400 InvalidArgumentException is non-retryable, so every SDK and player aborts the session instead of retrying, and DASH playback on a stream whose archive is empty for the window is unreachable. The retention message additionally misattributes the failure to a retention period the request does not violate.
Fix: the GetDASHStreamingSessionURL handler's validation ordering — the retention lower-bound check must not run ahead of (or instead of) the fragment-existence check that produces the ResourceNotFoundException answer; an admitted range over an archive holding no fragments belongs to the fragment-existence rule. The error serializer must also emit x-amzn-errortype in the code+doc-URI form the protocol uses.
Traces: kinesisvideoarchivedmedia-get-dash-streaming-session-url-live-and-ondemand#task#6.

Cause 2 of 2 — GetHLSStreamingSessionURL (fixture kinesisvideoarchivedmedia-get-hls-streaming-session-url-retention-transition, step task#7).
AWS: same rule for the HLS operation. Smithy: GetHLSStreamingSessionURL models ResourceNotFoundException (httpError 404) and InvalidArgumentException (httpError 400), and the same ResourceNotFoundException documentation covers it; no retention-window clause is modeled. AWS answers HTTP 404 ResourceNotFoundException with the fully fixed message "No fragments found in the stream for the streaming request.". The recorded step is a retention TRANSITION: it polls the operation until the refusal becomes ResourceNotFoundException, i.e. AWS's refusal for this stream does change to the no-fragments 404 once retention is in effect.
Emulator: the refusal never changes. It answers HTTP 400, body {"__type": "InvalidArgumentException", "Message": "End timestamp <EndTimestamp in epoch milliseconds> is outside of the stream retention period."} (recorded run: 1796366177000 — a per-run value), and the poll exhausts all 40 attempts because the error code stays InvalidArgumentException and never reaches ResourceNotFoundException. x-amzn-errortype is again the bare "InvalidArgumentException".
Why: because the refusal is terminal rather than transitional, a client that raises a stream's data retention and then waits for streaming to become available waits forever — the condition it polls for is unreachable. Any wait-for-ready loop around GetHLSStreamingSessionURL hangs rather than succeeding or failing.
Fix: same component for the HLS operation — the GetHLSStreamingSessionURL handler's validation ordering and the shared retention-gate it calls, so that a stream whose retention now admits the window falls through to the fragment-existence rule and its 404 ResourceNotFoundException.
Traces: kinesisvideoarchivedmedia-get-hls-streaming-session-url-retention-transition#task#7.

Related open issue: 20261204T050919Z-kinesis-video-archived-media-streaming-session-requests-on-a-stream-with-an.md describes the same retention gate, but it is a BEHAVIORAL issue (Issue-Corpus: simparity-behavioral-aws-v1) carrying only behavioral check keys; it carries no wire replay key for either fixture step above, and the replay reported these clusters as unowned. These two wire causes are filed here so the fixer's replay actually exercises them.

## Evidence
Cause 1 — fixture kinesisvideoarchivedmedia-get-dash-streaming-session-url-live-and-ondemand, step task#6, GetDASHStreamingSessionURL:
  status: expected 404, got 400.
  $.Message: expected 'No fragments found in the stream for the streaming request.', got 'End timestamp 1796366106000 is outside of the stream retention period.'
  $headers.x-amzn-errortype: expected 'ResourceNotFoundException:https://kinesisvideo.amazonaws.com/doc/2017-09-30/', got 'InvalidArgumentException' (shape_mismatch — the emulator omits the doc-URI suffix as well as using the wrong code).
  Requirement: 404 + ResourceNotFoundException + the entirely fixed sentence 'No fragments found in the stream for the streaming request.'. In the diverging message the fixed text is 'End timestamp ' and ' is outside of the stream retention period.'; its only variable part is the request's EndTimestamp in epoch milliseconds (1796366106000 here is this run's value only).

Cause 2 — fixture kinesisvideoarchivedmedia-get-hls-streaming-session-url-retention-transition, step task#7, GetHLSStreamingSessionURL:
  status: expected 404, got 400.
  $.Message: expected 'No fragments found in the stream for the streaming request.', got 'End timestamp 1796366177000 is outside of the stream retention period.'
  $headers.x-amzn-errortype: got 'InvalidArgumentException' (shape_mismatch against the recorded shaped value).
  $: poll gave up — error code 'InvalidArgumentException' not in ['ResourceNotFoundException'] after 40 attempt(s); expected body {'Message': 'No fragments found in the stream for the streaming request.'}, got {'__type': 'InvalidArgumentException', 'Message': 'End timestamp 1796366177000 is outside of the stream retention period.'}.
  Same requirement and same fixed/variable split as cause 1; 1796366177000 is this run's EndTimestamp.

Smithy used: GetDASHStreamingSessionURL / GetHLSStreamingSessionURL both bind ResourceNotFoundException (httpError 404) and InvalidArgumentException (httpError 400); ResourceNotFoundException's modeled documentation designates the no-fragments-in-requested-range case for exactly these two operations; no retention-window constraint is modeled on either input.

## Steps to Reproduce
1. Replay fixture kinesisvideoarchivedmedia-get-dash-streaming-session-url-live-and-ondemand against the emulator and stop at step task#6 (GetDASHStreamingSessionURL on a stream whose archive holds no fragments in the requested window). Observe HTTP 400 InvalidArgumentException with 'End timestamp <millis> is outside of the stream retention period.' and x-amzn-errortype 'InvalidArgumentException'. Expected: HTTP 404 ResourceNotFoundException with 'No fragments found in the stream for the streaming request.' and x-amzn-errortype in the code+doc-URI form.
2. Confirm the window itself is admitted: ListFragments over the same stream and the same timestamp range returns an empty fragment list rather than an argument error, so the range is valid and only the fragment set is empty.
3. Replay fixture kinesisvideoarchivedmedia-get-hls-streaming-session-url-retention-transition and stop at step task#7: after the stream's data retention is raised so the window is in retention, poll GetHLSStreamingSessionURL for the refusal to become ResourceNotFoundException. Observe it stays HTTP 400 InvalidArgumentException with the same retention message for all 40 attempts and never flips, so the poll never terminates.
4. Both steps pass once the retention lower-bound gate stops pre-empting the fragment-existence rule and the handlers answer 404 ResourceNotFoundException with the fixed no-fragments message.
