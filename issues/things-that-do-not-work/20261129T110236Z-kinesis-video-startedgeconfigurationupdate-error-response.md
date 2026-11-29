Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: 675b59692446da2e6263c7d04dbaba6986509e4a

# An edge configuration is accepted for a stream already marked DELETING, and is then lost with the record, instead of the ResourceInUseException the handler's own header documents

_Filed: 2026-11-29T11:02:36Z_
_Operation: StartEdgeConfigurationUpdate | Class: error-response_

> _Note: this issue was identified against the code base at commit `675b59692446da2e6263c7d04dbaba6986509e4a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`StartEdgeConfigurationUpdate` resolves the stream, checks only whether an existing edge configuration is still `SYNCING`, and then writes `stream.edge` — it never reads `stream.status`. In this crate a deleted stream is NOT removed at once: `DeleteStream` marks it `DELETING` and the clock owes its removal after `STREAM_DELETION_SPAN` (3 s), during which the record still resolves. A `StartEdgeConfigurationUpdate` that lands in that window is answered 200 with `SyncStatus: SYNCING`, the configuration is stored on a record on its way out of the store, and `settle_clock` then removes the stream and the configuration with it — a success that persisted nothing a later caller can observe.

The operation declares `ResourceInUseException`, whose documented trigger this handler's own header quotes ("if the provided input StreamARN or ChannelARN is not in Active status"), and the crate implements exactly that gate twice elsewhere: `DeleteStream` refuses a second delete of a `DELETING` stream with `ResourceInUseException` + `STREAM_NOT_ACTIVE_MESSAGE`, and `UpdateMediaStorageConfiguration` refuses when `stream.status != STATUS_ACTIVE`. The state module even names the message constant for "a stream that EXISTS but is not in `ACTIVE` status". So one stream mutation applies the rule the crate states and this one skips it.

(Any fix must keep the `SYNCING` interlock and the existing refusal ordering; the state gate is about the stream record, not the edge configuration's sync status.)

## Evidence

The handler never reads the stream's status — services/service-com-amazonaws-kinesisvideo-kinesisvideo-20170930/src/ops/start_edge_configuration_update.rs:211-256:
```
        let stream = store
            .resolve_mut(input.stream_name.as_deref(), input.stream_arn.as_deref())
            .map_err(lookup_error)?;

        // "You will have to wait for the sync status to reach a terminal state such as:
        // IN_SYNC, or SYNC_FAILED, before using this API again. ...
        if stream
            .edge
            .as_ref()
            .is_some_and(|edge| edge.sync_status == crate::state::SYNC_STATUS_SYNCING)
        { ... ResourceInUseException ... }
...
        stream.edge = Some(edge.clone());
```

The documented trigger, quoted in this operation's own header — src/ops/start_edge_configuration_update.rs:105-111:
```
//! * `ResourceInUseException` (HTTP 400) — When the input StreamARN or ChannelARN in
//!   CLOUD_STORAGE_MODE is already mapped to a different Kinesis Video Stream resource, or if
//!   the provided input StreamARN or ChannelARN is not in Active status, try one of the
//!   following : ... The DescribeStream or
//!   DescribeSignalingChannel API to determine the status of the resource.
```

The sibling that applies the gate on the same record — src/ops/delete_stream.rs:201-218:
```
        // The state gate, before the version guard: the ONE state that blocks marking a
        // stream for deletion is a deletion already under way, and that is the condition
        // `ResourceInUseException` names ("if the provided input StreamARN or ChannelARN
        // is not in Active status … The DescribeStream … API to determine the status of
        // the resource")
...
        if stream.status == crate::state::STATUS_DELETING {
            return Err(DeleteStreamErrorModeled::ResourceInUseException(
```
and src/ops/update_media_storage_configuration.rs:249-253 (`if stream.status != crate::state::STATUS_ACTIVE || channel_status != crate::state::STATUS_ACTIVE { ... ResourceInUseException ...`).

The state is reachable and the write is then lost — src/state.rs:147-156:
```
/// How long a stream marked for deletion stays readable, reporting `DELETING`, before
/// the clock owes its removal from the store.
/// `DeleteStream` "marks the stream for deletion" rather than removing it ...
pub const STREAM_DELETION_SPAN: Duration = Duration::from_secs(3);
```
and src/state.rs:598-606, where the record (and its `edge`) is dropped:
```
        for stream in self.streams.values() {
            if stream.deletes_at.is_some_and(|instant| now >= instant) {
                due.push((stream.stream_name.clone(), stream.stream_arn.clone()));
...
            self.streams.remove(&stream_name);
```
The message constant the crate reserves for this case — src/state.rs:264-270: "How this service words a `ResourceInUseException` for a stream that EXISTS but is not in `ACTIVE` status — the case the shape is documented for" ... `pub const STREAM_NOT_ACTIVE_MESSAGE: &str = "The requested stream is not active.";`

Test coverage: tests/all/stream_deletion_state.rs:203-234 (`deleting_a_stream_whose_removal_is_under_way_is_refused_as_in_use`) pins that refusal for `DeleteStream` only; no test in the crate sends `StartEdgeConfigurationUpdate` to a `DELETING` stream, so today's 200 is unpinned.

## Steps to Reproduce

1. POST /createStream {"StreamName": "edge-1", "DataRetentionInHours": 1} and wait out state::STREAM_ACTIVATION_SPAN so the stream reports ACTIVE
2. POST /deleteStream {"StreamARN": "<arn>"} — 200; the record is now DELETING for state::STREAM_DELETION_SPAN (3 s)
3. POST /describeStream {"StreamName": "edge-1"} — StreamInfo.Status is DELETING, so the stream is "not in Active status"
4. Immediately POST /startEdgeConfigurationUpdate {"StreamName": "edge-1", "EdgeConfig": {"HubDeviceArn": "arn:aws:iot:us-east-1:000000000000:thing/hub", "RecorderConfig": {"MediaSourceConfig": {"MediaUriSecretArn": "arn:aws:secretsmanager:us-east-1:000000000000:secret:rtsp", "MediaUriType": "RTSP_URI"}}}} — observe HTTP 200 with SyncStatus SYNCING, although the operation declares ResourceInUseException for a stream that is not Active (and DeleteStream refuses that very state)
5. Wait out STREAM_DELETION_SPAN and POST /describeEdgeConfiguration {"StreamName": "edge-1"} — 404: the configuration the call reported as accepted was removed with the stream, so the 200 persisted nothing
