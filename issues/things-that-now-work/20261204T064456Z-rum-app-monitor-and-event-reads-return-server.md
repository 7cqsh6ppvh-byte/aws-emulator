Issue-Source: trace-sweep-divergence
Issue-Trace: rum-app-monitor-full-configuration
Issue-Step: task#2
Issue-Severity: MEDIUM
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: rum-app-monitor-full-configuration rum-basic-app-monitor-lifecycle rum-page-view-event-is-returned-by-get-app-monitor-data
Issue-Shape-Id: com.amazonaws.rum#RUM
Issue-Key: rum|GetAppMonitor|2xx->2xx|$.AppMonitor.DataStorage.CwLog.CwLogGroup
Issue-Key: rum|GetAppMonitorData|2xx->2xx|$.Events[*]
Issue-Commit: 3f3f3fc9fc3f62d283b3f5fa0915cc904fcdfcc0

# RUM app-monitor and event reads return server-recomputed values instead of the stored ones

## Resolution (both causes declined: per-run values, the rule is already implemented)

Neither cause is a defect in this checkout: both reads already answer from the value that was
stored for the resource/event, and each expected side is ONE recorded run's generated value.
The resolution adds the tests that pin the second rule end to end, beside the suite that
already pins the first.

Cause 1 — `GetAppMonitor`'s `DataStorage.CwLog.CwLogGroup` — DECLINED, for the fifth filing of
this one cluster and for the reason the fourth
(`20261130T121642Z-rum-getappmonitor-s-vended-cwloggroup-still-fails-the-corpus.md`) recorded.
(a) The replay reports `value_mismatch` whose EXPECTED side is the raw, unresolved binding
`{{cw_log_group}}`: nothing in the replay ever bound it, so the corpus obtained no value to
compare against. (b) The rule: the log-group name a read reports for an app monitor is the one
name the service vended for THAT monitor when copies were turned on — minted once, held in
state, equal to the name of the group the service provisioned in CloudWatch Logs, stable across
every read for the life of the monitor and distinct per monitor. (c) There is no root cause left
in the code: `state.rs` (`mint_cw_log_group`, `AppMonitorRecord::vended_log_group`,
`AppMonitorRecord::cw_log_group`) mints the name once and every read projects that stored value,
`state/cw_log_delivery.rs` (`provision_log_group`) creates the group under exactly it, and
`tests/all/vended_cw_log_group.rs` pins the family, the stability, the per-monitor distinctness,
the identity with the group CloudWatch Logs holds, and that the service-chosen part is drawn for
the monitor rather than computed from the request. `CwLog$CwLogGroup` is an unconstrained
`String` in the model ("The name of the log group where the copies are stored"), so the part the
service draws is a server-generated per-run value of the modelled type: the recorded literal is
one run's, and deriving it from the request or from the recording to make the comparison match is
exactly what must not be done. Four behaviours (a 12-hex run, the creation instant in epoch
milliseconds, a 36-character UUID, a name carrying no monitor name) replay identically, and the
name is observable in this API only through `GetAppMonitor` of a monitor that keeps copies
(`CreateAppMonitor` answers `Id` alone, `UpdateAppMonitor` an empty body, `AppMonitorSummary` no
`DataStorage`) — which is the step that diverges.

Cause 2 — `GetAppMonitorData`'s `Events[*]` `event_timestamp` — DECLINED: the report's premise
does not hold. (a) The replay's actual `event_timestamp` equals the replayed batch's own
`RumEvent$timestamp`, not the emulator's receipt clock; the expected side is the literal the
recording captured for the run that was recorded. (b) The rule: a reported RUM event document
carries the occurrence instant the delivering client supplied for that event, in epoch
milliseconds, so the receipt clock reaches no instant of the document and a back-dated or
buffered batch is placed, reported and copied at the instant SUPPLIED. (c) No root cause in the
code: `PutRumEvents` enriches each event once at ingestion and stores the bytes
(`src/ops/put_rum_events.rs`), `event_document` writes `event_timestamp` from
`event.timestamp` through the single codec `event_timestamp_millis`
(`src/state/rum_event.rs`), and `GetAppMonitorData` replays the stored document without
re-rendering it (`src/ops/get_app_monitor_data.rs`). The identity the report reads as proof of
ingest-stamping — `event_timestamp == log_stream.seconds * 1000` — holds in the RECORDED document
as well: the evidence of `20261119T125459Z-rum-service-derived-response-fields-diverge-from-aws.md`
has the recorded `event_timestamp` at 1793914958000 beside a recorded `log_stream` whose
`seconds` "tracked the timestamp the replayed request submitted", i.e. both of the recorded
document's instants are the one instant the client sent, on the two scales the document carries
it on. What moves is the REQUEST: that same report and the one after it recorded this key's
actual at 1795092508000 and then 1796040534000 across two replays while the expected side stayed
at the recorded literal, so the batch is replayed with a freshly stamped `timestamp` each run —
a per-run client-supplied value, which is why the expected side of `event_timestamp` can only be
matched by writing one recording's literal into the handler.

What the resolution adds: two tests in `tests/all/event_instant_round_trip.rs`, the suite that
owns this instant. Over a table of occurrence instants nowhere near any run's clock — a decade
before the batch is received, the epoch, a day before the epoch, one carrying a subsecond part,
and one far after the batch is received — a delivered event is reported with `event_timestamp`
and the `log_stream` instant both equal to the instant SUPPLIED, is reported by the window
covering that instant, is reported by NO window that covers the moment of receipt but not that
instant, and reports the same document on a second read; and two deliveries of one event, in two
batches received one after the other, report the one instant. The metadata members the service
resolves from the caller's address (`countryCode`/`subdivisionCode`/`localityName`) and the
batch's own `BatchId` stay excluded, as the two previous reports excluded them: their presence is
the requirement and their values are the environment's and the caller's.

> _Note: this issue was identified against the code base at commit `3f3f3fc9fc3f62d283b3f5fa0915cc904fcdfcc0`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
GetAppMonitor

## Description
Two net-new causes, both in the rum service, share one fault: a read operation returns a value the emulator recomputes at request time instead of the value that was stored for the resource/event, so a value a client created or that AWS assigned at creation time cannot be read back.

Cause 1 of 2: GetAppMonitor reports a CwLogGroup that is not the log group vended for the app monitor (fixture rum-app-monitor-full-configuration, step task#2; same cause in rum-basic-app-monitor-lifecycle#task#4).
AWS: Smithy: GetAppMonitor -> AppMonitor.DataStorage (DataStorage) -> CwLog with members CwLogEnabled (Boolean) and CwLogGroup (String, doc "The name of the log group where the copies are stored"); GET /appmonitor/{Name}, 200. The model does not state the name's format, so for the format this is recorded behavior only: when CwLogEnabled is true AWS creates one CloudWatch Logs log group under the /aws/vendedlogs/RUMService_ prefix for that app monitor at creation time and every later read of the same app monitor reports that same existing group. The requirement is identity and stability, not a literal string: the name reported by GetAppMonitor must be the name of the log group that actually exists for this app monitor, and it must be the same on every read for the life of the monitor. The fixed part of the name is the "/aws/vendedlogs/RUMService_" prefix; everything after it is a per-resource value (the app monitor's name plus the service-assigned token) and is never a literal requirement.
Emulator: the step diverges on $.AppMonitor.DataStorage.CwLog.CwLogGroup with verdict mismatch at status 200 -> 200. The fixture's bound log-group value ({{cw_log_group}}, captured earlier in the run) does not match what GetAppMonitor answered; the emulator answered a name it synthesized from the app monitor name alone (prefix "/aws/vendedlogs/RUMService_" concatenated with the monitor name, with no persisted service-assigned token). Hypothesis: the emulator never materialises/persists a vended log group when the app monitor is created with CwLogEnabled, and instead formats a name on each GetAppMonitor, so nothing in the emulator's state agrees with the name it reports and the earlier capture resolved to nothing.
Why: a client that reads CwLogGroup from GetAppMonitor and then reads, tails or subscribes to that log group (the documented way to consume RUM's vended copies) is handed a group name that does not exist in the emulator's CloudWatch Logs state, so the read fails or returns nothing; a client that caches the name across calls can also see it change under it.
Fix: the app monitor's state plus the CreateAppMonitor/UpdateAppMonitor handlers — assign and persist the vended log group name (and register the group) once when CwLogEnabled is turned on, and have the GetAppMonitor handler/serializer return the persisted value verbatim instead of recomputing it per request.
Traces: rum-app-monitor-full-configuration#task#2 (representative), rum-basic-app-monitor-lifecycle#task#4.

Cause 2 of 2: GetAppMonitorData overwrites the client-supplied event timestamp with the ingest time (fixture rum-page-view-event-is-returned-by-get-app-monitor-data, step task#3; operation GetAppMonitorData).
AWS: Smithy: PutRumEvents.RumEvents -> RumEvent.timestamp (target Timestamp, @required, doc "The exact time that this event occurred."), alongside RumEvent.id, type, metadata and details; GetAppMonitorData (POST /appmonitor/{Name}/data, 200) returns Events as EventDataList of EventData (string) JSON documents. The event JSON AWS serves carries the event's own occurrence time in event_timestamp and the ingest/log-stream time separately in log_stream; so event_timestamp must be the timestamp the client sent on PutRumEvents for that event id, in epoch milliseconds, independent of when the batch was received.
Emulator: the step diverges on $.Events[0] with verdict mismatch at status 200 -> 200. For the same event_id the emulator serves event_timestamp equal to its own receipt time (the value is exactly log_stream.seconds * 1000 in the replayed response) rather than the timestamp the PutRumEvents call carried, which the recording shows as a distinct, earlier value. Every other field compared on that event (event_id, event_type, event_version, application_id/name/version, user_details, metadata_keys/values, event_details) matches; the per-run values in the same document (batch_id, log_stream, and the IP-derived geo members of metadata) are environment-dependent and are not part of this requirement.
Why: the event's occurrence time is destroyed on ingest and cannot be recovered. A client that queries with GetAppMonitorData's required TimeRange, buckets events into a time series, or correlates RUM events with server-side traces gets every event stamped with the ingest moment instead of when it happened: back-dated or buffered/offline batches land in the wrong window, and a query for the window the event actually occurred in returns nothing.
Fix: the PutRumEvents handler and the event state it writes — store each RumEvent's supplied timestamp on the stored event and have the GetAppMonitorData handler/serializer emit it as event_timestamp (keeping the receipt time only in log_stream and in whatever the TimeRange filter is documented to use), instead of stamping the current clock at serialization time.
Traces: rum-page-view-event-is-returned-by-get-app-monitor-data#task#3.

## Evidence
Replay of trace set simparity-wire-aws-v1 (47 fixtures, 283 steps, 280 passed, 3 mismatched, score 98.9%, emulator_up=true, bootstrap_signal=false). Both divergence clusters are service=rum, verdict=mismatch, no stub_path and no owned_by.

Cause 1 — divergence_key service=rum|GetAppMonitor|status=200->200|keys=$.AppMonitor.DataStorage.CwLog.CwLogGroup; fixture rum-app-monitor-full-configuration, step task#2; expected_status 200, actual_status 200.
  detail: $.AppMonitor.DataStorage.CwLog.CwLogGroup: value_mismatch (expected '{{cw_log_group}}', got '/aws/vendedlogs/RUMService_<app-monitor-name>'; the recorded actual was the monitor name appended straight to the /aws/vendedlogs/RUMService_ prefix with no service-assigned token).
  affected (2): rum-app-monitor-full-configuration#task#2, rum-basic-app-monitor-lifecycle#task#4 — i.e. the same field diverges on a second, independent app monitor, so it is not specific to one monitor's configuration.
  Expected: GetAppMonitor echoes the log-group name assigned to this app monitor when CwLogEnabled was turned on — the same name on every read, naming a group that exists.
  Actual: a name recomputed per request that matches no stored/bound log group for the monitor.

Cause 2 — divergence_key service=rum|GetAppMonitorData|status=200->200|keys=$.Events[0]; fixture rum-page-view-event-is-returned-by-get-app-monitor-data, step task#3; expected_status 200, actual_status 200.
  detail: $.Events[0]: value_mismatch. Same event_id in both documents; expected event_timestamp is the PutRumEvents-supplied occurrence time (an earlier instant than ingest), actual event_timestamp equals the emulator's receipt time — identical to log_stream.seconds * 1000 in the same document. All identity/detail members (event_id, event_type, event_version, application_id, application_name, application_version, user_details, metadata_keys, metadata_values, event_details) agree.
  affected (1): rum-page-view-event-is-returned-by-get-app-monitor-data#task#3.
  Expected: event_timestamp == the timestamp the client sent for that RumEvent.
  Actual: event_timestamp == ingest time, client value discarded.
  Not claimed as divergence: batch_id (per-run uuid), log_stream (ingest clock) and metadata.countryCode/subdivisionCode/localityName (derived from the caller's IP, so environment-dependent) also differ and are excluded.

## Steps to Reproduce
Cause 1 (GetAppMonitor CwLogGroup):
1. Boot the emulator from this checkout and replay fixture rum-app-monitor-full-configuration, step task#2 (also reproduces on rum-basic-app-monitor-lifecycle, step task#4).
2. Manually: CreateAppMonitor with a CwLogEnabled data storage configuration, then GET /appmonitor/{Name}.
3. Read AppMonitor.DataStorage.CwLog.CwLogGroup, then look for that log group in the emulator's CloudWatch Logs state, and call GetAppMonitor again and compare the two reported names. Observe the reported name is synthesized from the monitor name, is not the name bound earlier in the run, and names no group that was created.

Cause 2 (GetAppMonitorData event_timestamp):
1. Replay fixture rum-page-view-event-is-returned-by-get-app-monitor-data, step task#3.
2. Manually: PutRumEvents to /appmonitors/{Id}/ with one RumEvent whose timestamp is clearly in the past relative to now (e.g. an hour earlier), noting its id.
3. POST /appmonitor/{Name}/data with a TimeRange covering that past instant and inspect Events[0]. Observe event_timestamp equals the moment PutRumEvents was received (log_stream.seconds * 1000) rather than the timestamp sent, and that a TimeRange covering only the supplied timestamp does not return the event.
