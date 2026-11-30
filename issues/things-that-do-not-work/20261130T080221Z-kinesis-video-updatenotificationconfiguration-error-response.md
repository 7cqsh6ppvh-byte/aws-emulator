Issue-Severity: MEDIUM
Issue-Gap-Class: error-response
Issue-Commit: a0d4f0f1d4599d430228adb06248a45e4285f3a4

# UpdateNotificationConfiguration never raises its modeled ResourceInUseException: a stream that is not ACTIVE is mutated and the write is then lost with the record

_Filed: 2026-11-30T08:02:21Z_
_Operation: UpdateNotificationConfiguration | Class: error-response_

> _Note: this issue was identified against the code base at commit `a0d4f0f1d4599d430228adb06248a45e4285f3a4`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`UpdateNotificationConfiguration` declares `ResourceInUseException` (HTTP 400), whose model documentation names exactly one of the conditions it is for: the addressed stream "is not in Active status". The handler never reads the stored record's `status` at all — it resolves the stream and writes the configuration straight away — so a stream that `CreateStream` has left in `CREATING`, and (worse) a stream that `DeleteStream` has already marked `DELETING`, is mutated and answered 200. The record whose removal the clock already owes is then dropped by `settle_clock`, so the caller is told its notification configuration was stored while the configuration (and the stream) disappear a moment later.

This is not a rule the crate never attempts: `crate::state` carries a constant minted for this exact failure — `STREAM_NOT_ACTIVE_MESSAGE`, documented as "How this service words a `ResourceInUseException` for a stream that EXISTS but is not in ACTIVE status — the case the shape is documented for" — and `DeleteStream` applies that gate with it. `UpdateNotificationConfiguration` constructs `ResourceInUseException` nowhere, although its generated error enum carries the variant (grep for `ResourceInUseException` in the file returns only the doc header and the enum variant).

## Evidence

Model text for the error this operation declares — `smithy_query(query="doc", shape="ResourceInUseException")`:
> "When the input StreamARN or ChannelARN in CLOUD_STORAGE_MODE is already mapped to a different Kinesis Video Stream resource, or if the provided input StreamARN or ChannelARN is not in Active status, try one of the following : ... The DescribeStream or DescribeSignalingChannel API to determine the status of the resource."

The operation declares it — OPERATIONS.md:231:
```
- **Errors:** `AccessDeniedException (HTTP 401)`, `ClientLimitExceededException (HTTP 400)`, `InvalidArgumentException (HTTP 400)`, `NoDataRetentionException (HTTP 400)`, `ResourceInUseException (HTTP 400)`, `ResourceNotFoundException (HTTP 404)`
```
and the handler's own header repeats the trigger — src/ops/update_notification_configuration.rs:70-76:
```
//! * `ResourceInUseException` (HTTP 400) — When the input StreamARN or ChannelARN in
...
//!   the provided input StreamARN or ChannelARN is not in Active status, try one of the
```
with the variant present but never constructed — src/ops/update_notification_configuration.rs:101:
```
    ResourceInUseException(ResourceInUseException),
```

The handler writes with no status gate — src/ops/update_notification_configuration.rs:173-182:
```
        let stream = store
            .resolve_mut(input.stream_name.as_deref(), input.stream_arn.as_deref())
            .map_err(lookup_error)?;

        // The request REPLACES whatever the stream carried, and a request carrying no
        // structure clears it: "If the structure is null, the configuration will be
        // deleted from the stream" (`NotificationConfiguration` on this input).
        stream.notification_configuration = input.notification_configuration;
```
(`grep -n 'ResourceInUseException|STATUS_|status' src/ops/update_notification_configuration.rs` returns only lines 70, 72, 76 and 101 — no read of `stream.status`.)

The crate's own constant for this refusal — src/state.rs:264-270:
```
/// How this service words a `ResourceInUseException` for a stream that EXISTS but is
/// not in `ACTIVE` status — the case the shape is documented for ("if the provided
/// input StreamARN or ChannelARN is not in Active status … The DescribeStream or
/// DescribeSignalingChannel API to determine the status of the resource"), as against
/// the absent stream [`STREAM_NOT_FOUND_MESSAGE`] reports. Fixed text: the condition
/// is the stream's status, so no request value belongs in it.
pub const STREAM_NOT_ACTIVE_MESSAGE: &str = "The requested stream is not active.";
```
and the sibling that applies it — src/ops/delete_stream.rs:211-218:
```
        if stream.status == crate::state::STATUS_DELETING {
            return Err(DeleteStreamErrorModeled::ResourceInUseException(
                ResourceInUseException {
                    message: Some(crate::state::STREAM_NOT_ACTIVE_MESSAGE.to_string()),
                },
            )
            .into());
        }
```
`grep -rn 'STREAM_NOT_ACTIVE_MESSAGE' src/` shows exactly two sites: the constant (state.rs:270) and delete_stream.rs:214 — so no configuration mutation consults the status.

The lost write is reachable because the deletion mark keeps the record readable for a window — src/state.rs:147-156 (`STREAM_DELETION_SPAN`, 3 s) and src/state.rs:594-612 (`settle_clock` removes the record when `deletes_at` falls due).

Test coverage: tests/all/stream_deletion_state.rs:203-212 pins that a SECOND `DeleteStream` against a `DELETING` stream is refused 400 `ResourceInUseException` with "The requested stream is not active."; no test in tests/ calls `/updateNotificationConfiguration` against a `CREATING` or `DELETING` stream, so nothing pins today's acceptance.

## Steps to Reproduce

1. POST /createStream {"StreamName": "notify-1", "DataRetentionInHours": 1} and wait out state::STREAM_ACTIVATION_SPAN so the stream is ACTIVE
2. POST /describeStream {"StreamName": "notify-1"} and keep StreamInfo.Version
3. POST /deleteStream {"StreamARN": "<the ARN>", "CurrentVersion": "<that Version>"} — 200; the record stays readable with Status DELETING for state::STREAM_DELETION_SPAN (3 s)
4. Immediately POST /updateNotificationConfiguration {"StreamName": "notify-1", "NotificationConfiguration": {"Status": "ENABLED", "DestinationConfig": {"Uri": "arn:aws:sns:us-east-1:000000000000:topic"}}} — answers HTTP 200 and writes the configuration onto a stream that is not in Active status, although the operation declares ResourceInUseException for exactly that condition and DeleteStream refuses the same record with it
5. POST /describeNotificationConfiguration {"StreamName": "notify-1"} within the window — reports the configuration that was just accepted
6. Wait out state::STREAM_DELETION_SPAN and repeat step 5 — 404 ResourceNotFoundException: the accepted write is gone, so the 200 reported success for a mutation the service never kept
7. Same with a freshly created stream before STREAM_ACTIVATION_SPAN elapses (Status CREATING): the update is accepted instead of refused as in use
