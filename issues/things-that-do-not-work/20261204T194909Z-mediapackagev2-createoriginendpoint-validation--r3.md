Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 628c45310119bd27f27687b3131e3b95c1dc4e18

# A manifest's StartTag.TimeOffset is stored unvalidated, although the model states the bound it must satisfy

_Filed: 2026-12-04T19:49:09Z_
_Operation: CreateOriginEndpoint | Class: validation_

> _Note: this issue was identified against the code base at commit `628c45310119bd27f27687b3131e3b95c1dc4e18`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Both origin-endpoint writers pass a submitted `StartTag` straight through into the stored (reported) manifest configuration without judging its `TimeOffset`. The model's `StartTag$TimeOffset` member doc states the bound outright, as a relation between the offset and two values the SAME write materialises for the endpoint (the manifest window and the segment target duration), and `ValidationExceptionType` declares `START_TAG_TIME_OFFSET_INVALID` for exactly this failure. The handler never constructs that refusal, so an endpoint is created and reported with an EXT-X-START offset the model says is invalid — e.g. a `TimeOffset` of 1000.0 on a manifest whose window the service materialises to 60 s with a 6 s segment duration (the documented ceiling there is 60 - 3*6 = 42).

This is the same CLASS of cross-member rule the crate already reads off a submitted manifest set: `FilterConfiguration$TimeDelaySeconds` carries the analogous documented relation ("Enter a value that is smaller than your endpoint's startover window") and IS enforced, against the window the same write materialises, by `crate::state::filter_time_delay_violation` — called by `CreateOriginEndpoint` and by `UpdateOriginEndpoint`. The StartTag half of the same block is simply never looked at, in either writer.

## Evidence

Smithy, `StartTag$TimeOffset` (smithy_query doc=StartTag/TimeOffset): "Specify the value for TIME-OFFSET within your EXT-X-START tag. Enter a signed floating point value which, if positive, must be less than the configured manifest duration minus three times the configured segment target duration. If negative, the absolute value must be larger than three times the configured segment target duration, and the absolute value must be smaller than the configured manifest duration."

The model declares the discriminator for it — `ValidationExceptionType` includes `START_TAG_TIME_OFFSET_INVALID` (it is in the crate's own generated value list, services/service-com-amazonaws-mediapackagev2-mediapackagev2/src/ops/types/shared_types.rs:592) — and nothing in the crate ever constructs it: `grep -n 'start_tag|StartTag|START_TAG'` over `src/` matches only the type declarations and these two pass-throughs.

The pass-through, services/service-com-amazonaws-mediapackagev2-mediapackagev2/src/state.rs:2974-2975 (`stored_hls_manifest`):
```
        filter_configuration: submitted.filter_configuration,
        start_tag: submitted.start_tag,
```
and the same line for the low-latency family at src/state.rs:3012. Both are reached by `CreateOriginEndpoint` (src/ops/create_origin_endpoint.rs:605-616, `.map(|manifest| crate::state::stored_hls_manifest(manifest, at))`) and by `UpdateOriginEndpoint` (src/ops/update_origin_endpoint.rs:654-665).

The sibling rule that IS enforced, src/state/manifest_filters.rs:239-254:
```
pub fn filter_time_delay_violation(
    startover_window_seconds: Option<i32>,
    submitted: &[SubmittedFilterConfiguration<'_>],
) -> Option<ValidationException> {
    let window = startover_window_seconds?;
    ...
        (delay >= window).then(|| { validation_failed(... VALIDATION_INVALID_TIME_DELAY_SECONDS) })
```
with its own doc at src/state/manifest_filters.rs:230-233: "the member's own doc therefore requires \"a value that is smaller than your endpoint's startover window\", which is why the model names `INVALID_TIME_DELAY_SECONDS`. The window compared against is the one the SAME write materialises for the endpoint". The values the StartTag rule needs are materialised in the same place: `manifest_window_seconds` at src/state.rs:2967-2971 and `segment_duration_seconds` at src/state.rs:2058-2062.

Test coverage: none — `grep -n 'startTag|start_tag|StartTag|timeOffset'` over `tests/` returns no matches, so no test pins the pass-through and no comment in the crate justifies it.

## Steps to Reproduce

1. CreateChannelGroup `g`, then CreateChannel `c` (InputType HLS).
2. CreateOriginEndpoint under g/c with ContainerType TS, no Segment, and `HlsManifests: [{ "ManifestName": "index", "StartTag": { "TimeOffset": 1000.0 } }]` — i.e. no ManifestWindowSeconds either, so the service materialises the window to 60 and the segment duration to 6.
3. Observe HTTP 200: the endpoint is created and its response reports `hlsManifests[0].startTag.timeOffset = 1000.0`, although the model requires a positive offset to be less than the configured manifest duration minus three times the configured segment target duration (60 - 18 = 42).
4. GetOriginEndpoint reads the same stored value back, so the invalid offset is persisted.
5. Contrast the sibling member in the same block: the same create with `HlsManifests: [{ "ManifestName": "index", "FilterConfiguration": { "TimeDelaySeconds": 100000 } }]` IS refused with 400 ValidationException / INVALID_TIME_DELAY_SECONDS by `filter_time_delay_violation`.
