Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 273547f37c6706ea3c3e01cbe7b566b93949d081

# UpdateImageGenerationConfiguration stores a SamplingInterval below the documented 200 ms minimum and an unmodelled FormatConfig key, both unchecked

_Filed: 2026-12-06T20:26:21Z_
_Operation: UpdateImageGenerationConfiguration | Class: validation_

> _Note: this issue was identified against the code base at commit `273547f37c6706ea3c3e01cbe7b566b93949d081`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`UpdateImageGenerationConfiguration` stores the submitted `ImageGenerationConfiguration` verbatim (`stream.image_generation_configuration = input.image_generation_configuration;`) after only two gates — the stream's status and its data retention. Two constraints the model DOCUMENTS but does not express as a trait the boundary validator can enforce are therefore never checked anywhere, and the resulting record is persisted and echoed back by `DescribeImageGenerationConfiguration`:

1. `SamplingInterval` — the member doc states "The minimum value that can be provided is 200 ms", and the target shape `SamplingInterval` carries NO `@range` at all, so nothing in the request walk can refuse a smaller figure. `SamplingInterval: 0`, `1`, or a negative value is accepted with 200 and read back unchanged. The crate's own test suite names this bound in a comment ("the next row uses its documented minimum of 200 ms") while only ever exercising values at or above it, so no test states a reason for admitting a smaller one.

2. `FormatConfig` — its key targets the enum `FormatConfigKey`, whose only value is `JPEGQuality`, and a map's KEY is exactly what this crate states the request walk does NOT constrain (see the quoted comments in `create_stream.rs` and `tag_stream.rs`, which is why those two handlers enforce the `ResourceTags` key rule themselves through `crate::state::tag_map_key_violation`). This handler enforces nothing, so `"FormatConfig": {"NotAKey": "80"}` is stored and reported back. The admissible value list is already published in this crate as `FORMAT_CONFIG_KEY_VALUES` and is read by no handler. The documented value rule for the same map ("The `FormatConfig` value accepts ints from 1 to 100") is likewise unchecked — the modelled `@pattern` `^[a-zA-Z_0-9]+$` admits `"abc"` and `"9999"`.

The gap is the missing refusal (`InvalidArgumentException`, which this operation models and which the crate already answers for every other value it judges itself), not the response shape; it is distinct from the open issue about the JPEGQuality DEFAULT never being materialised.

## Evidence

Smithy — `smithy_query(query="doc", shape="ImageGenerationConfiguration", member="SamplingInterval")`:
> "The time interval in milliseconds (ms) at which the images need to be generated from the stream. **The minimum value that can be provided is 200 ms.** If the timestamp range is less than the sampling interval, the Image from the StartTimestamp will be returned if available."

and `smithy_query(query="shape", shape="SamplingInterval")` shows the target carries no constraint at all, so the boundary validator cannot refuse anything:
> `{"shape_id": "com.amazonaws.kinesisvideo#SamplingInterval", "type": "integer"}`

`smithy_query(query="shape", shape="FormatConfig")`:
> `{"type": "map", "length": {"min": 1, "max": 1}, "key": {"target": "FormatConfigKey", "type": "enum"}, "value": {"target": "FormatConfigValue", "length": {"min": 0, "max": 256}, "pattern": "^[a-zA-Z_0-9]+$"}}`
and `smithy_query(query="shape", shape="FormatConfigKey")`: `"values": ["JPEGQuality"]`; the member doc adds "The FormatConfig value accepts ints from 1 to 100."

The handler stores it unchecked — services/service-com-amazonaws-kinesisvideo-kinesisvideo-20170930/src/ops/update_image_generation_configuration.rs:213-217:
```
        // The request REPLACES whatever the stream carried, and a request carrying no
        // structure clears it: "If null, the configuration will be deleted from the
        // stream" (`ImageGenerationConfiguration` docs).
        let stream_name = stream.stream_name.clone();
        stream.image_generation_configuration = input.image_generation_configuration;
```
(the only gates above it are `if !stream.is_active()` at :184 and `if !stream.has_data_retention()` at :202 — no member of the structure is judged).

And the read echoes it — src/ops/describe_image_generation_configuration.rs:176-178:
```
        Ok(Report::of(DescribeImageGenerationConfigurationOutput {
            image_generation_configuration: stream.image_generation_configuration.clone(),
        }))
```

The crate's own statement that a map's KEY escapes the request walk, which is why its sibling handlers re-check such keys themselves — src/ops/create_stream.rs:208-216:
```
        // A create reaches the same `ResourceTags` map `TagStream` does, whose KEY the
        // request walk reads as a path segment rather than as a constrained value, so
        // the key shape's modelled bounds and character class are enforced here — ahead
        // of anything this operation asks about the store, the way the form of a request
        // is judged before its effect (see `crate::state::tag_map_key_violation`).
        if let Some(violation) = input.tags.iter().flatten().find_map(|(key, value)| {
            crate::state::tag_map_key_violation("tags", key)
```
and src/ops/tag_stream.rs:165-170: "Every key must be a `TagKey` and every value a `TagValue`. The request walk reads a map's KEY as a path segment rather than as a constrained value, so neither the key's modelled bounds nor its character class is checked ahead of this handler and both are enforced here, before anything is written".

The admissible key list exists in this crate and is read by nobody — src/ops/types/shared_types.rs:299:
```
pub const FORMAT_CONFIG_KEY_VALUES: &[&str] = &["JPEGQuality"];
```
(grep for `FORMAT_CONFIG_KEY_VALUES` across `src/` returns only this definition.)

Test coverage: the suite names the bound and only ever sends legal values — tests/all/stream_configuration.rs:737-740:
```
                // `SamplingInterval` is "the time interval in milliseconds (ms) at which
                // the images need to be generated"; the next row uses its documented
                // minimum of 200 ms.
                "SamplingInterval": 3000,
```
and :759 `"SamplingInterval": 200,`; every other occurrence (`:1494`, `:1507`, `:1524`, `:1965`, `:2375`, `:4191`, stream_data_retention.rs:896) is 200 or more, and `"FormatConfig"` appears only as `{ "JPEGQuality": "80" }` (`:742`, `:1496`). No test pins acceptance of a sub-200 interval or of an unmodelled FormatConfig key.

## Steps to Reproduce

1. POST /createStream with {"StreamName":"imgvalidate","DataRetentionInHours":24} and wait for the stream to report ACTIVE (DescribeStream).
2. POST /updateImageGenerationConfiguration with {"StreamName":"imgvalidate","ImageGenerationConfiguration":{"Status":"ENABLED","ImageSelectorType":"SERVER_TIMESTAMP","DestinationConfig":{"Uri":"s3://kvs-images/stream","DestinationRegion":"us-east-1"},"SamplingInterval":0,"Format":"JPEG"}}.
3. Observe HTTP 200 — the documented minimum ("The minimum value that can be provided is 200 ms") is not enforced by the model (SamplingInterval has no @range) nor by the handler.
4. POST /describeImageGenerationConfiguration with {"StreamName":"imgvalidate"} and observe the stored configuration reports "SamplingInterval": 0.
5. POST /updateImageGenerationConfiguration again with the same structure but "SamplingInterval":3000 and "FormatConfig":{"NotAKey":"abc"} — observe HTTP 200, and that /describeImageGenerationConfiguration reports the unmodelled key and non-integer value back, where the map's key is the enum FormatConfigKey (only "JPEGQuality") and its value "accepts ints from 1 to 100".
