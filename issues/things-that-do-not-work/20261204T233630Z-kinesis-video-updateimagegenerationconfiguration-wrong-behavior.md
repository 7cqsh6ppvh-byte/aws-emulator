Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: db93b6a3bf5fadfab168f9d7486158fcf7d6d1e6

# The documented JPEGQuality default is never materialised: a configuration written without FormatConfig reads back without one

_Filed: 2026-12-04T23:36:30Z_
_Operation: UpdateImageGenerationConfiguration | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `db93b6a3bf5fadfab168f9d7486158fcf7d6d1e6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`ImageGenerationConfiguration$FormatConfig` documents a default the service applies: "If no value is provided, the default value of the `JPEGQuality` key will be set to 80." `UpdateImageGenerationConfiguration` stores the submitted structure verbatim and applies no default, and `DescribeImageGenerationConfiguration` echoes the stored structure, so a configuration written with no `FormatConfig` reads back with no `FormatConfig` at all instead of `{"JPEGQuality": "80"}`.

This is the one documented default of this service's configuration surface the crate drops. The crate's established practice is the opposite: `src/state.rs` materialises every other documented default into the stored record so a read reports it — `SingleMasterConfiguration.MessageTtlSeconds` (60), `StreamStorageConfiguration.DefaultStorageTier` (HOT), the Kinesis Video-managed `KmsKeyId`, and `DataRetentionInHours` (0) — each with a comment saying the value is AWS's documented one and not chosen here.

## Evidence

Smithy, `smithy_query(query="shape", shape="ImageGenerationConfiguration")`, the `FormatConfig` member doc:
"The `FormatConfig` key is the `JPEGQuality`, which indicates the JPEG quality key to be used to generate the image. The `FormatConfig` value accepts ints from 1 to 100. ... **If no value is provided, the default value of the `JPEGQuality` key will be set to 80.**"
(`FormatConfig` is `map<FormatConfigKey, FormatConfigValue>`, `@length(min:1,max:1)`, key enum `["JPEGQuality"]`.)

The write stores the structure unchanged — no default applied:
- `src/ops/update_image_generation_configuration.rs:213-217`:
  `// The request REPLACES whatever the stream carried, and a request carrying no`
  `// structure clears it: "If null, the configuration will be deleted from the`
  `// stream" (ImageGenerationConfiguration docs).`
  `let stream_name = stream.stream_name.clone();`
  `stream.image_generation_configuration = input.image_generation_configuration;`
- the read echoes it: `src/ops/describe_image_generation_configuration.rs:176-178`: `Ok(Report::of(DescribeImageGenerationConfigurationOutput { image_generation_configuration: stream.image_generation_configuration.clone(), }))`

The crate's own rule for a documented default, stated twice in the same module:
- `src/state.rs:154-158`: "The `SingleMasterConfiguration.MessageTtlSeconds` a channel created without one carries: \"The default configuration for the channel message's time to live is 60 seconds (1 minute)\" ... A DOCUMENTED duration, so the value is AWS's and not chosen here. pub const DEFAULT_MESSAGE_TTL_SECONDS: i32 = 60;"
- `src/state.rs:62-66`: "The `DefaultStorageTier` a stream carries when the create call named no `StreamStorageConfiguration`: `HOT` ... pub const DEFAULT_STORAGE_TIER: &str = \"HOT\";" (applied in `Stream::to_stream_storage_configuration`, `src/state.rs:498-505`).

Test coverage: `tests/all/stream_configuration.rs:747-762` writes "a disabled image generation configuration with only required members" (no `FormatConfig`) and `:786-793` asserts only the generic echo rule — "expected {member} to read back as written" — so the pinned expectation rests on echoing, not on any stated reason for omitting this documented default; `:742` shows the suite already treats `{"JPEGQuality": "80"}` as the value a caller supplies explicitly.

## Steps to Reproduce

1. POST /createStream with {"StreamName":"imgdefault","DataRetentionInHours":24} and wait for ACTIVE.
2. POST /updateImageGenerationConfiguration with {"StreamName":"imgdefault","ImageGenerationConfiguration":{"Status":"ENABLED","ImageSelectorType":"SERVER_TIMESTAMP","DestinationConfig":{"Uri":"s3://kvs-images/stream","DestinationRegion":"us-east-1"},"SamplingInterval":3000,"Format":"JPEG"}} — note no FormatConfig is sent.
3. POST /describeImageGenerationConfiguration with {"StreamName":"imgdefault"}.
4. Observe the reported ImageGenerationConfiguration carries no FormatConfig, where the member's documentation says "the default value of the JPEGQuality key will be set to 80".
