Issue-Source: trace-sweep-divergence
Issue-Trace: workspaces-instances-catalog-list-instance-types
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: workspaces-instances-catalog-list-instance-types
Issue-Shape-Id: com.amazonaws.workspacesinstances#EUCMIFrontendAPIService
Issue-Key: workspaces-instances|ListInstanceTypes|2xx->2xx|$.InstanceTypes[*]
Issue-Commit: b5e1d5eea51119ae50d3264353b0c05ff5481d1c

# ListInstanceTypes reports an empty instance-type catalog

> _Note: this issue was identified against the code base at commit `b5e1d5eea51119ae50d3264353b0c05ff5481d1c`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListInstanceTypes

## Description
One cause.

Cause 1 of 1: ListInstanceTypes answers HTTP 200 but with no instance types in it — the whole catalog the recording reports is absent from the response, so the required output collection comes back empty.

AWS: ListInstanceTypes "Retrieves a list of instance types supported by Amazon WorkSpaces Instances, enabling precise workspace infrastructure configuration." Smithy: ListInstanceTypes -> ListInstanceTypesResponse with InstanceTypes (list of InstanceTypeInfo) marked @required, plus an optional NextToken (len 1..2048); @paginated{inputToken: NextToken, outputToken: NextToken, pageSize: MaxResults, items: InstanceTypes}; MaxResults is ListInstanceTypesMaxResults @range min 1 max 600; the operation is @readonly and the input's optional InstanceConfigurationFilter has three @required members (BillingMode, PlatformType, Tenancy). InstanceTypeInfo carries InstanceType (len 1..64, pattern ^([a-z0-9-]+)\.([a-z0-9]+)$) and SupportedInstanceConfigurations, documented as "all valid combinations of tenancy, platform type, and billing mode supported for the specific WorkSpace Instance type" / "the complete set of configuration options available for this instance type". The MEMBERSHIP of the catalog is not modeled, so it is recorded behavior only: the recording answers one page of 597 InstanceTypeInfo entries, ordered by InstanceType name (so the first entry is the lexicographically first catalogued name), each entry carrying its own non-empty SupportedInstanceConfigurations — the cross product of the BillingMode values (HOURLY, MONTHLY), the PlatformTypeEnum values (Windows, Windows BYOL, Linux/UNIX, Ubuntu Pro Linux, Red Hat Enterprise Linux, Red Hat BYOL Linux, SUSE Linux) and the tenancies that type supports (SHARED and/or DEDICATED). The requirement is that the operation projects the service's whole supported instance-type catalog with each type's complete configuration set; the particular names and counts in the recording are that catalog's contents, not per-run values.

Emulator: the status matches (200), but every entry of the recorded collection is reported missing by the replay — $.InstanceTypes[0] through $.InstanceTypes[596], i.e. all 597 of them, with no extra entries at any index. The first expected row (InstanceType c5.12xlarge with its full SupportedInstanceConfigurations list) is absent at index 0, so the response carries no InstanceTypes member or an empty InstanceTypes array: the catalog projection yields nothing at all rather than a short or differently ordered page.

Why: a client calls ListInstanceTypes to discover what it may launch. An empty @required collection tells it the service supports NO instance type, so instance-type pickers render nothing, any validate-before-create flow rejects every legitimate type, and capacity/configuration planning that reads SupportedInstanceConfigurations to choose a tenancy, platform image and billing mode has no data to choose from. Because the member is @required and modeled non-nullable, the client cannot distinguish "nothing supported" from "not answered"; and since the operation is @paginated on InstanceTypes, a paginator terminates immediately on the first page with zero items.

Fix: the ListInstanceTypes handler and the catalog it projects. The handler (services/service-com-amazonaws-workspacesinstances-eucmifrontendapiservice/src/ops/list_instance_types.rs) resumes, filters by InstanceConfigurationFilter and pages the rows of crate::state::instance_type_catalog(); that catalog is expanded from crate::state::INSTANCE_TYPE_FAMILIES crossed with crate::state::published_sizes(), which projects the family's size ladder out of the EC2 crate's generated InstanceType enumeration. The defect is that this pipeline produces zero reported rows, so the catalog expansion (or the filter/page-bound step applied to it) must be corrected so the operation reports the whole supported catalog, each row with its complete SupportedInstanceConfigurations cross product, within the modeled page bound. Hypothesis: the family-to-size expansion yields no sizes (so the catalog is empty), or the optional InstanceConfigurationFilter is being applied as if it excluded everything; neither the model nor the recording states which, so both the expansion and the filter/pagination path need checking.

Traces: workspaces-instances-catalog-list-instance-types#task#1.

## Evidence
Fixture workspaces-instances-catalog-list-instance-types, step task#1, operation ListInstanceTypes (service workspaces-instances), verdict mismatch.
Expected status 200, actual status 200 — the divergence is entirely in the body.
Diff (from replay): $.InstanceTypes[0] .. $.InstanceTypes[596] all reported `missing` (597 entries), no `extra` and no `value_mismatch` at any index, i.e. the emulator's InstanceTypes collection is empty.
First missing entry, verbatim from the replay detail: $.InstanceTypes[0]: missing (expected {'InstanceType': 'c5.12xlarge', 'SupportedInstanceConfigurations': [{'BillingMode': 'MONTHLY', 'PlatformType': 'Red Hat Enterprise Linux', 'Tenancy': 'DEDICATED'}, {'BillingMode': 'HOURLY', 'PlatformType': 'Windows BYOL', 'Tenancy': 'SHARED'}, ... ]}).
Smithy (services/service-com-amazonaws-workspacesinstances-eucmifrontendapiservice/smithy-model/com-amazonaws-workspacesinstances-eucmifrontendapiservice.json): ListInstanceTypesResponse$InstanceTypes is @required (target InstanceTypes, list of InstanceTypeInfo); @paginated items=InstanceTypes, pageSize=MaxResults; ListInstanceTypesMaxResults @range 1..600; InstanceTypeInfo$InstanceType len 1..64 pattern ^([a-z0-9-]+)\.([a-z0-9]+)$; InstanceTypeInfo$SupportedInstanceConfigurations doc "Lists all valid combinations of tenancy, platform type, and billing mode supported for the specific WorkSpace Instance type. Contains the complete set of configuration options available for this instance type".
Relevant emulator source: ops/list_instance_types.rs handle() -> crate::state::paginate(crate::state::instance_type_catalog()[resume_from..] ...); state.rs instance_type_catalog() / INSTANCE_TYPE_FAMILIES / published_sizes().

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire corpus (trace set simparity-wire-aws-v1).
2. Replay fixture workspaces-instances-catalog-list-instance-types, step task#1: call workspaces-instances ListInstanceTypes as that step records it.
3. Observe HTTP 200 whose body carries no instance types: InstanceTypes is empty where the recording reports 597 InstanceTypeInfo entries ordered by InstanceType name, beginning with c5.12xlarge and each carrying its complete SupportedInstanceConfigurations set.
4. Equivalently, call ListInstanceTypes with no MaxResults, no NextToken and no InstanceConfigurationFilter and note that the service's whole supported instance-type catalog is reported as nothing.

## Resolution

The premise "the catalog projection yields nothing at all" does not hold against this checkout.
`ListInstanceTypes` answers 200 with 588 `InstanceTypeInfo` entries in `InstanceType` name order,
the first of them `c5.12xlarge` — the recording's own first entry — each carrying the complete
cross product of the two modelled `BillingMode` values, the seven `PlatformTypeEnum` values and
the one or two tenancies the type runs under. The replay now reports the recorded entries as
DIFFERING rather than missing, which no empty collection could produce.

COVERED: the projection is now measured whole rather than sampled, by
`tests/all/instance_type_catalog_projection.rs`. It walks the catalog over the wire and checks,
for EVERY family the answer carries, that the reported sizes are exactly the ladder the EC2
API's own modelled `InstanceType` enumeration publishes for it (bare metal and any name outside
the modelled `InstanceType` pattern excluded) — an independent source, so a family-to-size
expansion that yields no sizes fails here whichever family it is — that every entry of the
catalog carries its complete, deduplicated configuration cross product, and that the `@required`
collection is non-empty and correctly narrowed under every one of the 2 × 7 × 2 filter
combinations the model's value lists allow and under every page bound
`ListInstanceTypesMaxResults` (`range 1..600`) admits. Both hypotheses the issue offers — the
expansion yielding no sizes, and the optional filter excluding everything — are false against
this checkout and are now pinned.

RESIDUAL, declined — the replay key `workspaces-instances|ListInstanceTypes|2xx->2xx|$.InstanceTypes[*]`
still diverges, so do NOT read this file as that key passing. Both halves were declined in the
two earlier resolutions of this same key
(`20261029T232536Z-workspaces-instances-listinstancetypes-serves-a-synthesized-instance-type-catalog-whose.md`,
`20261116T033416Z-workspaces-instances-listinstancetypes-serves-none-of-the-workspace.md`) and
nothing in this checkout has made either knowable since:

1. The SEQUENCE each entry's `SupportedInstanceConfigurations` are serialised in.
   `InstanceTypeInfo$SupportedInstanceConfigurations` is documented as "all valid combinations …
   the complete set of configuration options available for this instance type" — a set — and the
   model attaches no ordering to it. The recorded permutation follows no rule AWS publishes, and
   only four of its 28 positions are even readable from the divergence, so it could be met only
   by pasting one run's serialisation order. The served sequence is the model's own declaration
   order of the platform, tenancy and billing-mode value lists: deterministic and stable across
   calls.
2. The entry COUNT: the recording holds 597 names, this projection 588. Membership follows the
   rule "the documented supported families × each family's published EC2 size ladder, bare metal
   excluded", and the new suite shows every reported ladder matches that enumeration exactly;
   which FURTHER `<family>.<size>` names the service's published list holds is service data that
   no model, enumeration or published list in this checkout names, and picking nine rows to close
   a count would be synthesis.
