Issue-Source: trace-sweep-divergence
Issue-Trace: workspaces-instances-catalog-list-instance-types
Issue-Step: task#1
Issue-Severity: HIGH
Issue-Corpus: simparity-wire-aws-v1
Issue-Corpus-Kind: wire
Issue-Trace-Ids: workspaces-instances-catalog-list-instance-types
Issue-Shape-Id: com.amazonaws.workspacesinstances#EUCMIFrontendAPIService
Issue-Key: workspaces-instances|ListInstanceTypes|2xx->2xx|$.InstanceTypes[*]
Issue-Commit: 443b594ad1a5601e29898cdcbda2e6c2003e49f6

# workspaces-instances ListInstanceTypes answers 200 with no instance-type rows

> _Note: this issue was identified against the code base at commit `443b594ad1a5601e29898cdcbda2e6c2003e49f6`. If you are an issue fixer working on this, the code base you are currently working in can have drifted, so you might need to trace the issue back to the current code base._

## Operation
ListInstanceTypes

## Description
One cause.

Cause 1 of 1: ListInstanceTypes reports an empty instance-type catalog (fixture workspaces-instances-catalog-list-instance-types, step task#1).

AWS: ListInstanceTypes is the catalog read of Amazon WorkSpaces Instances. Smithy (services/service-com-amazonaws-workspacesinstances-eucmifrontendapiservice/smithy-model/com-amazonaws-workspacesinstances-eucmifrontendapiservice.json): ListInstanceTypesResponse$InstanceTypes -> InstanceTypes (list of InstanceTypeInfo) is @required; InstanceTypeInfo carries InstanceType (@length 1..64, @pattern ^([a-z0-9-]+)\.([a-z0-9]+)$) and SupportedInstanceConfigurations, documented as "all valid combinations of tenancy, platform type, and billing mode supported for the specific WorkSpace Instance type ... the complete set of configuration options"; SupportedInstanceConfiguration has BillingMode (BillingMode: MONTHLY|HOURLY), PlatformType (PlatformTypeEnum: Windows, Windows BYOL, Linux/UNIX, Ubuntu Pro Linux, Red Hat Enterprise Linux, Red Hat BYOL Linux, SUSE Linux) and Tenancy (InstanceConfigurationTenancyEnum: SHARED|DEDICATED). The op is @readonly and @paginated (inputToken NextToken, outputToken NextToken, pageSize MaxResults, items InstanceTypes) with MaxResults @range 1..600. The MEMBERSHIP of the catalog is recorded behavior only (the model enumerates no instance type): the recorded response for an unfiltered call answers HTTP 200 with a populated InstanceTypes list — in this recording 597 rows, name-ordered, the first being InstanceType "c5.12xlarge" with the complete 28-entry SupportedInstanceConfigurations set (7 platform types x 2 tenancies x 2 billing modes). The requirement is that every instance type the service publishes is reported, each with its complete configuration set; the specific row count and the specific names in this one recording are recorded values that fill that template, not the template itself.

Emulator: the emulator answers HTTP 200 (status matches, 200 -> 200) but the response carries no catalog rows at all. The replay reports every recorded element of the list as absent at its path — "$.InstanceTypes[0]: missing (expected {'InstanceType': 'c5.12xlarge', 'SupportedInstanceConfigurations': [...28 combinations...]})" and the same verdict for $.InstanceTypes[1] through $.InstanceTypes[596] — with nothing reported in their place and no unexpected members (no extra indices, no NextToken). That is a 200 whose @required InstanceTypes member is empty: the operation reports a catalog of zero instance types.

Why: a client calls ListInstanceTypes to discover which instance types it may launch a WorkSpace Instance on and which tenancy/platform/billing combinations each supports — it is the only published source of that set, and CreateWorkspaceInstance validates the chosen type against it. Against the emulator the client sees a service that supports no instance type at all, so instance-type pickers render empty, capability probes conclude the service is unusable in the Region, and any code that selects a type from this list before creating an instance cannot proceed. Paginating clients also see a terminating first page, so no retry or NextToken follow-up recovers the rows.

Fix: the catalog projection behind this operation — the ListInstanceTypes handler's read of the service's catalog data (services/service-com-amazonaws-workspacesinstances-eucmifrontendapiservice/src/ops/list_instance_types.rs, which pages crate::state::instance_type_catalog()) and that catalog's construction in the service's state (services/service-com-amazonaws-workspacesinstances-eucmifrontendapiservice/src/state.rs: instance_type_catalog() expanding INSTANCE_TYPE_FAMILIES through published_sizes(), whose size ladder is read from the EC2 crate's INSTANCE_TYPE_VALUES, filtered by is_bare_metal_size/is_modelled_size). The handler itself is written and the family table is populated, so the operation must come to report a non-empty, name-ordered catalog with each row's complete SupportedInstanceConfigurations cross product. Hypothesis: the family-to-size expansion yields no size for any declared family (so the OnceLock catalog initializes empty and the first page is empty with no token), rather than the handler, the filter or the pagination dropping rows — neither the model nor the recording states this, and it should be confirmed by checking what published_sizes() yields for a declared family before changing the paging code.

Traces: workspaces-instances-catalog-list-instance-types#task#1 (the one cluster; affected_count 1).

## Evidence
Fixture workspaces-instances-catalog-list-instance-types, step task#1, operation ListInstanceTypes, service workspaces-instances, verdict mismatch.

Expected (recorded AWS response): HTTP 200 with InstanceTypes populated — 597 name-ordered InstanceTypeInfo rows, $.InstanceTypes[0] = {'InstanceType': 'c5.12xlarge', 'SupportedInstanceConfigurations': [{'BillingMode': 'MONTHLY', 'PlatformType': 'Red Hat Enterprise Linux', 'Tenancy': 'DEDICATED'}, {'BillingMode': 'HOURLY', 'PlatformType': 'Windows BYOL', 'Tenancy': 'SHARED'}, ... the complete 7 platform x 2 tenancy x 2 billing-mode set]}.

Actual (emulator): HTTP 200, but no rows. Replay detail: "$.InstanceTypes[0]: missing (expected {'InstanceType': 'c5.12xlarge', 'SupportedInstanceConfigurations': [...]})"; the divergence cluster keys are exactly $.InstanceTypes[0] .. $.InstanceTypes[596] — every recorded index absent, no extra index and no NextToken reported, i.e. the @required InstanceTypes list came back empty.

Status matches (200 vs 200); the divergence is entirely the missing body content. No stub_path and no owning issue: stub_path "", owned_by [].

## Steps to Reproduce
1. Boot the emulator from this checkout and replay fixture workspaces-instances-catalog-list-instance-types, step task#1 (POST to the workspaces-instances endpoint invoking ListInstanceTypes with no InstanceConfigurationFilter and no NextToken).
2. Observe the response is HTTP 200 but its InstanceTypes member carries no InstanceTypeInfo rows, while the recorded response carries the whole name-ordered catalog beginning with InstanceType c5.12xlarge and its 28 SupportedInstanceConfigurations.
3. Equivalently, call ListInstanceTypes with MaxResults at the modelled maximum (600): the first page is still empty and no NextToken is minted, so no follow-up page recovers the catalog.
