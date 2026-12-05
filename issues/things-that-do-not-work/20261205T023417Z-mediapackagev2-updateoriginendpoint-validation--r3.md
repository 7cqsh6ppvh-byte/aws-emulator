Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: feaddb34118daab670dd3d8a41b45922b7955afa

# UpdateOriginEndpoint's harvest-job guard drops the pinned-window half of the shared manifest-reference rule, so an update can pin Start/End on a manifest a live job harvests

_Filed: 2026-12-05T02:34:17Z_
_Operation: UpdateOriginEndpoint | Class: validation_

> _Note: this issue was identified against the code base at commit `feaddb34118daab670dd3d8a41b45922b7955afa`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

`crate::state::harvested_manifest_refusal` is the crate's single resolver of the reference between a harvest job and its endpoint's manifests, and it reports TWO distinct refusals: `HarvestedManifestRefusal::NotPublished` (a requested name no manifest of the family publishes) and `HarvestedManifestRefusal::PinnedEgressWindow` (a manifest that resolves, but whose own `FilterConfiguration` carries `Start` or `End` and therefore already fixes the window it serves).

`CreateHarvestJob` reads BOTH and refuses either (`VALIDATION_HARVESTED_MANIFEST_NOT_FOUND_ON_ENDPOINT` / `VALIDATION_HARVESTED_MANIFEST_HAS_START_END_FILTER_CONFIGURATION`). `UpdateOriginEndpoint`, which replaces the endpoint's WHOLE manifest set and therefore writes the other side of that same reference, guards it through `harvest_job_harvests_unpublished_manifest` -> `names_unpublished_manifest`, which collapses the resolver's verdict to `== Some(HarvestedManifestRefusal::NotPublished)` and throws the `PinnedEgressWindow` verdict away.

So an update that keeps a live job's manifest name but ADDS `FilterConfiguration.Start` (or `.End`) to that manifest is accepted with 200, and the store is left holding a non-terminal harvest job whose `HarvestedManifests` names a manifest that pins its own egress window — exactly the state `CreateHarvestJob` refuses to produce, and which the crate's own resolver already classifies as a refusal. Re-creating the identical job against the updated endpoint is then refused 400, so the write side and the read side of one invariant disagree, which is the inconsistent state `UpdateOriginEndpoint`'s modelled `ConflictException` describes and which the handler already answers (`crate::state::harvested_manifest_in_use()`) for the sibling half.

Note this is NOT the already-fixed `NotPublished` half (issue 20261028T203411Z-mediapackagev2-updateoriginendpoint-validation): that path is wired and works. The gap is the second variant the same helper computes and the update's narrowed predicate discards.

## Evidence

The resolver's own doc states it is the ONE place the reference is resolved, for BOTH writers — `services/service-com-amazonaws-mediapackagev2-mediapackagev2/src/state.rs:1553-1559`:

    /// A CLASS rather than the offending name: what a caller is told is the rule that was
    /// broken, so the name it sent is never needed outside this check. The ONE place the
    /// reference between a harvest job and its endpoint's manifests is resolved — read by the
    /// create that establishes it ([`validation_failed`] with
    /// [`VALIDATION_HARVESTED_MANIFEST_NOT_FOUND_ON_ENDPOINT`] or
    /// [`VALIDATION_HARVESTED_MANIFEST_HAS_START_END_FILTER_CONFIGURATION`]) and by the update
    /// that would break it ([`harvest_job_harvests_unpublished_manifest`]).

The two verdicts it computes — `state.rs:1505-1513`:

    pub enum HarvestedManifestRefusal {
        /// A requested name no manifest of the same family is published under:
        NotPublished,
        /// A requested manifest that resolves, but whose own `FilterConfiguration` fixes the
        /// window it serves:
        /// [`VALIDATION_HARVESTED_MANIFEST_HAS_START_END_FILTER_CONFIGURATION`].
        PinnedEgressWindow,
    }

and what makes a manifest unharvestable — `state.rs:1516-1524`:

    /// Whether a published manifest's filter configuration FIXES the window it serves.
    /// `FilterConfiguration$Start` and `$End` pin the egress window of every request for the
    /// manifest, which is what makes the manifest unharvestable over a window of someone
    /// else's choosing
    fn pins_egress_window(filter: Option<&FilterConfiguration>) -> bool {
        filter.is_some_and(|filter| filter.start.is_some() || filter.end.is_some())
    }

Side 1 — the create refuses BOTH variants, `src/ops/create_harvest_job.rs:437-459`:

        if let Some(refusal) = crate::state::harvested_manifest_refusal(
            &input.harvested_manifests,
            endpoint.published_manifests(),
        ) {
            let (requirement, exception_type) = match refusal {
                crate::state::HarvestedManifestRefusal::NotPublished => (
                    UNPUBLISHED_MANIFEST_REQUIREMENT,
                    crate::state::VALIDATION_HARVESTED_MANIFEST_NOT_FOUND_ON_ENDPOINT,
                ),
                crate::state::HarvestedManifestRefusal::PinnedEgressWindow => (
                    PINNED_WINDOW_MANIFEST_REQUIREMENT,
                    crate::state::VALIDATION_HARVESTED_MANIFEST_HAS_START_END_FILTER_CONFIGURATION,
                ),
            };

Side 2 — the update's guard keeps only one variant, `state.rs:1630-1639`:

    /// Whether `requested` names any manifest `published` does not carry — the dangling half
    /// of [`harvested_manifest_refusal`], which is what a write that REPLACES the published set
    /// can create.
    pub fn names_unpublished_manifest(
        requested: &HarvestedManifests,
        published: PublishedManifests<'_>,
    ) -> bool {
        harvested_manifest_refusal(requested, published)
            == Some(HarvestedManifestRefusal::NotPublished)
    }

(the stated reason — "which is what a write that REPLACES the published set can create" — is the part that does not hold: a replacement set carries each manifest's `FilterConfiguration`, so it can create the pinned-window state too), consumed at `state.rs:1650-1659`:

    pub fn harvest_job_harvests_unpublished_manifest(
        endpoint: &OriginEndpoint,
        replacement: PublishedManifests<'_>,
    ) -> bool {
        endpoint
            .harvest_jobs
            .values()
            .filter(|job| !job.is_terminal())
            .any(|job| names_unpublished_manifest(&job.harvested_manifests, replacement))
    }

and that is the only harvest-job consultation the update makes — `src/ops/update_origin_endpoint.rs:687-699`:

        if crate::state::harvest_job_harvests_unpublished_manifest(
            endpoint,
            crate::state::PublishedManifests { ... },
        ) {
            return Err(UpdateOriginEndpointErrorModeled::ConflictException(
                crate::state::harvested_manifest_in_use(),
            )
            .into());
        }

whose own comment claims the full rule is applied — `update_origin_endpoint.rs:679-686`: "the replacement set is judged against the stored jobs through the same predicate the create reads" — while the predicate it calls is the narrowed one.

Test coverage: `tests/all/harvest_job_refusal_text.rs:806` `a_manifest_pinning_its_own_egress_window_may_not_be_harvested` pins ONLY the create side ("RULE — a harvest job can export only a manifest that does not already fix the window it serves", lines 802-805). A grep of `tests/` for `PinnedEgressWindow` / `harvest_job_harvests_unpublished_manifest` returns no match, so nothing pins the update's current permissiveness.

## Steps to Reproduce

1. CreateChannelGroup g; CreateChannel g/c (ContainerType-compatible input type); CreateOriginEndpoint g/c/e with ContainerType TS and HlsManifests=[{"ManifestName":"index"}] carrying NO FilterConfiguration.
2. CreateHarvestJob on g/c/e with HarvestedManifests.HlsManifests=[{"ManifestName":"index"}] and a ScheduleConfiguration whose window has not closed; observe 200 and a QUEUED job.
3. UpdateOriginEndpoint g/c/e with ContainerType TS and HlsManifests=[{"ManifestName":"index","FilterConfiguration":{"Start":<some instant>}}].
4. Observe 200: the update is accepted, because harvest_job_harvests_unpublished_manifest only reports the NotPublished verdict and the manifest name still resolves.
5. GetHarvestJob on the job: it is still non-terminal and still names "index", a manifest that now pins its own egress window.
6. CreateHarvestJob again with the identical HarvestedManifests: refused 400 ValidationException / HARVESTED_MANIFEST_HAS_START_END_FILTER_CONFIGURATION — the state the update just produced is one the create refuses to produce.
