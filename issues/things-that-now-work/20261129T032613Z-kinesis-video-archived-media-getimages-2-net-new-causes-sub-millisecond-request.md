Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: kinesis-video-archived-media.get-images-returns-just-ingested-frames-in-timestamp-order kinesis-video-archived-media.get-images-unissued-next-token-rejected
Issue-Shape-Id: com.amazonaws.kinesisvideoarchivedmedia#AWSAcuityReader
Issue-Key: kinesis-video-archived-media.get-images-returns-just-ingested-frames-in-timestamp-order|run#11|AssertionError|assert stamps == sampled_at, f"image timestamps (ms) {stamps!r}, expected one per second {sampled_at!r}"
Issue-Key: kinesis-video-archived-media.get-images-unissued-next-token-rejected|run#13|AssertionError|assert got == ("InvalidArgumentException", "The pagination token is not valid."), f"unissued NextToken answered {got!r}"
Issue-Commit: 0f0913610cfed530cf52f7fe7f4fff2a09435ace

# GetImages: 2 net-new causes — sub-millisecond request timestamps are truncated so every Image$TimeStamp is 1 ms early, and an unissued NextToken is refused with the wrong message text

> _Note: this issue was identified against the code base at commit `0f0913610cfed530cf52f7fe7f4fff2a09435ace`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetImages

## Description
Two independent net-new root causes in the GetImages read path of kinesis-video-archived-media. Both were reproduced by replayed behavioral checks; neither is covered by an open issue (the nearest, 20261127T002922Z-kinesis-video-archived-media-getimages-validation.md, is about a ListFragments-minted cursor being ACCEPTED, and 20261127T101002Z-kinesis-video-archived-media-8-net-new-causes.md owns the GetClip/HLS/DASH codec and not-found causes — neither describes the timestamp rounding or the invalid-token wording below).

Cause 1 of 2: GetImages truncates the sub-millisecond part of the request's StartTimestamp/EndTimestamp, so every sampled instant — and therefore every Image$TimeStamp it echoes — lands one millisecond earlier than AWS's.
AWS: Smithy (model com-amazonaws-kinesisvideoarchivedmedia-awsacuityreader): GetImages.StartTimestamp / EndTimestamp are required `Timestamp` members, SamplingInterval an optional integer, and Image$TimeStamp is documented as "An attribute of the Image object that is used to extract an image from the video stream" — i.e. the instant the image was sampled for. For a PRODUCER_TIMESTAMP window with SamplingInterval = 1000, AWS answers one image per sample at StartTimestamp + k*SamplingInterval, with the request's epoch-seconds timestamp taken at millisecond precision ROUNDED to the nearest millisecond: a request whose StartTimestamp is the decimal second S.sss is answered with TimeStamp values whose millisecond part is sss, sss+1000, ... (recorded behavior; the model states the precision only as a timestamp).
Emulator: the request timestamp is converted with integer division of the sub-second nanos (`subsec_nanos() / 1_000_000`), which FLOORS. A wire value whose nearest double representation sits just below the exact millisecond (the usual case for a decimal fraction such as .833) therefore loses a whole millisecond, and because that floored value becomes `start_millis`, every sampled instant inherits the shift. The replay asked for StartTimestamp = <epoch>.833 with SamplingInterval 1000 and got TimeStamp values ending …832 for all five samples where AWS returns …833: image timestamps (ms) [1795922585832, 1795922586832, 1795922587832, 1795922588832, 1795922589832] against the expected [1795922585833, 1795922586833, 1795922587833, 1795922588833, 1795922589833]. The …833/…832 digits are that one run's clock values; the requirement is that the echoed sample instants equal the request's StartTimestamp at millisecond precision plus k*SamplingInterval, not one millisecond less.
Why: a client that pages GetImages and keys, de-duplicates or joins images by TimeStamp (or re-requests a single instant it was handed, or compares the stamp against a fragment's producer timestamp) gets a value one millisecond before the instant it asked for; an exact-equality join against the requested instants never matches, and at a window or fragment boundary the shifted instant can select the previous fragment or fall outside the window altogether, since the same floored bounds also drive the no-media refusal and the covering-fragment lookup.
Fix: the shared wire-timestamp conversion used by this operation's handler (the millisecond conversion in the service's state helpers, consumed where GetImages reads StartTimestamp/EndTimestamp) must round the wire timestamp to the nearest millisecond instead of truncating its nanos, so the whole window/instant computation runs on the millisecond AWS would have used. The same helper feeds the other readers' timestamp ranges, so the fix is one conversion, not a per-operation adjustment.
Traces: kinesis-video-archived-media.get-images-returns-just-ingested-frames-in-timestamp-order (assertion at line 350 of the check: `stamps == sampled_at`). Code: services/service-com-amazonaws-kinesisvideoarchivedmedia-awsacuityreader/src/state.rs:52-57 (`date_time_millis`, floor division of subsec nanos) and services/service-com-amazonaws-kinesisvideoarchivedmedia-awsacuityreader/src/ops/get_images.rs:499-500 (where the window bounds are taken) with src/ops/get_images.rs:716-735 (`sampled_instants`) and :764-769 (the echoed Image$TimeStamp).

Cause 2 of 2: a well-formed NextToken this service never issued is refused with the wrong message text.
AWS: Smithy: GetImages declares InvalidArgumentException (HTTP 400) and NextToken is `@length 1..4096` with pattern `^[a-zA-Z0-9+/]+={0,2}$`. A syntactically valid token that the service did not issue is refused with HTTP 400, error code InvalidArgumentException and the message "The pagination token is not valid." — entirely fixed text, with no part taken from the request (recorded behavior; the model states only the error shape).
Emulator: same status and same error code, but the message is "NextToken is not a valid pagination token" — different wording and no terminating period. Replay: expected ('InvalidArgumentException', 'The pagination token is not valid.'), got ('InvalidArgumentException', 'NextToken is not a valid pagination token').
Why: an error message is part of the contract. A client, SDK retry/branching policy or test that matches on AWS's refusal text (log scraping, user-facing surfacing, or an assertion on the documented sentence) does not recognise the emulator's refusal, even though the code is right; the wording is fixed text, so there is nothing per-run about it.
Fix: the invalid-token branch of this operation's handler must send AWS's fixed sentence; it belongs beside the operation's other refusal message constants rather than inline, as the sibling messages in the same file already are.
Traces: kinesis-video-archived-media.get-images-unissued-next-token-rejected (assertion at line 309 of the check). Code: services/service-com-amazonaws-kinesisvideoarchivedmedia-awsacuityreader/src/ops/get_images.rs:542-551 (the `minted`/`invalid("NextToken is not a valid pagination token")` branch), beside the message constants at :225-240.

## Evidence
Cause 1 — kinesis-video-archived-media.get-images-returns-just-ingested-frames-in-timestamp-order [mismatch]:
  AssertionError: image timestamps (ms) [1795922585832, 1795922586832, 1795922587832, 1795922588832, 1795922589832], expected one per second [1795922585833, 1795922586833, 1795922587833, 1795922588833, 1795922589833]
  Request (from the check): {StreamName, ImageSelectorType: PRODUCER_TIMESTAMP, StartTimestamp: producer_start+0.5, EndTimestamp: producer_start+len-0.1, SamplingInterval: 1000, Format: PNG}; expected stamps = round((start + k)*1000). Every one of the five samples is exactly 1 ms low, i.e. the shift is in the window's start, not in the sampling walk.
  Emulator code: `value.secs().saturating_mul(1000).saturating_add(i64::from(value.subsec_nanos() / 1_000_000))` — integer division floors, so a fractional second whose double representation is just under the millisecond boundary loses 1 ms.

Cause 2 — kinesis-video-archived-media.get-images-unissued-next-token-rejected [mismatch]:
  AssertionError: unissued NextToken answered ('InvalidArgumentException', 'NextToken is not a valid pagination token')
  Expected (AWS): HTTP 400, code InvalidArgumentException, message "The pagination token is not valid." (fixed text).
  Actual (emulator): HTTP 400, code InvalidArgumentException, message "NextToken is not a valid pagination token".
  The same check confirms the surrounding behaviour is right: the first page's issued token resumes correctly and the issued/unissued distinction is detected — only the message text diverges.

## Steps to Reproduce
Cause 1 (off-by-one-millisecond sample instants):
1. CreateStream with MediaType video/h264 and DataRetentionInHours > 0; wait for ACTIVE.
2. Ingest five consecutive one-second fragments (one Matroska cluster each) starting at producer timestamp T0, where T0 has a non-zero millisecond part (e.g. T0 = round(now-30, 3)).
3. GetDataEndpoint(APIName=GET_IMAGES) and POST /getImages with {StreamName, ImageSelectorType: PRODUCER_TIMESTAMP, StartTimestamp: T0+0.5, EndTimestamp: T0+4.9, SamplingInterval: 1000, Format: PNG}.
4. Observe the five Image.TimeStamp values are each 1 ms BEFORE the requested sample instants (round((T0+0.5+k)*1000)).
5. Expected: TimeStamp[k] == StartTimestamp rounded to the nearest millisecond + k*1000.

Cause 2 (unissued NextToken message):
1. Same stream and ingest as above.
2. POST /getImages with the same window plus MaxResults: 2 — note the returned NextToken (it resumes correctly).
3. POST /getImages with the same window, MaxResults: 2 and NextToken set to a well-formed base64 token this service never issued (matching ^[a-zA-Z0-9+/]+={0,2}$).
4. Observe HTTP 400 InvalidArgumentException with message "NextToken is not a valid pagination token".
5. Expected: HTTP 400 InvalidArgumentException with message "The pagination token is not valid."
