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
Issue-Commit: ac8b4d67d5aa849ef8c281996b8f7d154b97a4dc

# medialive channel responses serve a literal day-and-hour maintenanceWindow that does not match the recorded shape

> _Note: this issue was identified against the code base at commit `ac8b4d67d5aa849ef8c281996b8f7d154b97a4dc`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
DescribeChannel

## Description
Every channel-shaped response the emulator serves carries a `maintenanceWindow` value that the recorded AWS response does not match. The emulator derives it from the channel id: state.rs `assigned_maintenance_window(id)` picks a day out of `MAINTENANCE_DAYS` and formats a whole-hour start time, and the channel response then reports that pair as the single literal string `TUESDAY 16:00` (day, space, `HH:00`). The recorded response's value for the same path is one the comparator holds to a shape rather than to a literal (it prints as `<shaped-not-asserted>`), and the emulator's literal fails that shape — the mismatch is about the FORM of the value, not about which day or hour was picked. Hypothesis: the recorded value is not a bare "<DAY> <HH>:00" concatenation but the structured/encoded window form AWS serves, so a day-plus-hour string can never satisfy it. 3 causes, one per operation that returns a channel.

Cause 1 of 3: DescribeChannel reports a non-conforming `maintenanceWindow`.
AWS: Smithy: DescribeChannel (GET /prod/channels/{ChannelId}, success 200) output declares `Maintenance` (jsonName `maintenance`, target MaintenanceStatus {maintenanceDay enum, maintenanceDeadline, maintenanceScheduledDate, maintenanceStartTime}) and declares NO `maintenanceWindow` member — so for this path it is recorded behavior only: the recorded 200 response carries a `maintenanceWindow` whose value is held to the recorded shape, which a `<DAY> <HH>:00` string does not have. No error code or message is involved (status 200 on both sides).
Emulator: answers 200 with `$.maintenanceWindow` = the literal string `TUESDAY 16:00`; replay reports `$.maintenanceWindow: value_mismatch (expected '<shaped-not-asserted>', got 'TUESDAY 16:00')`.
Why: a client that parses a channel's maintenance window (to schedule around it, or to render it) gets a value in a form AWS never emits, so its parse fails or yields a bogus window; the day and hour themselves are service-chosen and not a requirement, but the shape of the field is.
Fix: the channel response projection — `ComAmazonawsMedialiveMedialiveState::channel_description` and the `assigned_maintenance_window` / `choose_maintenance_window` helpers it reads (state.rs around lines 4432-4500) — must emit the maintenance window in the shape the recording carries instead of concatenating `maintenance_day` and `maintenance_start_time` into one string.
Traces: medialive-cmc-traj-attached-input-conflicts-and-delete-order#task#7 (cluster also covers that fixture's task#12 and task#14, and medialive-cmc-traj-role-mistakes-and-idempotent-retry#task#10 and #teardown#14).

Cause 2 of 3: DeleteChannel reports the same non-conforming `maintenanceWindow`.
AWS: Smithy: DeleteChannel returns the channel-shaped body (the same members as DescribeChannel, including `maintenance`/MaintenanceStatus and no modeled `maintenanceWindow`), success 200. Recorded behavior only for this path: the recorded delete response's `maintenanceWindow` is shape-asserted and a day-plus-hour string does not satisfy it.
Emulator: 200 with `$.maintenanceWindow` = `TUESDAY 16:00` — `value_mismatch (expected '<shaped-not-asserted>', got 'TUESDAY 16:00')`.
Why: the delete response is the final snapshot of the channel; a client archiving or diffing it records a window in a form AWS never produced.
Fix: same projection as Cause 1, reached from the DeleteChannel handler.
Traces: medialive-cmc-traj-attached-input-conflicts-and-delete-order#task#11 (cluster also covers medialive-cmc-traj-role-mistakes-and-idempotent-retry#teardown#13).

Cause 3 of 3: CreateChannel reports the same non-conforming value under `channel.maintenanceWindow`.
AWS: Smithy: CreateChannel (POST /prod/channels; this emulator answers the recorded 201) output member `Channel` (jsonName `channel`, target Channel); the Channel structure declares `Maintenance` (MaintenanceStatus) and no `maintenanceWindow`. Recorded behavior only: the recorded 201 body's `channel.maintenanceWindow` is shape-asserted, and the request's `maintenance` (MaintenanceCreateSettings: maintenanceDay, maintenanceStartTime) is what selects the window's content.
Emulator: 201 with `$.channel.maintenanceWindow` = `TUESDAY 16:00` — `value_mismatch (expected '<shaped-not-asserted>', got 'TUESDAY 16:00')`.
Why: the create response is where a client learns the window assigned to a new channel; in this form it cannot be fed back into anything that expects AWS's representation.
Fix: same projection as Cause 1, reached from the CreateChannel handler (the window chosen from the request via `choose_maintenance_window` must be rendered in the recorded shape).
Traces: medialive-cmc-traj-role-mistakes-and-idempotent-retry#task#9 (cluster also covers that fixture's task#11).

## Evidence
Replay of trace set simparity-wire-aws-v1 (28 fixtures, 174 steps, 142 passed, 31 mismatched, score 81.6%).

Cause 1 — DescribeChannel, fixture medialive-cmc-traj-attached-input-conflicts-and-delete-order step task#7: expected status 200, actual 200; `$.maintenanceWindow: value_mismatch (expected '<shaped-not-asserted>', got 'TUESDAY 16:00')`; divergence key `service=medialive|DescribeChannel|status=200->200|keys=$.maintenanceWindow`; 5 steps affected.
Cause 2 — DeleteChannel, same fixture step task#11: expected 200, actual 200; `$.maintenanceWindow: value_mismatch (expected '<shaped-not-asserted>', got 'TUESDAY 16:00')`; key `service=medialive|DeleteChannel|status=200->200|keys=$.maintenanceWindow`; 2 steps affected.
Cause 3 — CreateChannel, fixture medialive-cmc-traj-role-mistakes-and-idempotent-retry step task#9: expected 201, actual 201; `$.channel.maintenanceWindow: value_mismatch (expected '<shaped-not-asserted>', got 'TUESDAY 16:00')`; key `service=medialive|CreateChannel|status=201->201|keys=$.channel.maintenanceWindow`; 2 steps affected.

Source of the emitted value: services/service-com-amazonaws-medialive-medialive/src/state.rs `MAINTENANCE_DAYS` (line 4436) and `assigned_maintenance_window` (line 4470, `maintenance_start_time: Some(format!("{hour:02}:00"))`), seeded off the channel id. The day/hour pair is not the defect — the single concatenated string served under `maintenanceWindow` is.

## Steps to Reproduce
1. POST /prod/channels with a channelClass and a `maintenance` block -> 201. Read `$.channel.maintenanceWindow`: a literal `"<DAY> <HH>:00"` string (e.g. `TUESDAY 16:00`), which does not match the recorded response's shape for that path.
2. GET /prod/channels/{channelId} -> 200. `$.maintenanceWindow` carries the same literal form.
3. DELETE /prod/channels/{channelId} -> 200. `$.maintenanceWindow` again carries the same literal form.
Or replay fixtures medialive-cmc-traj-attached-input-conflicts-and-delete-order (task#7, task#11) and medialive-cmc-traj-role-mistakes-and-idempotent-retry (task#9) from simparity-wire-aws-v1.
