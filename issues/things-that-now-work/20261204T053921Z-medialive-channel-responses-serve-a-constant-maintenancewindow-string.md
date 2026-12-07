Issue-Source: trace-sweep-divergence
Issue-Trace: medialive-cmc-traj-attached-input-conflicts-and-delete-order
Issue-Step: task#7
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: medialive-cmc-traj-attached-input-conflicts-and-delete-order medialive-cmc-traj-role-mistakes-and-idempotent-retry
Issue-Shape-Id: com.amazonaws.medialive#MediaLive
Issue-Key: medialive|DescribeChannel|2xx->2xx|$.maintenanceWindow
Issue-Key: medialive|DeleteChannel|2xx->2xx|$.maintenanceWindow
Issue-Key: medialive|CreateChannel|2xx->2xx|$.channel.maintenanceWindow
Issue-Commit: cd052f019627af800b92e4baabf966f269e37f4a

# medialive Channel responses serve a constant maintenanceWindow string instead of AWS's modeled maintenance settings

> _Note: this issue was identified against the code base at commit `cd052f019627af800b92e4baabf966f269e37f4a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeChannel

## Description
This bundle has 3 causes. All three are the SAME defect reached through three different operations: every code path that serializes a MediaLive Channel emits a top-level `maintenanceWindow` member holding a fixed, hard-coded day+time string, rather than the per-channel maintenance settings AWS reports. A fixer must close all 3 before submitting.

Shared background (applies to every cause below):

AWS: Smithy (services/service-com-amazonaws-medialive-medialive/smithy-model/com-amazonaws-medialive-medialive.json) — `com.amazonaws.medialive#Channel` has NO `maintenanceWindow` member. Its maintenance surface is the single member `Maintenance` (jsonName `maintenance`), targeting `com.amazonaws.medialive#MaintenanceStatus`, a structure of four members: `MaintenanceDay` (jsonName `maintenanceDay`, enum `MaintenanceDay`), `MaintenanceDeadline` (jsonName `maintenanceDeadline`, string, "Maintenance is required by the displayed date and time. Date and time is in ISO."), `MaintenanceScheduledDate` (jsonName `maintenanceScheduledDate`, string, "The currently scheduled maintenance date and time. Date and time is in ISO.") and `MaintenanceStartTime` (jsonName `maintenanceStartTime`, string, "The currently selected maintenance start time. Time is in UTC."). So AWS reports the maintenance window as typed, separately addressable members whose values derive from the channel's own maintenance configuration (the `maintenance` block supplied at CreateChannel / UpdateChannel, plus the service-assigned deadline/scheduled date) — never as one pre-joined `"<DAY> <HH>:<MM>"` string, and never as a value that is identical for every channel. Beyond that, the recorded responses carry this member with a value the corpus marks shape-only (`<shaped-not-asserted>`), i.e. a value that legitimately varies per channel and per run — recorded behavior only for the exact rendering.

Emulator: every Channel-shaped response body carries `maintenanceWindow` with the one literal value `TUESDAY 16:00`, byte-identical across channels, across fixtures and across operations. It is a single constant baked into the Channel serializer/state, not derived from the request or from stored per-channel maintenance state, so the replay comparator rejects it against the recording's shape-only expectation on every Channel response in the corpus.

Why: a client that reads a channel's maintenance window off a MediaLive response gets the wrong answer twice over. It cannot find `maintenance.maintenanceDay` / `maintenance.maintenanceStartTime` / `maintenance.maintenanceDeadline` / `maintenance.maintenanceScheduledDate` where the model says they are, so SDK deserializers populate `Maintenance` as absent and any code that schedules around the maintenance deadline or asserts that the window it just set via CreateChannel/UpdateChannel round-trips sees nothing. And because the substitute field is a constant, every channel in the account appears to share one window: a test that creates two channels with different maintenance days, or that changes a channel's window and re-describes it, cannot observe any difference and so passes against the emulator while failing against AWS.

Fix: the Channel response serializer shared by the CreateChannel, DescribeChannel and DeleteChannel handlers, plus the channel state that backs it. Drop the unmodeled flat `maintenanceWindow` member, persist the channel's maintenance settings on create/update, and serialize them as the modeled `maintenance` object with its four members so each channel reports its own window instead of one global literal.

Cause 1 of 3 — DescribeChannel. Fixture medialive-cmc-traj-attached-input-conflicts-and-delete-order, step task#7 (cluster of 5 steps, status 200 vs expected 200). Divergence: `$.maintenanceWindow: value_mismatch (expected '<shaped-not-asserted>', got 'TUESDAY 16:00')`. The fixed text of the emitted value is the whole string; nothing in it is taken from the request or from state — `TUESDAY` should be the channel's own `maintenanceDay` and `16:00` its own `maintenanceStartTime`, both carried under the modeled `maintenance` object.

Cause 2 of 3 — DeleteChannel. Fixture medialive-cmc-traj-attached-input-conflicts-and-delete-order, step task#11 (cluster of 2 steps, status 200 vs expected 200). Divergence: `$.maintenanceWindow: value_mismatch (expected '<shaped-not-asserted>', got 'TUESDAY 16:00')`. DeleteChannel returns the Channel shape too, so the same constant leaks out of the delete path; the deleted channel's own recorded maintenance settings are what belongs there.

Cause 3 of 3 — CreateChannel. Fixture medialive-cmc-traj-role-mistakes-and-idempotent-retry, step task#9 (cluster of 2 steps, status 201 vs expected 201). Divergence: `$.channel.maintenanceWindow: value_mismatch (expected '<shaped-not-asserted>', got 'TUESDAY 16:00')`. Here the defect is most visible: the maintenance settings the caller just submitted in the CreateChannel request are discarded and the constant is echoed under `$.channel`, so the create response does not reflect the request at all.

Related open issues that do NOT cover this: 20261103T014723Z-medialive-channel-tombstones-security-group-tags-and-pull.md (channel tombstones / security-group tags / pull-input security groups) and 20261130T003042Z-medialive-sdisource-responses-omit-the-tags-map-on.md (SdiSource tags) both touch channel-adjacent serialization but neither mentions `maintenanceWindow` or the `maintenance` structure.

## Evidence
Replay of corpus simparity-wire-aws-v1 against the emulator built from this checkout: 174 steps, 13 mismatched, 7 divergence clusters. Three clusters (9 steps total) are net-new and all key on the same JSON path.

Cause 1 — DescribeChannel, divergence_key `service=medialive|DescribeChannel|status=200->200|keys=$.maintenanceWindow`
  expected_status 200 / actual_status 200
  detail: $.maintenanceWindow: value_mismatch (expected '<shaped-not-asserted>', got 'TUESDAY 16:00')
  affected (5): medialive-cmc-traj-attached-input-conflicts-and-delete-order#task#7, #task#12, #task#14, medialive-cmc-traj-role-mistakes-and-idempotent-retry#task#10, medialive-cmc-traj-role-mistakes-and-idempotent-retry#teardown#14

Cause 2 — DeleteChannel, divergence_key `service=medialive|DeleteChannel|status=200->200|keys=$.maintenanceWindow`
  expected_status 200 / actual_status 200
  detail: $.maintenanceWindow: value_mismatch (expected '<shaped-not-asserted>', got 'TUESDAY 16:00')
  affected (2): medialive-cmc-traj-attached-input-conflicts-and-delete-order#task#11, medialive-cmc-traj-role-mistakes-and-idempotent-retry#teardown#13

Cause 3 — CreateChannel, divergence_key `service=medialive|CreateChannel|status=201->201|keys=$.channel.maintenanceWindow`
  expected_status 201 / actual_status 201
  detail: $.channel.maintenanceWindow: value_mismatch (expected '<shaped-not-asserted>', got 'TUESDAY 16:00')
  affected (2): medialive-cmc-traj-role-mistakes-and-idempotent-retry#task#9, medialive-cmc-traj-role-mistakes-and-idempotent-retry#task#11

Expected per the model: no `maintenanceWindow` member anywhere in the Channel body; instead `maintenance` = { maintenanceDay: <MaintenanceDay enum>, maintenanceStartTime: <UTC time>, maintenanceDeadline: <ISO date-time>, maintenanceScheduledDate: <ISO date-time> }, each value derived from that channel's configuration and the service's schedule. Actual: the single literal string `TUESDAY 16:00`, identical in all 9 steps of all 3 clusters and in both fixtures, and no `maintenance` object at all.

Note on per-run values: the constant `TUESDAY 16:00` is NOT being reported as a per-run value difference — it is invariant across runs. The defect is that it is invariant across CHANNELS and that it occupies an unmodeled member name.

## Steps to Reproduce
1. git clone the repo and boot the emulator built from this checkout.
2. Replay the simparity-wire-aws-v1 wire corpus (replay_wire_corpus). 13 of 174 steps mismatch.
3. Cause 1: replay fixture medialive-cmc-traj-attached-input-conflicts-and-delete-order and stop at step task#7 (DescribeChannel on a channel created earlier in the trajectory). Inspect the 200 response body: it contains "maintenanceWindow": "TUESDAY 16:00" and no "maintenance" object. Steps task#12 and task#14 of the same fixture and task#10 / teardown#14 of medialive-cmc-traj-role-mistakes-and-idempotent-retry reproduce it identically.
4. Cause 2: replay medialive-cmc-traj-attached-input-conflicts-and-delete-order step task#11 (DeleteChannel). The 200 Channel body again carries "maintenanceWindow": "TUESDAY 16:00". Same at medialive-cmc-traj-role-mistakes-and-idempotent-retry#teardown#13.
5. Cause 3: replay medialive-cmc-traj-role-mistakes-and-idempotent-retry step task#9 (CreateChannel). The 201 body carries "$.channel.maintenanceWindow": "TUESDAY 16:00" regardless of the maintenance settings in the CreateChannel request. Step task#11 of the same fixture repeats it.
6. Cross-check the contract: smithy_query(query="shape", shape="Channel,MaintenanceStatus", model_path="services/service-com-amazonaws-medialive-medialive/smithy-model/com-amazonaws-medialive-medialive.json") — Channel exposes `Maintenance` (jsonName "maintenance") -> MaintenanceStatus{maintenanceDay, maintenanceDeadline, maintenanceScheduledDate, maintenanceStartTime} and has no member named maintenanceWindow.
7. Create two channels with different maintenance days and describe both: the emulator reports the same "TUESDAY 16:00" for each, demonstrating the value is a global constant rather than per-channel state.
