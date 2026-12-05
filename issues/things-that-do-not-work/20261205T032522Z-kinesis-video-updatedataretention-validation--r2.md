Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 9ed21e7b61f0e4962526abc6d64886d5f96dbfda

# UpdateDataRetention takes a stream's retention back to zero with no regard for the retention-dependent state the crate refuses to create at zero

_Filed: 2026-12-05T03:25:22Z_
_Operation: UpdateDataRetention | Class: validation_

> _Note: this issue was identified against the code base at commit `9ed21e7b61f0e4962526abc6d64886d5f96dbfda`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`UpdateDataRetention` applies three gates — the status gate, the `CurrentVersion` gate and the published 0..87600 bound — and then writes the new retention. It never consults what the stream already carries, so a `DECREASE_DATA_RETENTION` whose result is 0 is served with 200 and leaves the store in exactly the state three sibling handlers of this crate refuse to create:

1. A signaling channel whose media-storage configuration is `ENABLED` on that stream keeps pointing at it. `UpdateMediaStorageConfiguration` refuses to ESTABLISH that mapping on a stream retaining nothing with `NoDataRetentionException`, quoting the member doc in its own comment; after this decrease the same pair exists with retention 0. The mapping is not inert state: `crate::state::media_storage_stream_of` documents itself as "the READ seam a plane that RECORDS a channel's media into its stream resolves the mapping through", so the WebRTC ingestion path is handed a stream that persists no fragment.
2. A `NotificationConfiguration`, an `ImageGenerationConfiguration` and an edge configuration stay stored and are reported back by their `Describe*` readers, although `UpdateNotificationConfiguration`, `UpdateImageGenerationConfiguration` and `StartEdgeConfigurationUpdate` all refuse to write one at zero retention with `NoDataRetentionException`.

The crate states the rule once, on the record itself (`Stream::has_data_retention`): "A stream whose retention is zero stores no fragment, so an operation that configures work over the stream's PERSISTED media … has nothing to operate on and is refused with that error." Every path that CREATES such state reads that helper; the one path that can destroy its precondition reads neither it nor `mapped_resources`, the helper `UpdateMediaStorageConfiguration` already uses to find the stream side of a mapping. `UpdateDataRetention` declares `ResourceInUseException`, whose documented condition is exactly the CLOUD_STORAGE_MODE mapping and the resource state ("When the input StreamARN or ChannelARN in CLOUD_STORAGE_MODE is already mapped to a different Kinesis Video Stream resource, or if the provided input StreamARN or ChannelARN is not in Active status"), so the operation has a modelled channel for the refusal its siblings use.

## Evidence

The sibling WRITE refuses the state, quoting the doc sentence — `src/ops/update_media_storage_configuration.rs:249`:
```
            // "In order for WebRTC Ingestion to work, the stream must have data
            // retention enabled" — a stream that persists nothing cannot store a
            // channel's media, which is the case `NoDataRetentionException` is modeled
            // for.
            if !stream.has_data_retention() {
                return Err(
                    UpdateMediaStorageConfigurationErrorModeled::NoDataRetentionException(
```
The rule, stated once on the record — `src/state.rs:463`:
```
    /// A stream whose retention is zero stores no fragment, so an operation that
    /// configures work over the stream's PERSISTED media — the ones whose model declares
    /// `NoDataRetentionException` — has nothing to operate on and is refused with that
    /// error ("The Stream data retention in hours is equal to zero")
    pub fn has_data_retention(&self) -> bool {
        self.data_retention_in_hours > 0
```
The mapping this leaves behind is a live read seam — `src/state.rs:957`:
```
/// The Kinesis video stream a signaling channel's media-storage configuration points at
/// while that configuration is `ENABLED` — the READ seam a plane that RECORDS a channel's
/// media into its stream resolves the mapping through.
```
And the handler that can zero the retention consults neither the helper nor the mapping — `src/ops/update_data_retention.rs:298`:
```
        let version = store.mint_version();
        let Some(stream) = store.streams.get_mut(&stream_name) else {
            return Err(lookup_error(crate::state::LookupError::NotFound));
        };
        stream.data_retention_in_hours = i32::try_from(updated).unwrap_or(i32::MAX);
        stream.version = version;
```
Its only gates are `src/ops/update_data_retention.rs:221` (`if !stream.is_active()`), `:233` (`if input.current_version != stored_version`) and `:266`/`:278` (the 0..87600 bound) — `has_data_retention`, `mapped_resources` and the stored configurations are never read. The same `NoDataRetentionException` gate the other three writers apply: `src/ops/update_notification_configuration.rs:204`, `src/ops/update_image_generation_configuration.rs:202`, `src/ops/start_edge_configuration_update.rs:241`.

Test coverage: `tests/all/stream_configuration.rs:931` pins the enable-time refusal ("In order for WebRTC Ingestion to work, the stream must have data retention enabled." -> 400 `NoDataRetentionException`), and `tests/all/stream_configuration.rs:2400`+ pins that every retention-gated write is refused on a zero-retention stream. The suite exercises the gate in ONE direction only — `tests/all/stream_configuration.rs:2513`: "The gate reads the stream's STORED retention, so taking the stream off zero is what makes the very same requests served." No test moves a stream BACK to zero, and no test decreases the retention of a stream a channel's `ENABLED` configuration points at.

## Steps to Reproduce

1. POST /createStream with {"StreamName":"ingest-stream","DataRetentionInHours":1}; wait for Status ACTIVE
2. POST /createSignalingChannel with {"ChannelName":"ingest-channel"}; wait for ACTIVE and keep ChannelARN
3. POST /updateMediaStorageConfiguration with {"ChannelARN":<channel>,"MediaStorageConfiguration":{"Status":"ENABLED","StreamARN":<stream>}} -> 200
4. POST /describeMappedResourceConfiguration with {"StreamName":"ingest-stream"} -> the channel is listed; /describeMediaStorageConfiguration reports Status ENABLED with the StreamARN
5. POST /describeStream with {"StreamName":"ingest-stream"} and keep Version
6. POST /updateDataRetention with {"StreamName":"ingest-stream","CurrentVersion":<version>,"Operation":"DECREASE_DATA_RETENTION","DataRetentionChangeInHours":1} -> 200, DescribeStream now reports DataRetentionInHours 0
7. POST /describeMappedResourceConfiguration with {"StreamName":"ingest-stream"} -> the ENABLED mapping is still there, on a stream that retains nothing; re-stating the SAME mapping with /updateMediaStorageConfiguration is now refused 400 NoDataRetentionException, so the store holds a pairing the service will not accept as input
8. Repeat with a notification or image-generation configuration in step 3/4: after the decrease, /describeNotificationConfiguration still reports the configuration while /updateNotificationConfiguration of the same body answers 400 NoDataRetentionException
