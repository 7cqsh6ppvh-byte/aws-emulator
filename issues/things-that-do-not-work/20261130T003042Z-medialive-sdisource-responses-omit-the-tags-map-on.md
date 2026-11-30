Issue-Source: trace-sweep-divergence
Issue-Trace: medialive-sdi-source-lifecycle
Issue-Step: task#1
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: medialive-sdi-source-lifecycle medialive-sdi-source-quad-mode-transition medialive-sdi-source-update-changes-type
Issue-Shape-Id: com.amazonaws.medialive#MediaLive
Issue-Key: medialive|CreateSdiSource|2xx->2xx|$.sdiSource.tags
Issue-Key: medialive|DescribeSdiSource|2xx->2xx|$.sdiSource.tags
Issue-Key: medialive|UpdateSdiSource|2xx->2xx|$.sdiSource.tags
Issue-Key: medialive|DeleteSdiSource|2xx->2xx|$.sdiSource.tags
Issue-Commit: ac8b4d67d5aa849ef8c281996b8f7d154b97a4dc

# medialive SdiSource responses omit the tags map on Create/Describe/Update/Delete

> _Note: this issue was identified against the code base at commit `ac8b4d67d5aa849ef8c281996b8f7d154b97a4dc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
CreateSdiSource

## Description
Every SdiSource-shaped response the emulator serves drops the `tags` member, so the `sdiSource` object comes back with no tag collection at all where AWS always carries one (an empty JSON object `{}` when the source holds no tags). The emulator DOES store the tags the create request supplied (services/service-com-amazonaws-medialive-medialive/src/ops/create_sdi_source.rs:246 `source.tags = input.tags.unwrap_or_default();`) — it is the response projection that never emits them. 4 causes, one per operation that returns an `sdiSource`.

Cause 1 of 4: CreateSdiSource (HTTP 201) omits `sdiSource.tags`.
AWS: Smithy: CreateSdiSource input member `Tags` (target `Tags`, jsonName `tags`, map<string,string>, doc "A collection of key-value pairs"); output member `SdiSource` (jsonName `sdiSource`). The on-disk `SdiSource` structure in this repo's model declares only arn/id/inputs/mode/name/state/type and NO `tags` member, so for this member it is recorded behavior only: the recorded AWS response for a created SDI source carries `sdiSource.tags` as a JSON object — `{}` for a source created with no tags, and the submitted key/value pairs otherwise. Status 201, no error involved.
Emulator: `$.sdiSource.tags` is absent — replay reports `$.sdiSource.tags: missing (expected {}, got None)` with status 201 matching.
Why: a client that creates a source and reads `sdiSource.tags` back to confirm what it tagged (or iterates the map) sees a null/absent field instead of an empty map, so tag-aware code either NPEs/unwraps nothing or concludes the tags it just submitted were not applied.
Fix: the SdiSource response projection — `ComAmazonawsMedialiveMedialiveState::sdi_source_description` (the single builder every SdiSource response reads out of, state.rs) plus the `SdiSource` output shape it fills — must emit `tags`, defaulting to an empty map when the stored record carries none.
Traces: medialive-sdi-source-lifecycle#task#1 (cluster also covers medialive-sdi-source-quad-mode-transition#task#1 and medialive-sdi-source-update-changes-type#task#1).

Cause 2 of 4: DescribeSdiSource (HTTP 200) omits `sdiSource.tags`.
AWS: Smithy: DescribeSdiSource output member `SdiSource` (jsonName `sdiSource`); the model's SdiSource shape has no `tags` member, so recorded behavior only: the recorded read of an SDI source carries `sdiSource.tags` as an object (`{}` when untagged). Status 200.
Emulator: `$.sdiSource.tags: missing (expected {}, got None)`, status 200.
Why: a reader cannot see an SDI source's tags through the resource's own describe call, so tag reconciliation loops never converge.
Fix: same projection as Cause 1, reached from the DescribeSdiSource handler.
Traces: medialive-sdi-source-lifecycle#task#2 (cluster also covers medialive-sdi-source-lifecycle#task#5, medialive-sdi-source-lifecycle#teardown#7, medialive-sdi-source-quad-mode-transition#task#3, medialive-sdi-source-update-changes-type#task#3, medialive-sdi-source-update-changes-type#teardown#5).

Cause 3 of 4: UpdateSdiSource (HTTP 200) omits `sdiSource.tags`.
AWS: Smithy: UpdateSdiSource output member `SdiSource` (jsonName `sdiSource`); recorded behavior only for the member — the recorded update response carries `sdiSource.tags` as an object (`{}` when untagged), unchanged by an update that does not touch tags. Status 200.
Emulator: `$.sdiSource.tags: missing (expected {}, got None)`, status 200.
Why: a client that mutates mode/type and re-reads the returned object loses the tag state it had, so it cannot tell an untagged source from one whose tags the service failed to report.
Fix: same projection as Cause 1, reached from the UpdateSdiSource handler.
Traces: medialive-sdi-source-lifecycle#task#4 (cluster also covers medialive-sdi-source-quad-mode-transition#task#2, medialive-sdi-source-update-changes-type#task#2).

Cause 4 of 4: DeleteSdiSource (HTTP 200) omits `sdiSource.tags`.
AWS: Smithy: DeleteSdiSource output member `SdiSource` (jsonName `sdiSource`); recorded behavior only for the member — the recorded delete response echoes the deleted source including `sdiSource.tags` as an object (`{}` when untagged). Status 200.
Emulator: `$.sdiSource.tags: missing (expected {}, got None)`, status 200.
Why: the delete response is the last view of the resource; a client archiving it loses the tag map entirely.
Fix: same projection as Cause 1, reached from the DeleteSdiSource handler.
Traces: medialive-sdi-source-lifecycle#teardown#6 (cluster also covers medialive-sdi-source-quad-mode-transition#teardown#4).

## Evidence
Replay of trace set simparity-wire-aws-v1 (28 fixtures, 174 steps, 142 passed, 31 mismatched).

Cause 1 — CreateSdiSource, fixture medialive-sdi-source-lifecycle step task#1: expected status 201, actual 201; body diff `$.sdiSource.tags: missing (expected {}, got None)`; divergence key `service=medialive|CreateSdiSource|status=201->201|keys=$.sdiSource.tags`; 3 steps affected.
Cause 2 — DescribeSdiSource, fixture medialive-sdi-source-lifecycle step task#2: expected 200, actual 200; `$.sdiSource.tags: missing (expected {}, got None)`; key `service=medialive|DescribeSdiSource|status=200->200|keys=$.sdiSource.tags`; 6 steps affected.
Cause 3 — UpdateSdiSource, fixture medialive-sdi-source-lifecycle step task#4: expected 200, actual 200; `$.sdiSource.tags: missing (expected {}, got None)`; key `service=medialive|UpdateSdiSource|status=200->200|keys=$.sdiSource.tags`; 3 steps affected.
Cause 4 — DeleteSdiSource, fixture medialive-sdi-source-lifecycle step teardown#6: expected 200, actual 200; `$.sdiSource.tags: missing (expected {}, got None)`; key `service=medialive|DeleteSdiSource|status=200->200|keys=$.sdiSource.tags`; 2 steps affected.

The tags are present in state (ops/create_sdi_source.rs:246) but never serialized; the on-disk model's SdiSource shape lacks the member, which is the likely root (Hypothesis: the generated output struct has nowhere to put the stored map).

## Steps to Reproduce
1. POST /prod/sdiSources with a body naming `name` and `type` (no `tags`) -> 201. Read `$.sdiSource.tags`: absent; AWS returns `{}`.
2. GET /prod/sdiSources/{sdiSourceId} -> 200. `$.sdiSource.tags` absent.
3. PATCH/PUT the source (UpdateSdiSource) changing `mode` or `type` -> 200. `$.sdiSource.tags` absent.
4. DELETE /prod/sdiSources/{sdiSourceId} -> 200. `$.sdiSource.tags` absent.
5. Repeat step 1 with `tags: {"k":"v"}` — the map is stored but still never appears in any of the four responses.
Or replay fixtures medialive-sdi-source-lifecycle, medialive-sdi-source-quad-mode-transition and medialive-sdi-source-update-changes-type from simparity-wire-aws-v1.
