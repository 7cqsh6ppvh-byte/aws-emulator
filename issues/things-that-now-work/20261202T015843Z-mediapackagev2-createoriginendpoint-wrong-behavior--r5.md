Issue-Severity: MEDIUM
Issue-Gap-Class: wrong-behavior
Issue-Commit: b8ce1cd5d0231f91c9e92f761684f3e7dfdd1c01

# Segment.TsIncludeDvbSubtitles is materialised to true, the opposite of the default the model documents ("By default, MediaPackage excludes all DVB subtitles")

_Filed: 2026-12-02T01:58:43Z_
_Operation: CreateOriginEndpoint | Class: wrong-behavior_

> _Note: this issue was identified against the code base at commit `b8ce1cd5d0231f91c9e92f761684f3e7dfdd1c01`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

An origin endpoint's `Segment` is materialised once, at create time, by `crate::state::materialized_segment`, which fills every member the caller left out with the service's own value. For `TsIncludeDvbSubtitles` it fills in `true` — i.e. "DVB subtitles are passed through" — although the model's own member documentation states the service's default in the other direction: subtitles are EXCLUDED unless the member is selected. So an endpoint created with no `Segment` (or with a `Segment` that names everything except this toggle) is stored, and reported by `CreateOriginEndpoint`, every later `GetOriginEndpoint`, `UpdateOriginEndpoint` and the list projection, as having DVB subtitle passthrough turned ON, which is the value the model reserves for a caller that asked for it.

The constant's own justification is that the model says nothing about a default: state.rs:189-192 claims "the model declares no `@default` for any of the three". That is true only of the `@default` TRAIT — the model documents THIS member's default in prose, in the same prose form from which this very crate derives every other default it applies (`DEFAULT_URI_PATH_TYPE` from "If you don't specify a value, the default is LEAF", `DEFAULT_SCTE_IN_SEGMENTS` from "None – SCTE-35 messages are not included in segments (default)", `DEFAULT_SCTE_IN_MANIFESTS` from "If you don't specify a value, the default is ALL"). So the one sentence that settles this member's default is both present in the model and contradicted by the stored value, and the comment that waves it away is wrong about what the model says.

`UpdateOriginEndpoint` shares the same call (`materialized_segment`) and therefore stores the same inverted value; `CreateOriginEndpoint` is the first writer. This is NOT the fixed r4 issue about `Segment.Encryption`/`Segment.Scte` — that one asked for members inside those nested blocks to be materialised at all and cites `TsIncludeDvbSubtitles` as already concrete; here the member IS concrete and carries the wrong value.

## Evidence

Smithy (`smithy_query(query="doc", shape="Segment", member="TsIncludeDvbSubtitles")`): "By default, MediaPackage excludes all digital video broadcasting (DVB) subtitles from the output. When selected, MediaPackage passes through DVB subtitles into the output." — the default is the EXCLUDED state, and `true` is the "selected" state.

The crate stores the selected state as the default, services/service-com-amazonaws-mediapackagev2-mediapackagev2/src/state.rs:195-197:
    /// Whether MediaPackage passes DVB subtitles through for an endpoint created without a
    /// segment configuration — recorded behaviour.
    pub const DEFAULT_TS_INCLUDE_DVB_SUBTITLES: bool = true;

The comment that justifies it, state.rs:189-193 (on the sibling constant it groups this one with):
    /// Whether MediaPackage bundles the audio tracks of an endpoint created without a
    /// segment configuration into a rendition group — recorded behaviour, like
    /// [`DEFAULT_TS_INCLUDE_DVB_SUBTITLES`] and [`DEFAULT_INCLUDE_IFRAME_ONLY_STREAMS`]: the
    /// model declares no `@default` for any of the three.
    pub const DEFAULT_TS_USE_AUDIO_RENDITION_GROUP: bool = true;
(The other two really do carry no documented default: `TsUseAudioRenditionGroup`'s doc is only "When selected, MediaPackage bundles all audio tracks in a rendition group...", and `IncludeIframeOnlyStreams`' is "When selected, the stream set includes an additional I-frame only stream... If false, this extra stream is not included..." — neither states a default. `TsIncludeDvbSubtitles`' doc does.)

Where it is applied, state.rs:1900-1904 (inside `materialized_segment`, state.rs:1870):
    segment.ts_include_dvb_subtitles = Some(
        segment
            .ts_include_dvb_subtitles
            .unwrap_or(DEFAULT_TS_INCLUDE_DVB_SUBTITLES),
    );

Call sites: src/ops/create_origin_endpoint.rs:578-585 (`let segment = crate::state::materialized_segment(input.segment, crate::state::SegmentContext { ... });`) and src/ops/update_origin_endpoint.rs:651-658.

The crate derives other defaults from exactly this kind of prose sentence — state.rs:167-170 (`DEFAULT_URI_PATH_TYPE`: "The model states the default on every create manifest shape that carries the member: 'If you don't specify a value, the default is `LEAF`.'"), state.rs:208-212 (`DEFAULT_SCTE_IN_SEGMENTS`: "The model states the default inside the member's own value list: 'None – SCTE-35 messages are not included in segments (default)'") — so the prose sentence this member's default is stated in is the same evidence class the crate accepts everywhere else.

Test coverage: tests/all/server_materialised_members.rs:230, :252 and :311 pin `("/Segment/TsIncludeDvbSubtitles", json!(true))` for endpoints created with no `Segment` block, under the suite's general rule ("a member the model documents a service-applied default for is materialised ONCE, at create time, from the submitted value or that default", tests/all/server_materialised_members.rs:500-504) — the rows state no reason for choosing `true` over the documented excluded state. src/state/tests.rs:372 and :392 only check that a SUBMITTED `false` survives materialisation, so nothing pins the default itself for a reason.

## Steps to Reproduce

1. CreateChannelGroup `g`.
2. CreateChannel `g`/`c` with no body members (InputType defaults to HLS).
3. CreateOriginEndpoint `g`/`c`/`e` with `{"ContainerType": "TS", "HlsManifests": [{"ManifestName": "index"}]}` — no `Segment` member at all.
4. Observe the 200 response: `Segment.TsIncludeDvbSubtitles` is `true`, i.e. the endpoint reports DVB subtitle passthrough as selected, although the model says "By default, MediaPackage excludes all digital video broadcasting (DVB) subtitles from the output".
5. GetOriginEndpoint `g`/`c`/`e` (and ListOriginEndpoints' item) report the same `true`, so the inverted default is what the endpoint carries for its whole lifetime.
6. UpdateOriginEndpoint `g`/`c`/`e` with `{"ContainerType": "TS", "HlsManifests": [{"ManifestName": "index"}]}` (again no `Segment`): the replacement segment is materialised through the same helper and the endpoint still reports `true`.
