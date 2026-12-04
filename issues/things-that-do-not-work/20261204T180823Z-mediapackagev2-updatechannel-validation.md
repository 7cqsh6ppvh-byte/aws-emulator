Issue-Severity: MEDIUM
Issue-Gap-Class: validation
Issue-Commit: fe46b9d7f8597aa3bdcbbe47a9f9e18a51ae0455

# UpdateChannel drops an available layout or source that a stored origin-endpoint manifest pins, leaving a pin the crate's own endpoint writers refuse

_Filed: 2026-12-04T18:08:23Z_
_Operation: UpdateChannel | Class: validation_

> _Note: this issue was identified against the code base at commit `fe46b9d7f8597aa3bdcbbe47a9f9e18a51ae0455`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Description

A manifest of an origin endpoint on a MULTIVIEW channel may pin itself to one multiview combination (`FilterConfiguration.Multiview`). Both writers of an endpoint's manifest set resolve such a pin against the PARENT channel's offer and refuse any combination the channel does not offer (`crate::state::multiview_filter_violation`). `UpdateChannel` is the third writer of the same relationship — it replaces the parent channel's `MultiviewConfiguration.AvailableLayouts` / `AvailableSources` — and it consults none of the channel's stored origin endpoints. It validates the submitted configuration only against the request itself (`multiview_repetition_violation`) and against the group's channels (`multiview_source_violation`), then assigns it.

So an update that removes a layout or a source a stored endpoint manifest pins succeeds with 200, and the store is left holding an endpoint whose pinned combination names a layout/source its channel no longer offers — exactly the state `CreateOriginEndpoint` and `UpdateOriginEndpoint` refuse to write. The inconsistency is observable: after such an `UpdateChannel`, re-submitting the endpoint's OWN unchanged manifest set through `UpdateOriginEndpoint` is now refused 400 (`MULTIVIEW_FILTER_LAYOUT_NOT_AVAILABLE` / `MULTIVIEW_FILTER_SOURCE_NOT_AVAILABLE`), while `GetOriginEndpoint` keeps reporting that same pin as the endpoint's live configuration.

The crate implements the symmetric "a write must not leave a stored cross-reference pointing at nothing" rule in two sibling places — `DeleteChannel` (`multiview_source_in_use`) and `UpdateOriginEndpoint` (`harvested_manifest_in_use`), both 409 `RESOURCE_IN_USE`, and `UpdateChannel` declares `ConflictException` in the model. This path alone skips it.

## Evidence

Smithy, `MultiviewFilterConfiguration` (smithy_query query="shape"): `Layout` — "This layout must be one of the `AvailableLayouts` of the channel that this origin endpoint is on."; `Sources` — "Each channel must be one of the `AvailableSources` of the channel that this origin endpoint is on, and the number of channels must equal the number of tiles in `Layout`."

The crate's own statement of that rule — services/service-com-amazonaws-mediapackagev2-mediapackagev2/src/state/manifest_filters.rs:161-172 (doc of `multiview_filter_violation`):
  "A pin names the channel's OWN offer, so it is resolved against it the way every other reference is resolved against the store: the layout has to be one of the channel's `AvailableLayouts` ... each source one of its `AvailableSources` ... a combination that breaks any of them is one the service could never serve, so it is refused rather than stored and echoed."

The two endpoint writers enforce it:
- src/ops/create_origin_endpoint.rs:474-482 — `if let Some(multiview) = channel.multiview_configuration.as_ref() { if let Some(rejection) = crate::state::multiview_filter_violation(multiview, &submitted_filters) { return Err(...ValidationException(rejection)...) } }`
- src/ops/update_origin_endpoint.rs:582-590 — the same call against `channel_multiview`.

The channel writer does not. src/ops/update_channel.rs:354-360 is the only store-aware multiview check:
  `if let Some(violation) = input.multiview_configuration.as_ref().and_then(|multiview| crate::state::multiview_source_violation(group, multiview)) { return Err(...) }`
and src/ops/update_channel.rs:397-399 then writes the replacement unconditionally:
  `if let Some(requested) = input.multiview_configuration {`
  `    channel.multiview_configuration = Some(requested);`
  `}`
Nothing between those lines reads `channel.origin_endpoints`.

The sibling dangling-reference refusals this path skips:
- src/ops/update_origin_endpoint.rs:687-699 — `if crate::state::harvest_job_harvests_unpublished_manifest(endpoint, ...) { return Err(UpdateOriginEndpointErrorModeled::ConflictException(crate::state::harvested_manifest_in_use()).into()); }`, whose builder doc (src/state/refusals.rs:139-146) states the rule: "The 409 an update answers while a harvest job that has not finished still harvests a manifest the update would stop the origin endpoint publishing ... the write would leave that reference pointing at nothing."
- src/ops/delete_channel.rs:194-201 — the same reasoning for a multiview SOURCE reference: "a channel cannot be deleted while a multiview channel of the same group still lists it as an available source, because the deletion would leave that reference pointing at nothing." (src/ops/delete_channel.rs:187-193)

Test coverage: tests/all/update_roundtrip.rs:960-1031 (`a_multiview_configuration_can_be_changed_but_not_added_or_removed`) changes `AvailableSources`/`AvailableLayouts` with NO origin endpoint present, so no existing test pins the behaviour for a channel whose endpoints hold pins; tests/all/endpoint_settings_by_input_type.rs:606-669 builds the pin scenario but only exercises the endpoint-write direction.

## Steps to Reproduce

1. CreateChannelGroup `g`.
2. CreateChannel `src-a` and `src-b` in `g` with `InputType: CMAF`.
3. CreateChannel `mv` in `g` with `InputType: MULTIVIEW` and `MultiviewConfiguration: {"AvailableSources": ["src-a", "src-b"], "AvailableLayouts": ["LAYOUT_2EH"]}`.
4. CreateOriginEndpoint `ep` on `g`/`mv` with `ContainerType: CMAF` and one HLS manifest whose `FilterConfiguration.Multiview` is `{"Layout": "LAYOUT_2EH", "Sources": ["src-a", "src-b"]}` — accepted (the pin resolves against the channel's offer).
5. UpdateChannel `g`/`mv` with `MultiviewConfiguration: {"AvailableSources": ["src-a"], "AvailableLayouts": ["LAYOUT_3EL"]}` — observed: 200, the new offer is stored; expected: refused (the stored endpoint pin now names a layout and a source the channel does not offer).
6. GetOriginEndpoint `g`/`mv`/`ep` — it still reports `FilterConfiguration.Multiview = {Layout: LAYOUT_2EH, Sources: [src-a, src-b]}`, a combination the channel no longer offers.
7. Re-submit that identical manifest set through UpdateOriginEndpoint `g`/`mv`/`ep` — now 400 `MULTIVIEW_FILTER_LAYOUT_NOT_AVAILABLE`, proving the store holds endpoint state the crate's own endpoint writers will not write.
