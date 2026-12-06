Issue-Source: trace-sweep-divergence
Issue-Trace: mediapackagev2-create-origin-endpoint-multiple-hls-manifests-url-uniqueness
Issue-Step: task#3
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: mediapackagev2-create-origin-endpoint-multiple-hls-manifests-url-uniqueness mediapackagev2-multiple-origin-endpoints-isolation mediapackagev2-origin-endpoint-lifecycle
Issue-Shape-Id: com.amazonaws.mediapackagev2#mediapackagev2
Issue-Key: mediapackagev2|CreateOriginEndpoint|2xx->2xx|$.Segment.TsIncludeDvbSubtitles
Issue-Key: mediapackagev2|GetOriginEndpoint|2xx->2xx|$.Segment.TsIncludeDvbSubtitles
Issue-Key: mediapackagev2|UpdateOriginEndpoint|2xx->2xx|$.Segment.TsIncludeDvbSubtitles
Issue-Commit: 8ba4beddda955c4b0014b33dba771f238dc49ca0

# Segment.TsIncludeDvbSubtitles is reported off on every origin-endpoint write and read, ignoring the selected DVB-subtitle passthrough

> _Note: this issue was identified against the code base at commit `8ba4beddda955c4b0014b33dba771f238dc49ca0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateOriginEndpoint

## Description
Three divergence clusters, one shared fault: the origin endpoint's `Segment.TsIncludeDvbSubtitles` is always reported as the member's default-off state, so the DVB-subtitle passthrough an endpoint is configured with is never visible on the create response, on a later read, or on an update response. The false value is what the store holds, which is why the same single key diverges on all three operations of the same endpoint. 3 causes, numbered below; each must be closed.

Cause 1 of 3: CreateOriginEndpoint reports Segment.TsIncludeDvbSubtitles off for an endpoint whose segment configuration selects the passthrough.
AWS: Smithy (mediapackagev2) models Segment.TsIncludeDvbSubtitles as a Boolean member of the Segment structure, bound to CreateOriginEndpoint's input Segment and to the required Segment of CreateOriginEndpointOutput, documented "By default, MediaPackage excludes all digital video broadcasting (DVB) subtitles from the output. When selected, MediaPackage passes through DVB subtitles into the output." So the member is default-off only when the request leaves it unset; when the request selects it, the service materializes the segment it will use and reports the selected state back on the 200 create response. Recorded behavior: the create response for this endpoint carries Segment.TsIncludeDvbSubtitles true.
Emulator: the 200 create response carries Segment.TsIncludeDvbSubtitles false (replay detail `$.Segment.TsIncludeDvbSubtitles: value_mismatch (expected True, got False)`); every other Segment member of the same response matches, so only this toggle is lost. Hypothesis: the submitted toggle never reaches the segment materialization — `crate::state::materialized_segment` keeps an already-present value (`segment.ts_include_dvb_subtitles = Some(segment.ts_include_dvb_subtitles.unwrap_or(DEFAULT_TS_INCLUDE_DVB_SUBTITLES))`), so what is stored is the `false` default, meaning the value is dropped on the way in rather than overwritten there.
Why: a client that enables DVB-subtitle passthrough gets a 200 whose body says the passthrough is off. Configuration-reconciling clients (CDK/CloudFormation/Terraform-style diff loops) see drift that they cannot correct — each re-apply sets the member again and reads back false, so the endpoint never converges — and clients that gate downstream packaging on the reported value conclude subtitles are being stripped.
Fix: the CreateOriginEndpoint handler's reading of the submitted Segment and the segment it materializes into state (services/service-com-amazonaws-mediapackagev2-mediapackagev2/src/ops/create_origin_endpoint.rs around the `crate::state::materialized_segment(input.segment, ...)` call, with the member kept by services/service-com-amazonaws-mediapackagev2-mediapackagev2/src/state.rs `materialized_segment`): the selected toggle must survive into the stored record so the create response reports it.
Traces: mediapackagev2-create-origin-endpoint-multiple-hls-manifests-url-uniqueness#task#3 (representative); also mediapackagev2-multiple-origin-endpoints-isolation#task#3, mediapackagev2-multiple-origin-endpoints-isolation#task#4, mediapackagev2-origin-endpoint-lifecycle#task#3.

Cause 2 of 3: GetOriginEndpoint reports the same member off, so the wrong value is persisted, not just mis-serialized on the create.
AWS: Smithy GetOriginEndpoint returns the same Segment structure, and the service reports the segment configuration it stored for the endpoint, so a read after a create that selected the passthrough reports Segment.TsIncludeDvbSubtitles true. Recorded behavior: the 200 read response carries true.
Emulator: the 200 read response carries false (`$.Segment.TsIncludeDvbSubtitles: value_mismatch (expected True, got False)`), matching the create response it is read back from — the endpoint record itself holds the default-off value.
Why: the divergence is durable rather than a one-response slip: every later read, and the endpoint's list projection built from the same record, reports a packaging setting the endpoint was not created with, so a client cannot recover the real configuration by re-reading.
Fix: the stored origin-endpoint record's segment (state.rs, the endpoint's `segment` field as written by the create path) — once the create stores the selected value, GetOriginEndpoint's serializer needs no change; it must not be patched to re-derive the member at read time.
Traces: mediapackagev2-create-origin-endpoint-multiple-hls-manifests-url-uniqueness#task#4 (representative); also mediapackagev2-multiple-origin-endpoints-isolation#task#6, mediapackagev2-multiple-origin-endpoints-isolation#task#7, mediapackagev2-origin-endpoint-lifecycle#task#4, mediapackagev2-origin-endpoint-lifecycle#task#6.

Cause 3 of 3: UpdateOriginEndpoint also reports the member off, so an update cannot set or keep the passthrough either.
AWS: Smithy UpdateOriginEndpoint takes a Segment on input and returns the same required Segment on output; the update replaces the endpoint's segment configuration with the materialized result of the submitted one, so an update that selects DVB-subtitle passthrough reports Segment.TsIncludeDvbSubtitles true on its 200 response (and the following read repeats it). Recorded behavior: the 200 update response carries true.
Emulator: the 200 update response carries false (`$.Segment.TsIncludeDvbSubtitles: value_mismatch (expected True, got False)`), and the read that follows it in the same fixture repeats false — so the update is not a repair path for cause 1 either.
Why: a client that discovers the drift and issues an update to correct it gets another 200 reporting the member off; there is no request sequence through which the emulator ever reports the passthrough on, which makes the member effectively unsettable.
Fix: the UpdateOriginEndpoint handler's reading of the submitted Segment and the replacement segment it writes to state (services/service-com-amazonaws-mediapackagev2-mediapackagev2/src/ops/update_origin_endpoint.rs), through the same `materialized_segment` seam as the create.
Traces: mediapackagev2-origin-endpoint-lifecycle#task#5 (representative, the whole cluster).

No open mediapackagev2 issue covers this member: the open origin-endpoint issues concern manifest StartTag.TimeOffset validation (20261204T194909Z-mediapackagev2-createoriginendpoint-validation--r3), the harvest-job/pinned-window guard on update (20261205T023417Z-mediapackagev2-updateoriginendpoint-validation--r3) and CdnAuthConfiguration gating (20261203T024923Z-mediapackagev2-putoriginendpointpolicy-wrong-behavior--r2), none of which touches the segment's reported configuration.

## Evidence
Replay of trace set simparity-wire-aws-v1 (96 steps, 86 passed, 10 mismatched, score 89.6%) produced exactly 3 divergence clusters, all mediapackagev2, all with the same single diverging key and no status divergence:

1. CreateOriginEndpoint — expected_status 200, actual_status 200, detail `$.Segment.TsIncludeDvbSubtitles: value_mismatch (expected True, got False)`; fixture mediapackagev2-create-origin-endpoint-multiple-hls-manifests-url-uniqueness, step task#3; 4 further affected steps (mediapackagev2-multiple-origin-endpoints-isolation#task#3, #task#4, mediapackagev2-origin-endpoint-lifecycle#task#3).
2. GetOriginEndpoint — expected_status 200, actual_status 200, same detail; fixture mediapackagev2-create-origin-endpoint-multiple-hls-manifests-url-uniqueness, step task#4; 5 further affected steps (mediapackagev2-multiple-origin-endpoints-isolation#task#6, #task#7, mediapackagev2-origin-endpoint-lifecycle#task#4, #task#6).
3. UpdateOriginEndpoint — expected_status 200, actual_status 200, same detail; fixture mediapackagev2-origin-endpoint-lifecycle, step task#5.

Expected (AWS, recorded): Segment.TsIncludeDvbSubtitles = true on the create, read and update responses of an endpoint configured with DVB-subtitle passthrough.
Actual (emulator): Segment.TsIncludeDvbSubtitles = false on all three, with every other Segment member matching.

Model evidence: Smithy mediapackagev2 Segment.TsIncludeDvbSubtitles -> Boolean, doc "By default, MediaPackage excludes all digital video broadcasting (DVB) subtitles from the output. When selected, MediaPackage passes through DVB subtitles into the output."; Segment is optional on CreateOriginEndpoint/UpdateOriginEndpoint input and required on their output and on GetOriginEndpoint output.
Code evidence: state.rs `materialized_segment` sets `segment.ts_include_dvb_subtitles = Some(segment.ts_include_dvb_subtitles.unwrap_or(DEFAULT_TS_INCLUDE_DVB_SUBTITLES))` with `DEFAULT_TS_INCLUDE_DVB_SUBTITLES: bool = false`, i.e. it preserves an already-set value — so the stored false means the selected value is lost before that point.

## Steps to Reproduce
1. Replay the mediapackagev2 fixtures of trace set simparity-wire-aws-v1 against the emulator.
2. Cause 1: replay mediapackagev2-create-origin-endpoint-multiple-hls-manifests-url-uniqueness step task#3 — a CreateOriginEndpoint whose Segment selects DVB-subtitle passthrough. The 200 response's $.Segment.TsIncludeDvbSubtitles is false where the recording has true.
3. Cause 2: replay the same fixture's step task#4 — GetOriginEndpoint on the endpoint just created. $.Segment.TsIncludeDvbSubtitles is false, showing the default-off value was persisted.
4. Cause 3: replay mediapackagev2-origin-endpoint-lifecycle step task#5 — UpdateOriginEndpoint carrying the same selection. The 200 response's $.Segment.TsIncludeDvbSubtitles is false, and step task#6 (the following read) repeats false.
5. All three steps return the expected 200 status; only the Segment.TsIncludeDvbSubtitles value diverges.
