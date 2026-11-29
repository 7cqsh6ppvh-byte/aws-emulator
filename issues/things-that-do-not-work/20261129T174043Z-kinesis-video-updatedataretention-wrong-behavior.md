Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 351d2c907a2c3341531f1f53ecd485ad66a3a01f

# UpdateDataRetention mutates a stream already marked DELETING, where DeleteStream refuses the same record

_Filed: 2026-11-29T17:40:43Z_
_Operation: UpdateDataRetention | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `351d2c907a2c3341531f1f53ecd485ad66a3a01f`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`UpdateDataRetention` applies no status gate: it resolves the record, checks `CurrentVersion`, then writes a new retention and mints a new `Version`. A stream that `DeleteStream` has already marked `DELETING` is still in `streams` until the clock settles its removal, so the retention change is accepted (200) and the record it mutated is removed moments later — and the new `Version` it minted invalidates the version the caller may hold for the delete. The sibling `DeleteStream` refuses exactly this record state with `ResourceInUseException` and the crate's shared `STREAM_NOT_ACTIVE_MESSAGE`, whose doc comment states the rule as "a stream that EXISTS but is not in ACTIVE status" and cites the `ResourceInUseException` documentation `UpdateDataRetention` also declares. One record state, two answers from two handlers of the same crate.

## Evidence

`DeleteStream` gates on the status, with the rule written out — `src/ops/delete_stream.rs:211`:
```
        if stream.status == crate::state::STATUS_DELETING {
            return Err(DeleteStreamErrorModeled::ResourceInUseException(
                ResourceInUseException {
                    message: Some(crate::state::STREAM_NOT_ACTIVE_MESSAGE.to_string()),
```
and the shared constant states whose case that is — `src/state.rs:264`:
```
/// How this service words a `ResourceInUseException` for a stream that EXISTS but is
/// not in `ACTIVE` status — the case the shape is documented for ("if the provided
/// input StreamARN or ChannelARN is not in Active status … The DescribeStream or
/// DescribeSignalingChannel API to determine the status of the resource")
```
`UpdateDataRetention` declares the same error (`src/ops/update_data_retention.rs:129` `ResourceInUseException(ResourceInUseException),`) and never consults `stream.status` — `src/ops/update_data_retention.rs:201`:
```
        let stream = store
            .resolve(input.stream_name.as_deref(), input.stream_arn.as_deref())
            .map_err(lookup_error)?;
        let stream_name = stream.stream_name.clone();
        let stored_version = stream.version.clone();
        let current = i64::from(stream.data_retention_in_hours);
```
and then writes — `src/ops/update_data_retention.rs:280`:
```
        stream.data_retention_in_hours = i32::try_from(updated).unwrap_or(i32::MAX);
        stream.version = version;
```
The record is still resolvable while `DELETING`: `src/state.rs:600` only removes it once `deletes_at` has fallen due.

Test coverage: `tests/all/stream_deletion_state.rs:320` pins the `DELETING` refusal for `/deleteStream` (`ResourceInUseException`, message `NOT_ACTIVE`); no test calls `/updateDataRetention` against a stream in `DELETING`.

## Steps to Reproduce

1. POST /createStream with {"StreamName":"doomed","DataRetentionInHours":24}; wait for ACTIVE
2. POST /describeStream with {"StreamName":"doomed"} and keep StreamARN + Version
3. POST /deleteStream with {"StreamARN":<arn>} -> 200; DescribeStream now reports Status DELETING
4. POST /deleteStream again with {"StreamARN":<arn>} -> 400 ResourceInUseException "The requested stream is not active."
5. POST /updateDataRetention with {"StreamARN":<arn>,"CurrentVersion":<version>,"Operation":"INCREASE_DATA_RETENTION","DataRetentionChangeInHours":1} -> 200, and DescribeStream shows the new retention and a NEW Version on the record that is on its way out (expected: the same ResourceInUseException the delete gives)
