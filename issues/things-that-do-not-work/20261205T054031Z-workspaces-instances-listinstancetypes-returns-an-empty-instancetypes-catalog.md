Issue-Source: trace-sweep-divergence
Issue-Trace: workspaces-instances-catalog-list-instance-types
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: workspaces-instances-catalog-list-instance-types
Issue-Shape-Id: com.amazonaws.workspacesinstances#EUCMIFrontendAPIService
Issue-Key: workspaces-instances|ListInstanceTypes|2xx->2xx|$.InstanceTypes[*]
Issue-Commit: 6ee419f5596e55ab939665f00fb206420dccd441

# workspaces-instances ListInstanceTypes returns an empty InstanceTypes catalog

> _Note: this issue was identified against the code base at commit `6ee419f5596e55ab939665f00fb206420dccd441`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListInstanceTypes

## Description
Cause 1 of 1: ListInstanceTypes answers HTTP 200 but carries none of the instance-type catalog rows the service publishes, so the @required output member comes back with no entries.

AWS: Smithy: ListInstanceTypes (readonly, paginated inputToken=NextToken/outputToken=NextToken/pageSize=MaxResults/items=InstanceTypes). Output member ListInstanceTypesResponse$InstanceTypes targets the list InstanceTypes of InstanceTypeInfo and is marked @required — "Collection of supported instance types for WorkSpaces Instances". Each InstanceTypeInfo carries InstanceType (@length 1..64, @pattern ^([a-z0-9-]+)\.([a-z0-9]+)$) and SupportedInstanceConfigurations, documented as "all valid combinations of tenancy, platform type, and billing mode supported for the specific WorkSpace Instance type ... the complete set of configuration options available for this instance type", each element a SupportedInstanceConfiguration of BillingMode (HOURLY|MONTHLY), PlatformType (PlatformTypeEnum: Windows, Windows BYOL, Linux/UNIX, Ubuntu Pro Linux, Red Hat Enterprise Linux, Red Hat BYOL Linux, SUSE Linux) and Tenancy (SHARED|DEDICATED). The catalog's MEMBERSHIP is not modeled, so that part is recorded behavior only: the recording answers 200 with a fully populated InstanceTypes list of 597 rows for a single call, the first row being the catalogued type c5.12xlarge together with its complete cross product of supported BillingMode/PlatformType/Tenancy combinations (both billing modes x all seven platform types x both tenancies). MaxResults is modeled @range 1..600, so a catalog of this size is reportable on one page and a successful call must carry those rows.

Emulator: the replayed step returns HTTP 200 (status matches) with an InstanceTypes list that holds none of the recorded rows: the replay reports every expected element, $.InstanceTypes[0] through $.InstanceTypes[596], as `missing` — starting with $.InstanceTypes[0] (expected InstanceType c5.12xlarge with its SupportedInstanceConfigurations) — and reports no extra element at any index, i.e. the served list is empty while the recorded one has 597 entries. The operation is not a stub: services/service-com-amazonaws-workspacesinstances-eucmifrontendapiservice/src/ops/list_instance_types.rs projects crate::state::instance_type_catalog() through crate::state::paginate, narrowed by InstanceConfigurationFilter via InstanceTypeSpec::supports, with the default page size crate::state::DEFAULT_INSTANCE_TYPES_MAX_RESULTS = 600 — so the projection reaches the wire with nothing in it. Hypothesis: the catalog projection (family expansion over INSTANCE_TYPE_FAMILIES x published_sizes, the InstanceConfigurationFilter predicate, or the resume-point/page bound applied before it) yields an empty collection for an unqualified first-page call; neither the model nor the recording states which of those three empties it.

Why: a client calls ListInstanceTypes to discover which instance types it may launch a WorkSpace Instance on and which billing/platform/tenancy combination each supports. An empty list tells it the service supports no instance type at all, so instance-type selection, validation of a user's choice and any UI populated from this call come up blank; a paginating client also stops immediately because there is nothing to iterate. The member is @required, so the response is a well-formed but contentless answer rather than an error the client could retry or report.

Fix: the ListInstanceTypes handler and the catalog it projects in the workspaces-instances service crate — the handler's catalog/filter/pagination projection and the catalog data it reads (the instance-type catalog expansion and its row-level supports predicate) must yield the published WorkSpaces Instances catalog, each row carrying its instance type name and its complete set of supported configuration combinations, for a first-page call with no filter.

Traces: workspaces-instances-catalog-list-instance-types#task#1 (ListInstanceTypes, expected 200 / actual 200, $.InstanceTypes[0]..[596] all missing).

## Evidence
Fixture workspaces-instances-catalog-list-instance-types, step task#1, operation ListInstanceTypes, verdict mismatch.
Expected (recorded AWS response): HTTP 200 with InstanceTypes holding 597 InstanceTypeInfo rows; $.InstanceTypes[0] = {"InstanceType": "c5.12xlarge", "SupportedInstanceConfigurations": [{"BillingMode": "MONTHLY", "PlatformType": "Red Hat Enterprise Linux", "Tenancy": "DEDICATED"}, {"BillingMode": "HOURLY", "PlatformType": "Windows BYOL", "Tenancy": "SHARED"}, ... the complete BillingMode x PlatformType x Tenancy cross product ...]}.
Actual (emulator): HTTP 200, but the replay reports $.InstanceTypes[0] ... $.InstanceTypes[596] as `missing` — all 597 recorded rows absent, with no extra element reported at any index, so the served InstanceTypes list carries no entries.
No status or error-code divergence: the only divergence is the empty required payload. The response is not blocked by a stub (stub_path empty) and is not owned by an existing issue (owned_by empty); no open issue mentions workspaces-instances or this operation.

## Steps to Reproduce
1. Boot the emulator from this checkout and replay the wire fixture corpus (trace set simparity-wire-aws-v1).
2. Replay fixture `workspaces-instances-catalog-list-instance-types`, step `task#1`: a ListInstanceTypes call to the workspaces-instances endpoint (first page, no NextToken).
3. Compare the response body against the recording: the recorded response carries 597 InstanceTypeInfo rows beginning with c5.12xlarge and its full set of supported BillingMode/PlatformType/Tenancy combinations; the emulator answers 200 with an InstanceTypes list containing none of them.
4. Equivalently, call ListInstanceTypes with no InstanceConfigurationFilter, no MaxResults and no NextToken and observe that InstanceTypes comes back with no entries.
