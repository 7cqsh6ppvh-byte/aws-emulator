Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: acf5d0e1e206c59f6f96a4de047371a1ef0e957a

# ForceEndpointErrorConfiguration is accepted on an endpoint of a NON_EPOCH_LOCKED channel, the one combination the model names NON_EPOCH_LOCKED_WITH_FORCE_ENDPOINT_ERROR_CONFIGURATION

_Filed: 2026-12-03T07:43:17Z_
_Operation: UpdateOriginEndpoint | Class: validation_

> _Note: this issue was identified against the code base at commit `acf5d0e1e206c59f6f96a4de047371a1ef0e957a`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

An origin endpoint's `ForceEndpointErrorConfiguration` is the endpoint's FAILOVER settings, and the model documents that a channel whose `OutputLockingMode` is `NON_EPOCH_LOCKED` does not support failover; `ValidationExceptionType` declares exactly one value for that combination, `NON_EPOCH_LOCKED_WITH_FORCE_ENDPOINT_ERROR_CONFIGURATION`.

Neither endpoint writer judges the member against the parent channel's output locking mode. The crate restricts `forceEndpointErrorConfiguration` only by the parent channel's `InputType` (`ONLY_CMAF_INPUT_TYPE_ALLOW_FORCE_ENDPOINT_ERROR_CONFIGURATION`), so an endpoint created or updated under a CMAF channel whose `OutputLockingMode` is `NON_EPOCH_LOCKED` — a channel the create accepts and materialises — stores and reports failover conditions the service could never honour.

This is the SECOND restriction the model states by output locking mode, and the crate already implements the first one in exactly this place: `UpdateOriginEndpoint` clones `channel.output_locking_mode` and feeds it to `crate::state::output_timestamp_mode_violation` (the `ONLY_NON_EPOCH_LOCKED_ALLOW_OUTPUT_TIMESTAMP_MODE` rule) a few lines before it assigns the failover block without consulting the same value it is holding. `CreateOriginEndpoint` has the same value in hand (`channel.output_locking_mode`, passed to the same rule) and the same gap, so the refusal belongs in the shared reading both writers call.

This is a different gap from the already-filed CreateOriginEndpoint validation issue (which is about `FilterConfiguration.Multiview`, `Layout`/`Sources` resolution and `TimeDelaySeconds`) and from the fixed UpdateOriginEndpoint validation issue (the harvest-job/manifest cross-reference).

## Evidence

MODEL — `smithy_query(query="shape", shape="ValidationExceptionType")` declares, beside the input-type values the crate already enforces:
  "ONLY_CMAF_INPUT_TYPE_ALLOW_FORCE_ENDPOINT_ERROR_CONFIGURATION", "NON_EPOCH_LOCKED_WITH_FORCE_ENDPOINT_ERROR_CONFIGURATION", "ONLY_NON_EPOCH_LOCKED_ALLOW_OUTPUT_TIMESTAMP_MODE"

MODEL — `smithy_query(query="doc", shape="CreateChannelRequest", member="OutputLockingMode")`:
  "NON_EPOCH_LOCKED - The channel uses non-epoch-locked behavior with duration-based segment combining and monotonically increasing sequence numbers starting from 0. This mode does not support cross-region synchronization or failover."

MODEL — `smithy_query(query="shape", shape="ForceEndpointErrorConfiguration")`:
  "doc": "<p>The failover settings for the endpoint.</p>"
and `CreateOriginEndpointRequest$ForceEndpointErrorConfiguration` / `UpdateOriginEndpointRequest$ForceEndpointErrorConfiguration`: "The failover settings for the endpoint."

REPO — the update holds the channel's output locking mode and uses it for the OTHER output-locking-mode rule, `src/ops/update_origin_endpoint.rs:480`:
```
        let channel_output_locking_mode = channel.output_locking_mode.clone();
```
`src/ops/update_origin_endpoint.rs:559-563`:
```
        if let Some(rejection) = crate::state::output_timestamp_mode_violation(
            input.segment.as_ref(),
            channel_output_locking_mode.as_deref(),
        ) {
```
but the failover block is judged only against the INPUT TYPE, `src/ops/update_origin_endpoint.rs:528-546`:
```
        if let Some(rejection) = crate::state::origin_endpoint_input_type_violation(
            crate::state::SubmittedOriginEndpointMembers {
                stream_name_output_mode: input.stream_name_output_mode.is_some(),
                force_endpoint_error_configuration: input
                    .force_endpoint_error_configuration
                    .is_some(),
                ...
            },
            &input_type,
        ) {
```
and then stored unconditionally, `src/ops/update_origin_endpoint.rs:671`:
```
        endpoint.force_endpoint_error_configuration = input.force_endpoint_error_configuration;
```
The shared rule row that is the ONLY restriction applied to the member, `src/state.rs:3403-3409`:
```
    OriginEndpointInputTypeRule {
        member: "forceEndpointErrorConfiguration",
        allowed: &["CMAF"],
        exception_type: "ONLY_CMAF_INPUT_TYPE_ALLOW_FORCE_ENDPOINT_ERROR_CONFIGURATION",
        label: "ForceEndpointErrorConfiguration",
        present: |submitted| submitted.force_endpoint_error_configuration,
    },
```
The create shares both the value in hand and the gap, `src/ops/create_origin_endpoint.rs:449-454` (mode used for the timestamp rule) and `src/ops/create_origin_endpoint.rs:600`:
```
            force_endpoint_error_configuration: input.force_endpoint_error_configuration,
```
A repo-wide grep for `NON_EPOCH_LOCKED_WITH_FORCE_ENDPOINT_ERROR_CONFIGURATION` over `src/` and `tests/` returns NOTHING, so the discriminator is never emitted.

TEST COVERAGE: no test combines the two. `grep -n 'ForceEndpointErrorConfiguration' tests/` matches only `tests/all/update_origin_endpoint.rs`, `tests/all/no_op_write_commits_nothing.rs` and `tests/all/endpoint_settings_by_input_type.rs`; `grep -n 'NON_EPOCH_LOCKED' tests/` matches none of those three. `tests/all/no_op_write_commits_nothing.rs:329-333` creates its parent channel as `{"InputType": "CMAF"}` with no `OutputLockingMode` (so the materialised EPOCH_LOCKED), with the comment "CMAF, because an endpoint row carries `ForceEndpointErrorConfiguration`, which the model restricts to the endpoints of a CMAF-input channel" — the input-type half only. Nothing pins the accept-on-NON_EPOCH_LOCKED behaviour.

## Steps to Reproduce

1. CreateChannelGroup `grp`.
2. CreateChannel `chn` under `grp` with `{"InputType": "CMAF", "OutputLockingMode": "NON_EPOCH_LOCKED"}` — accepted (the value is only refused on HLS/MULTIVIEW channels).
3. CreateOriginEndpoint `ep` under `grp`/`chn` with `{"ContainerType": "CMAF", "HlsManifests": [{"ManifestName": "index"}], "ForceEndpointErrorConfiguration": {"EndpointErrorConditions": ["STALE_MANIFEST"]}}`.
4. Observe HTTP 200 instead of 400 / `ValidationException` with `ValidationExceptionType=NON_EPOCH_LOCKED_WITH_FORCE_ENDPOINT_ERROR_CONFIGURATION`; GetOriginEndpoint echoes the failover block back.
5. Send the same body as UpdateOriginEndpoint (with the endpoint's current ETag) — also 200, and the block replaces the stored one.
6. For the contrast, add `"Segment": {"OutputTimestampMode": "PASSTHROUGH"}` to an endpoint of an EPOCH_LOCKED channel: that output-locking-mode restriction IS refused with `ONLY_NON_EPOCH_LOCKED_ALLOW_OUTPUT_TIMESTAMP_MODE`, from the same handler, using the same `channel_output_locking_mode` value this gap ignores.
