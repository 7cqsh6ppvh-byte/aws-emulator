Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: 9fa2d5ec4f475d3d594bc7ce6644553ed5c41136

# A manifest's FilterConfiguration.Multiview is stored unvalidated: pinned on endpoints of non-MULTIVIEW channels, with a layout and sources the channel does not offer

_Filed: 2026-12-01T04:06:46Z_
_Operation: CreateOriginEndpoint | Class: validation_

> _Note: this issue was identified against the code base at commit `9fa2d5ec4f475d3d594bc7ce6644553ed5c41136`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

Every manifest family of an origin endpoint carries an optional `FilterConfiguration`, and that block carries `Multiview` — a pinned multiview combination (`Layout` + `Sources`). `CreateOriginEndpoint` (and, through the same helpers, `UpdateOriginEndpoint`) stores the whole block verbatim and never judges it:

1. The member's own model doc restricts it to endpoints of MULTIVIEW channels, yet an endpoint of an HLS or CMAF channel — the default input type included — accepts a pinned multiview combination and reports it back on every later `GetOriginEndpoint`/`ListOriginEndpoints`. The crate already owns the ONE table of exactly this kind of restriction, `ORIGIN_ENDPOINT_INPUT_TYPE_RULES`, whose doc claims to hold *every* parent-InputType restriction the model states for an endpoint's settings and which `CreateOriginEndpoint` and `UpdateOriginEndpoint` both consult — but it has no row for this member, and `SubmittedOriginEndpointMembers` has no field for it, so the rule table cannot see it.
2. Even on a MULTIVIEW channel, `Multiview.Layout` and `Multiview.Sources` are never resolved against the parent channel's `MultiviewConfiguration.AvailableLayouts` / `AvailableSources`, although the crate already resolves exactly such a source list against the group in `multiview_source_violation` (used by `CreateChannel`/`UpdateChannel`). An endpoint can therefore be stored pinned to a layout the channel does not offer, to source channels the channel does not list, or to a number of sources that does not match the layout's tile count.
3. The same unchecked block carries `TimeDelaySeconds`, which the model documents as having to be "smaller than your endpoint's startover window" — a window this same create materialises and stores two lines later — and no handler compares the two.

`MultiviewFilterConfiguration` is deserialized into the crate's own types (`shared_types.rs`), and a repo-wide grep finds no reader of it anywhere in `src/`: the member is accepted, persisted and echoed, never judged. This is a different gap from the already-fixed CreateOriginEndpoint validation issues (encryption/DRM settings, duplicate manifest names, the parent channel's InputType for the six members in the table): no existing issue mentions `FilterConfiguration` at all, and no test in `tests/all/` exercises it (grep for `filterConfiguration` / `timeDelaySeconds` in the test tree returns nothing), so nothing pins the current pass-through.

## Evidence

MODEL — `smithy_query(query="shape", shape="FilterConfiguration")`, member `Multiview`:
"Optionally pin this manifest to a single multiview combination, so that players request it without an `aws.multiview` query parameter. ... This setting is valid only on an origin endpoint whose channel has an `InputType` of `MULTIVIEW`."

`smithy_query(query="shape", shape="MultiviewFilterConfiguration")`:
- `Layout` (required): "The layout that MediaPackage uses to composite the tiles into a single output. This layout must be one of the `AvailableLayouts` of the channel that this origin endpoint is on."
- `Sources` (required): "Each channel must be one of the `AvailableSources` of the channel that this origin endpoint is on, and the number of channels must equal the number of tiles in `Layout`."

`smithy_query(query="shape", shape="ValidationExceptionType")` declares one value per failure above: `MULTIVIEW_FILTER_CONFIGURATION_NOT_ALLOWED`, `MULTIVIEW_FILTER_LAYOUT_NOT_AVAILABLE`, `MULTIVIEW_FILTER_SOURCE_NOT_AVAILABLE`, `MULTIVIEW_FILTER_SOURCE_COUNT_MISMATCH`.

Also `FilterConfiguration$TimeDelaySeconds`: "Optionally specify the time delay for all of your manifest egress requests. Enter a value that is smaller than your endpoint's startover window." (model declares `INVALID_TIME_DELAY_SECONDS`).

REPO, the rule the crate states for itself — `src/state.rs:3379-3380`:
```
/// Every parent-`InputType` restriction the model states for an origin endpoint's
/// settings, one row per `ValidationExceptionType` that names one.
```
and the table under it, `src/state.rs:3395-3438`, whose six rows are `streamNameOutputMode`, `forceEndpointErrorConfiguration`, `containerType`, `lowLatencyHlsManifests`, `mssManifests`, `startoverWindowSeconds` — no row for the multiview filter. The input it is fed cannot express one, `src/state.rs:3341-3350`:
```
pub struct SubmittedOriginEndpointMembers {
    pub stream_name_output_mode: bool,
    pub force_endpoint_error_configuration: bool,
    pub ism_container_type: bool,
    pub low_latency_hls_manifests: bool,
    pub mss_manifests: bool,
    pub startover_window_seconds: bool,
}
```
The handler that reduces its request to that struct and so never submits the member, `src/ops/create_origin_endpoint.rs:423-443`:
```
if let Some(rejection) = crate::state::origin_endpoint_input_type_violation(
    crate::state::SubmittedOriginEndpointMembers {
        stream_name_output_mode: input.stream_name_output_mode.is_some(),
        ...
        startover_window_seconds: input.startover_window_seconds.is_some(),
    },
    &input_type,
```
Where the block is stored verbatim instead — `src/state.rs:2796` (HLS), `:2833` (LL-HLS), `:2864` (DASH), `:2903` (MSS):
```
        filter_configuration: submitted.filter_configuration,
```
The type exists and is parsed, `src/ops/types/shared_types.rs:188-196`:
```
    pub multiview: Option<MultiviewFilterConfiguration>,
...
pub struct MultiviewFilterConfiguration {
    pub layout: String,
    pub sources: Vec<String>,
}
```
A grep of `src/` for `filter_configuration|\.multiview\b` returns only those four pass-through lines plus the struct fields — no rule reads either member. The sibling rule that already resolves a multiview source list against the group (and which the endpoint path never calls), `src/state.rs:3592`:
```
pub fn multiview_source_violation(
    group: &ChannelGroup,
    multiview: &MultiviewConfiguration,
```
The update path shares both gaps: `src/ops/update_origin_endpoint.rs:528-548` builds the same six-field struct and `:591-614` re-stores the manifests through the same `stored_*_manifest` helpers.

TEST COVERAGE: no test mentions `FilterConfiguration` (grep for `filterConfiguration|timeDelaySeconds|multiview` over `tests/` matches only the channel-level multiview suites — `multiview_configuration_validation.rs`, `attached_multiview_channels.rs`, `endpoint_settings_by_input_type.rs` for the six table members), so no existing test pins the accept-and-echo behaviour.

## Steps to Reproduce

1. CreateChannelGroup `grp`, then CreateChannel `chn` with no `InputType` (the member's doc defaults it to HLS).
2. CreateOriginEndpoint `ep` under grp/chn with `ContainerType=TS` and `HlsManifests: [{"ManifestName": "index", "FilterConfiguration": {"Multiview": {"Layout": "LAYOUT_2EH", "Sources": ["nosuchchannel"]}, "TimeDelaySeconds": 1209600}}]`.
3. Observe HTTP 200: the endpoint is stored with a pinned multiview combination although its channel's InputType is HLS, although `nosuchchannel` is no channel of the group (let alone an `AvailableSource`), and although the time delay is far larger than the materialised `StartoverWindowSeconds`.
4. GET the endpoint — `HlsManifests[0].FilterConfiguration.Multiview` is echoed back verbatim, so a later reader sees a pin the service could never serve.
5. For the contrast, send the same create with `StartoverWindowSeconds` on a MULTIVIEW channel's endpoint: that restriction IS refused with 400 / `MULTIVIEW_STARTOVER_WINDOW_NOT_ALLOWED` from `ORIGIN_ENDPOINT_INPUT_TYPE_RULES`.
6. Repeat step 2 as an UpdateOriginEndpoint against an existing endpoint: the same block is accepted and replaces the stored manifest set.
