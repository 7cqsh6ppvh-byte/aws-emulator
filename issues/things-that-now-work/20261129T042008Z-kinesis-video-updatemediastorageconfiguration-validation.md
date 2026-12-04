Issue-Severity: LOW
Issue-Gap-Class: validation
Issue-Commit: 298a405c7667b671a63661620a6cbbe65af99521

# The channel-must-be-ACTIVE gate is applied only when ENABLING media storage, although the same handler's comment states it for the ChannelARN too

_Filed: 2026-11-29T04:20:08Z_
_Operation: UpdateMediaStorageConfiguration | Class: validation_

> _Note: this issue was identified against the code base at commit `298a405c7667b671a63661620a6cbbe65af99521`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`UpdateMediaStorageConfiguration` resolves the channel, reads its status into `channel_status`, and then checks that status ONLY inside the `if enabling` branch. A request whose `MediaStorageConfiguration.Status` is `DISABLED` never consults the channel's status at all: it falls through the `else { None }` arm and writes `media_storage_status`/`media_storage_stream_arn` on a channel the store still holds in `CREATING` (a channel created within `state::CHANNEL_ACTIVATION_SPAN`) or in `UPDATING` (a channel just mutated by `UpdateSignalingChannel`, which sets `STATUS_UPDATING` and a fresh `activates_at`).

The handler's own comment above the gate quotes the model sentence it is implementing, and that sentence names the ChannelARN — not just the StreamARN — as a reason for `ResourceInUseException`. So the same handler refuses an ENABLE on a non-ACTIVE channel and accepts a DISABLE on the very same channel in the very same state; the one rule it quotes is applied on one of its two paths.

This is distinct from the already-filed `UpdateMediaStorageConfiguration` error-response issue (re-pointing an already-mapped channel silently dropping the old mapping), which is about the mapping check on the ENABLE path.

## Evidence

Model sentence the handler quotes, naming the ChannelARN — `src/ops/update_media_storage_configuration.rs:243-251`:
```
            // Either resource must be ACTIVE, and the stream must not already hold
            // another channel's media: both are the cases `ResourceInUseException` is
            // modeled for ("already mapped to a different Kinesis Video Stream
            // resource, or if the provided input StreamARN or ChannelARN is not in
            // Active status"), and both carry that class's one fixed sentence — which
            // names neither resource, so this refusal discloses nothing of the store.
            if stream.status != crate::state::STATUS_ACTIVE
                || channel_status != crate::state::STATUS_ACTIVE
            {
```
The gate sits inside the enabling branch opened at `src/ops/update_media_storage_configuration.rs:199`:
```
        let mapped_stream_arn = if enabling {
```
and the disabling path skips straight to the write — `src/ops/update_media_storage_configuration.rs:283-298`:
```
        } else {
            None
        };

        let Some(channel) = store.signaling_channels.get_mut(&channel_name) else {
            ...
        };
        channel.media_storage_status = input.media_storage_configuration.status;
        channel.media_storage_stream_arn = mapped_stream_arn;
```
A non-ACTIVE channel is reachable for both forms: `src/ops/create_signaling_channel.rs:257` sets `status: crate::state::STATUS_CREATING.to_string()` with `activates_at: Some(... + crate::state::CHANNEL_ACTIVATION_SPAN)`, and `src/ops/update_signaling_channel.rs:231-233` sets `channel.status = crate::state::STATUS_UPDATING.to_string();` with a fresh `activates_at`. `src/state.rs:173-182` documents that span as "deliberately non-zero, so a caller that describes the channel immediately still observes the transient status".

Test coverage: `tests/all/stream_configuration.rs` pins the enabling refusals (the zero-retention `NoDataRetentionException` case at lines 832-847 and the media-storage path generally); no test exercises a DISABLE against a channel in `CREATING`/`UPDATING`, so no test pins today's acceptance.

## Steps to Reproduce

1. POST /createSignalingChannel with {"ChannelName": "ch-1"} and keep the returned ChannelARN
2. Immediately (inside state::CHANNEL_ACTIVATION_SPAN, 500 ms) POST /updateMediaStorageConfiguration with {"ChannelARN": "<arn>", "MediaStorageConfiguration": {"Status": "ENABLED", "StreamARN": "<arn of an ACTIVE stream with retention>"}} — observe 400 ResourceInUseException, because the channel is still CREATING
3. Immediately POST /updateMediaStorageConfiguration with {"ChannelARN": "<arn>", "MediaStorageConfiguration": {"Status": "DISABLED"}} — observe HTTP 200: the same non-ACTIVE channel is written, although the comment above the gate states the rule for "the provided input StreamARN or ChannelARN is not in Active status"
