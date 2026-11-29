Issue-Severity: MEDIUM
Issue-Corpus: simparity-behavioral-aws-v1
Issue-Corpus-Kind: behavioral
Issue-Trace-Ids: kinesis-video-archived-media.get-images-pages-through-ingested-media-without-repeat-or-gap
Issue-Shape-Id: com.amazonaws.kinesisvideoarchivedmedia#AWSAcuityReader
Issue-Key: kinesis-video-archived-media.get-images-pages-through-ingested-media-without-repeat-or-gap|run#9|AssertionError|assert unpaged == expected, f"expected one sample per 1000 ms from the start {expected!r}, got {unpaged!r}"
Issue-Commit: 298a405c7667b671a63661620a6cbbe65af99521

# GetImages echoes every Image$TimeStamp one millisecond early: the request's StartTimestamp is truncated to the millisecond instead of rounded, shifting the whole sampling walk

> _Note: this issue was identified against the code base at commit `298a405c7667b671a63661620a6cbbe65af99521`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetImages

## Description
One net-new root cause surfaced by a behavioral check that no open issue carries the replay key for. The nearest open issue, 20261129T032613Z-kinesis-video-archived-media-getimages-2-net-new-causes-sub-millisecond-request.md, describes the same millisecond-truncation defect but is grounded only in kinesis-video-archived-media.get-images-returns-just-ingested-frames-in-timestamp-order and .get-images-unissued-next-token-rejected; the paging check below is a second, independent reproduction of it on the paged read path and is not covered by any filed replay key. 20261127T002922Z-kinesis-video-archived-media-getimages-validation.md (a ListFragments-minted cursor being accepted) and 20261127T101002Z-kinesis-video-archived-media-8-net-new-causes.md (GetClip/HLS/DASH codec and not-found causes) do not describe it either.

Cause 1 of 1: GetImages truncates the sub-millisecond part of the request's StartTimestamp/EndTimestamp, so every sampled instant — and therefore every Image$TimeStamp echoed back, unpaged and paged alike — lands one millisecond before the instant the client asked for.
AWS: Smithy (services/service-com-amazonaws-kinesisvideoarchivedmedia-awsacuityreader/smithy-model) models GetImages.StartTimestamp and GetImages.EndTimestamp as required `Timestamp` members, SamplingInterval as an optional integer, MaxResults as @range 1..100, and the operation is @paginated(inputToken: NextToken, outputToken: NextToken, items: Images, pageSize: MaxResults). The model states the timestamp precision only as a timestamp; recorded behavior: for an ImageSelectorType=PRODUCER_TIMESTAMP window with SamplingInterval=1000, AWS answers one image per sample instant at StartTimestamp + k*SamplingInterval, with the wire timestamp taken at millisecond precision ROUNDED to the nearest millisecond. So a request whose StartTimestamp is the decimal second S.sss is answered with Image$TimeStamp values whose millisecond part is sss, sss+1000, sss+2000, … — the millisecond part comes from the request, nothing in it is a per-run constant.
Emulator: the wire timestamp is converted by flooring its sub-second nanos to whole milliseconds, so a decimal fraction whose nearest double representation sits just below the exact millisecond boundary loses a whole millisecond; that floored value becomes the window start and the entire sampling walk inherits the shift. Every sample in the replay came back exactly 1 ms low, uniformly across all six samples, which places the defect in the window's start conversion rather than in the per-sample stride. (The paging assertions after it never run, so paging fidelity for this window is unverified until this is fixed.)
Why: a client that keys, de-duplicates or joins GetImages results by TimeStamp — or re-requests a single instant it was handed, or compares the stamp with a fragment's producer timestamp — receives an instant one millisecond before the one it requested, so an exact-equality join against the requested instants never matches. At a window or fragment boundary the shifted instant selects the previous fragment or falls outside the window entirely, because the same floored bounds also drive the covering-fragment lookup and the no-media refusal.
Fix: the shared wire-timestamp-to-milliseconds conversion in the service's state helpers, as consumed by the GetImages handler where it reads StartTimestamp/EndTimestamp and computes the sample instants, must round to the nearest millisecond instead of truncating the nanos, so the window and the echoed Image$TimeStamp run on the millisecond AWS would have used. It is one conversion shared with the other readers' timestamp ranges, not a per-operation adjustment.
Traces: kinesis-video-archived-media.get-images-pages-through-ingested-media-without-repeat-or-gap (assertion `unpaged == expected` at line 301/2954 of the check, on the UNPAGED GetImages that the paging comparison is built from).

## Evidence
Failing check kinesis-video-archived-media.get-images-pages-through-ingested-media-without-repeat-or-gap [mismatch]:
  AssertionError: expected one sample per 1000 ms from the start [1795926035079, 1795926036079, 1795926037079, 1795926038079, 1795926039079, 1795926040079], got [1795926035078, 1795926036078, 1795926037078, 1795926038078, 1795926039078, 1795926040078]

Request issued by the check: {StreamName, ImageSelectorType: PRODUCER_TIMESTAMP, StartTimestamp: producer_start + 0.5, EndTimestamp: producer_start + 6 - 0.1, SamplingInterval: 1000, Format: PNG}, where producer_start = round(now - 30, 3) — i.e. a start timestamp with a non-zero millisecond part. Expected stamps are round((start + k) * 1000) for k in 0..5.

Expected (AWS): Image$TimeStamp[k] == StartTimestamp rounded to the nearest millisecond + k * SamplingInterval.
Actual (emulator): Image$TimeStamp[k] == floor(StartTimestamp to millisecond) + k * SamplingInterval, one millisecond low for every sample.

The …079 / …078 digits are this run's clock values and are not part of the requirement; the requirement is that the echoed sample instants equal the request's StartTimestamp at millisecond precision plus k*SamplingInterval. The uniform 1 ms shift across all six samples, with a correct 1000 ms stride, isolates the defect to the start-of-window conversion.

## Steps to Reproduce
1. CreateStream with MediaType video/h264 and DataRetentionInHours > 0; wait for StreamInfo.Status == ACTIVE.
2. GetDataEndpoint(APIName=PUT_MEDIA) and PutMedia six consecutive one-second fragments (one Matroska cluster each, RELATIVE fragment timecodes) with x-amzn-producer-start-timestamp = T0, where T0 has a non-zero millisecond part (e.g. T0 = round(now - 30, 3)). Wait for six PERSISTED acknowledgements.
3. GetDataEndpoint(APIName=GET_IMAGES) and POST /getImages with {StreamName, ImageSelectorType: PRODUCER_TIMESTAMP, StartTimestamp: T0 + 0.5, EndTimestamp: T0 + 5.9, SamplingInterval: 1000, Format: PNG}.
4. Observe the six Image.TimeStamp values are each 1 ms BEFORE the requested sample instants round((T0 + 0.5 + k) * 1000).
5. Expected: Image.TimeStamp[k] == (StartTimestamp rounded to the nearest millisecond) + k * 1000 for every k.
6. Repeat step 3 with MaxResults: 2, following NextToken to exhaustion, and confirm the pages together hold exactly the unpaged sample instants once each, in order.
