Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: bb47613690733c15f9c9f24e2de1e22270029b18

# UpdateSignalingChannel never raises its modeled ResourceInUseException: a channel still CREATING (or already UPDATING) is mutated, and its transient status is overwritten

_Filed: 2026-11-29T09:57:28Z_
_Operation: UpdateSignalingChannel | Class: validation_

> _Note: this issue was identified against the code base at commit `bb47613690733c15f9c9f24e2de1e22270029b18`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`UpdateSignalingChannel` resolves the channel, checks `CurrentVersion`, then writes `message_ttl_seconds`, re-mints the `Version`, sets the record to `STATUS_UPDATING` and pushes a fresh `activates_at` — without ever reading the channel's current status. `ResourceInUseException` is declared for this operation and the handler never constructs it (the variant is dead), although the status the shape's own documented trigger names is reachable state in this very crate: `CreateSignalingChannel` leaves a channel in `CREATING` for `CHANNEL_ACTIVATION_SPAN`, and `UpdateSignalingChannel` itself leaves it in `UPDATING` for the same span.

The crate's sibling mutation of the SAME record, `UpdateMediaStorageConfiguration`, implements exactly that gate: it refuses when `channel_status != STATUS_ACTIVE` with `ResourceInUseException`, quoting the model sentence ("or if the provided input StreamARN or ChannelARN is not in Active status") in the comment above it. So one mutation of a signaling channel applies the rule the crate states and the other skips it.

Two observable consequences: (1) an update sent inside the creation window is answered 200, so the asynchronous create's own status is discarded — the record goes `CREATING` -> `UPDATING` and its activation instant is pushed out, i.e. the update overwrites state the create had not finished publishing; (2) two updates in quick succession both succeed, so the "wait for the asynchronous update to complete" contract the operation doc describes ("This is an asynchronous operation and takes time to complete") is never enforced the way `StartEdgeConfigurationUpdate` enforces its own non-terminal state (it refuses a second submission while `SYNCING` with `ResourceInUseException`).

Fix constraint: the gate must sit AFTER the `CurrentVersion` comparison. `tests/all/signaling_channel_lifecycle.rs:1891-1925` creates a channel and immediately (inside the activation span) sends an UpdateSignalingChannel with a stale version, expecting 400 `VersionMismatchException`; putting a status check ahead of the version guard would change that answer.

## Evidence

The handler: no read of `channel.status` anywhere, and the write happens unconditionally — services/service-com-amazonaws-kinesisvideo-kinesisvideo-20170930/src/ops/update_signaling_channel.rs:182-233:
```
        let channel = store
            .resolve_channel(None, Some(input.channel_arn.as_str()))
            .map_err(|_| { ... ResourceNotFoundException ... })?;

        // The optimistic-concurrency check: `CurrentVersion` is REQUIRED here, and one
        // that is not the stored version means the caller is acting on a stale read, so
        // the record is left exactly as it was.
        if input.current_version != channel.version { ... VersionMismatchException ... }
...
        if let Some(message_ttl_seconds) = message_ttl_seconds {
            channel.message_ttl_seconds = message_ttl_seconds;
        }
        channel.version = version;
        channel.status = crate::state::STATUS_UPDATING.to_string();
        channel.activates_at =
            Some(::std::time::Instant::now() + crate::state::CHANNEL_ACTIVATION_SPAN);
```
(`ResourceInUseException` is declared for the operation at src/ops/update_signaling_channel.rs:108 and is never constructed in the file.)

The documented trigger, quoted in this operation's own header — src/ops/update_signaling_channel.rs:76-82:
```
//! * `ResourceInUseException` (HTTP 400) — When the input StreamARN or ChannelARN in
//!   CLOUD_STORAGE_MODE is already mapped to a different Kinesis Video Stream resource, or if
//!   the provided input StreamARN or ChannelARN is not in Active status, try one of the
//!   following : ... The DescribeStream or
//!   DescribeSignalingChannel API to determine the status of the resource.
```

The sibling that applies the gate on the same record — src/ops/update_media_storage_configuration.rs:243-262:
```
            // Either resource must be ACTIVE, and the stream must not already hold
            // another channel's media: both are the cases `ResourceInUseException` is
            // modeled for ("already mapped to a different Kinesis Video Stream
            // resource, or if the provided input StreamARN or ChannelARN is not in
            // Active status") ...
            if stream.status != crate::state::STATUS_ACTIVE
                || channel_status != crate::state::STATUS_ACTIVE
            {
                return Err(
                    UpdateMediaStorageConfigurationErrorModeled::ResourceInUseException(
```

The non-ACTIVE states are reachable and deliberately observable — src/state.rs:173-182:
```
/// How long a freshly created signaling channel reports `CREATING`, and a just-updated
/// one `UPDATING`, before the clock owes it `ACTIVE`.
/// ... so this span is CHOSEN — deliberately non-zero, so a caller that
/// describes the channel immediately still observes the transient status.
```
and are written by src/ops/create_signaling_channel.rs:257 (`status: crate::state::STATUS_CREATING.to_string()`) and src/ops/update_signaling_channel.rs:231 (`channel.status = crate::state::STATUS_UPDATING.to_string();`).

For contrast, the crate DOES refuse a second submission against a non-terminal state elsewhere — src/ops/start_edge_configuration_update.rs:215-236 refuses while the edge configuration is `SYNCING` with `ResourceInUseException`.

Test coverage: `tests/all/signaling_channel_lifecycle.rs:1556-1657` (`an_update_honours_the_version_guard_and_stores_the_new_configuration`) calls `wait_for_activation()` before the first update and again after every accepted one, and `tests/all/version_token_read_paths.rs:325-354` and `tests/all/stream_record_state_model.rs:350-417` also wait for ACTIVE before updating — so no test pins today's acceptance of an update against a non-ACTIVE channel. The one test that updates inside the creation window (`tests/all/signaling_channel_lifecycle.rs:1891-1925`) sends a STALE version and expects `VersionMismatchException`, which is why the new gate belongs after the version comparison.

## Steps to Reproduce

1. POST /createSignalingChannel {"ChannelName": "ch-1"} and keep the returned ChannelARN
2. POST /describeSignalingChannel {"ChannelName": "ch-1"} inside state::CHANNEL_ACTIVATION_SPAN (500 ms) — ChannelStatus is CREATING; keep the reported Version
3. Immediately POST /updateSignalingChannel {"ChannelARN": "<arn>", "CurrentVersion": "<version>", "SingleMasterConfiguration": {"MessageTtlSeconds": 30}} — observe HTTP 200 on a channel the store holds in CREATING, although the operation declares ResourceInUseException for a ChannelARN "not in Active status"
4. POST /describeSignalingChannel again — ChannelStatus is now UPDATING: the create's own transient status and its activation instant were overwritten by the accepted update
5. Immediately POST /updateSignalingChannel again with the new Version — observe a second HTTP 200 while the first asynchronous update is still outstanding
