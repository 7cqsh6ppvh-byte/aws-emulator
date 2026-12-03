Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: b9829c8f19a1be6eea8e72f987daf2d6c7a512ec

# CreateHarvestJob accepts a job harvesting a manifest whose FilterConfiguration pins Start/End, although the model declares HARVESTED_MANIFEST_HAS_START_END_FILTER_CONFIGURATION for exactly that

_Filed: 2026-12-02T18:37:47Z_
_Operation: CreateHarvestJob | Class: validation_

> _Note: this issue was identified against the code base at commit `b9829c8f19a1be6eea8e72f987daf2d6c7a512ec`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`CreateHarvestJob` resolves every name in `HarvestedManifests` against the manifests the addressed origin endpoint publishes, and refuses a name that resolves to none with the model's `HARVESTED_MANIFEST_NOT_FOUND_ON_ENDPOINT`. The model declares a SECOND failure for the same member — `HARVESTED_MANIFEST_HAS_START_END_FILTER_CONFIGURATION` — for a harvested manifest whose own `FilterConfiguration` fixes the egress window (`Start` / `End`), i.e. a manifest that already serves a pinned window and so cannot be harvested over the job's schedule. The handler never looks: `names_unpublished_manifest`, the crate's one resolver of this reference, compares `manifest_name` strings and nothing else, even though the resolved manifest record it walks carries the stored `filter_configuration` right beside the name. So a job is accepted, minted, exported and reported `COMPLETED` against a manifest the service declares unharvestable, and the modelled discriminator is unreachable from this handler.

The data needed for the check is already in hand at the point of the existing refusal: `CreateHarvestJob` holds the endpoint (`endpoint.published_manifests()`), and each `Get*ManifestConfiguration` in those lists stores the `FilterConfiguration` the create of the endpoint persisted verbatim. This is the harvest-job side of an unread member; the already-open `CreateOriginEndpoint` validation issue covers the endpoint-side rules for the same block (`Multiview`, `TimeDelaySeconds`) and says nothing about harvesting.

## Evidence

MODEL — `smithy_query(query="shape", shape="ValidationExceptionType")` declares the two failures for this member side by side:
```
"HARVESTED_MANIFEST_HAS_START_END_FILTER_CONFIGURATION", "HARVESTED_MANIFEST_NOT_FOUND_ON_ENDPOINT"
```
and `smithy_query(query="shape", shape="FilterConfiguration")` gives the two members a refusal would be about:
```
"Start": "<p>Optionally specify the start time for all of your manifest egress requests. When you include start time, note that you cannot use start time query parameters for this manifest's endpoint URL.</p>"
"End": "<p>Optionally specify the end time for all of your manifest egress requests. When you include end time, note that you cannot use end time query parameters for this manifest's endpoint URL.</p>"
```

REPO — the handler implements only the first of the two, `src/ops/create_harvest_job.rs:389-405`:
```
        // A harvest job exports manifests the endpoint actually publishes, so each
        // requested manifest name is resolved against the endpoint's own manifests —
        // through the ONE predicate that resolves this reference, which the update that
        // would break it reads too.
        if crate::state::names_unpublished_manifest(
            &input.harvested_manifests,
            endpoint.published_manifests(),
        ) {
            return Err(CreateHarvestJobErrorModeled::ValidationException(
                crate::state::validation_failed(
                    "harvestedManifests",
                    UNPUBLISHED_MANIFEST_REQUIREMENT,
                    crate::state::VALIDATION_HARVESTED_MANIFEST_NOT_FOUND_ON_ENDPOINT,
                ),
            )
            .into());
        }
```
That predicate reads names only — `src/state.rs:1486-1505`:
```
    fn any_unpublished<'a, Requested, Published>(
...
        requested.any(|name| !published.clone().any(|known| known == name))
    }
    any_unpublished(
        requested
            .hls_manifests
            .iter()
            .flatten()
            .map(|manifest| manifest.manifest_name.as_str()),
        published
            .hls
            .iter()
            .map(|published| published.manifest_name.as_str()),
    )
```
while the records it walks do carry the block — `src/state.rs:2796` (HLS), `:2833` (low-latency HLS), `:2864` (DASH):
```
        filter_configuration: submitted.filter_configuration,
```
A grep of `src/` for `filter_configuration` returns only those pass-through assignments and the struct fields in `src/ops/types/shared_types.rs` — no rule anywhere reads `Start`, `End` or any other member of the block, so nothing in the crate can refuse this case.

TEST COVERAGE: a grep of `tests/` for `filterConfiguration` matches nothing; `tests/all/harvest_job_manifest_reference.rs` pins only the name-resolution refusal (`HARVESTED_MANIFEST_NOT_FOUND_ON_ENDPOINT`) and `tests/all/harvest_job_refusal_text.rs` its wording, so no existing test pins acceptance of a start/end-pinned manifest.

## Steps to Reproduce

1. CreateChannelGroup `grp`, CreateChannel `chn` (no `InputType`, which the member's doc defaults to HLS).
2. CreateOriginEndpoint `ep` under grp/chn with `ContainerType=TS`, `StartoverWindowSeconds=1209600`, and one HLS manifest `{"ManifestName": "index", "FilterConfiguration": {"Start": "2024-01-01T00:00:00Z", "End": "2024-01-01T01:00:00Z"}}`; note the 200 and that `GetOriginEndpoint` echoes the filter configuration.
3. CreateBucket `dest` in the same Region (so the destination pre-flight passes).
4. CreateHarvestJob against grp/chn/ep with `HarvestedManifests: {"HlsManifests": [{"ManifestName": "index"}]}`, a destination of `dest`, and a schedule window of a few seconds.
5. Observe HTTP 200: the job is minted QUEUED although the only manifest it harvests pins its own egress window, the case the model names `HARVESTED_MANIFEST_HAS_START_END_FILTER_CONFIGURATION`. No response of this service can carry that discriminator.
6. For the contrast, send the same create with `HlsManifests: [{"ManifestName": "nosuch"}]`: that one IS refused 400 with `HARVESTED_MANIFEST_NOT_FOUND_ON_ENDPOINT`, from the same member and the same resolver.
