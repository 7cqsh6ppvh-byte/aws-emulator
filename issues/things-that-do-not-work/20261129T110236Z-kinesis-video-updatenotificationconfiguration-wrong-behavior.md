Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: 675b59692446da2e6263c7d04dbaba6986509e4a

# Configuration mutations leave the record's Version untouched, although the state module says the token is "re-minted on every mutation of the record"

_Filed: 2026-11-29T11:02:36Z_
_Operation: UpdateNotificationConfiguration | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `675b59692446da2e6263c7d04dbaba6986509e4a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state` documents a stream's (and a channel's) `version` field as an opaque token "re-minted on every mutation of the record", and that token is what every `CurrentVersion`-guarded operation compares against. Four handlers in this crate mutate a stored record and do NOT re-mint it:

* `UpdateNotificationConfiguration` writes `stream.notification_configuration` and returns (no `mint_version` call anywhere in the file);
* `UpdateImageGenerationConfiguration` writes `stream.image_generation_configuration` the same way;
* `StartEdgeConfigurationUpdate` writes `stream.edge`;
* `UpdateMediaStorageConfiguration` writes `channel.media_storage_status` and `channel.media_storage_stream_arn`.

The crate's other mutations do re-mint (`UpdateDataRetention`, `UpdateSignalingChannel`), and where the crate deliberately does NOT re-mint it says so in the handler: `TagStream` carries an explicit comment stating why tagging leaves the version alone. These four carry no such statement, so the stated rule is simply broken.

The consequence is observable and is exactly what the token exists to prevent: a caller reads `Version` with `DescribeStream`, a second caller rewrites the stream's notification (or image-generation, or edge) configuration, and the first caller's `UpdateDataRetention`/`DeleteStream` with the version it read is still accepted — the optimistic-concurrency guard reports no conflict although the record changed under it. `grep mint_version` over `src/` shows the whole set of call sites, so the omission is not hidden in a helper.

## Evidence

The stated rule — services/service-com-amazonaws-kinesisvideo-kinesisvideo-20170930/src/state.rs:328-329:
```
    /// Opaque alphanumeric token, re-minted on every mutation of the record.
    pub version: String,
```
and the identical sentence for the channel record at src/state.rs:503-504:
```
    /// Opaque alphanumeric token, re-minted on every mutation of the record.
    pub version: String,
```

The mutation that skips it — src/ops/update_notification_configuration.rs:177-182:
```
        // The request REPLACES whatever the stream carried, and a request carrying no
        // structure clears it: "If the structure is null, the configuration will be
        // deleted from the stream" (`NotificationConfiguration` on this input).
        stream.notification_configuration = input.notification_configuration;

        Ok(UpdateNotificationConfigurationOutput {})
```
The same shape of write in the three siblings: src/ops/update_image_generation_configuration.rs:181 (`stream.image_generation_configuration = input.image_generation_configuration;`), src/ops/start_edge_configuration_update.rs:256 (`stream.edge = Some(edge.clone());`), src/ops/update_media_storage_configuration.rs:297-298 (`channel.media_storage_status = input.media_storage_configuration.status; channel.media_storage_stream_arn = mapped_stream_arn;`).

The whole set of mint sites in the crate (grep for `mint_version` in `src/`): create_stream.rs:239, create_signaling_channel.rs:245, update_signaling_channel.rs:216, update_data_retention.rs:276 — no configuration update among them.

The sibling that applies the rule, with its reason — src/ops/update_data_retention.rs:269-281:
```
        // One mutation of the ONE stored record: the new retention, and a fresh
        // version, because "when you update a stream, Kinesis Video Streams assigns a
        // new version number" — so the next caller's `CurrentVersion` is this one.
...
        let version = store.mint_version();
...
        stream.version = version;
```

Where the crate deliberately does NOT re-mint, it states it — src/ops/tag_stream.rs:217-221:
```
        // `Version` is the stream's optimistic-concurrency token for the metadata
        // `UpdateStream`/`UpdateDataRetention` exchange, which is what the model ties
        // it to (`CurrentVersion`); tags are not part of that metadata, so tagging
        // leaves the version alone.
```

Test coverage: tests/all/version_token_read_paths.rs:237-261 pins "a mutation must re-mint the token" for `UpdateDataRetention` (`assert_ne!(reminted, described, "case {case:?}: a mutation must re-mint the token, still {reminted:?}")`), and tests/all/version_token_read_paths.rs:273-291 the same for `UpdateSignalingChannel`. No test pins today's behaviour for the configuration updates, so nothing fixes the omission in place.

## Steps to Reproduce

1. POST /createStream {"StreamName": "ver-1", "DataRetentionInHours": 1} and wait out state::STREAM_ACTIVATION_SPAN
2. POST /describeStream {"StreamName": "ver-1"} and keep StreamInfo.Version as V1
3. POST /updateNotificationConfiguration {"StreamName": "ver-1", "NotificationConfiguration": {"Status": "ENABLED", "DestinationConfig": {"Uri": "arn:aws:sns:us-east-1:000000000000:topic"}}} — 200, and the stored record now carries a configuration it did not before
4. POST /describeStream again — StreamInfo.Version is still V1, although the record was mutated, contradicting state.rs:328 ("re-minted on every mutation of the record")
5. POST /updateDataRetention {"StreamName": "ver-1", "CurrentVersion": "<V1>", "Operation": "INCREASE_DATA_RETENTION", "DataRetentionChangeInHours": 1} — accepted on a version read before the record changed, so the concurrency guard reports no conflict
6. Repeat with /updateImageGenerationConfiguration, /startEdgeConfigurationUpdate (stream record) and /updateMediaStorageConfiguration followed by /describeSignalingChannel (channel record) for the same result
