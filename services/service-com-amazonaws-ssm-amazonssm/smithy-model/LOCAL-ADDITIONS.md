# Local additions to the Smithy model snapshot

`com-amazonaws-ssm-amazonssm.json` in this directory is a snapshot of the
published Systems Manager model and is kept EXACTLY as shipped: it is a
third-party artefact consumed at build time by `#[smithy_macros::smithy]`, so an
edit there would be invisible to a reader of the crate's source and lost on the
next refresh.

What the live service enforces for some members is not what the snapshot
declares: the `Filters` of the two Run Command history reads, the `Filters` of
the automation execution report, the `Type` of the compliance reads' filter, the
`Name` of a requirement a document declares,
`key` of the association listing's filter, and
the attribute
and the data type name a node summary groups its counts by. Those shapes are
declared in this crate's
own source instead, from the small overlay model `local-additions.json` beside
the snapshot, so the declaration is generated the same way every modelled shape
is — one member list, one set of constraint traits, no hand-written schema or
serializer. The same mechanism is used by
`services/service-com-amazonaws-xray-awsxray`
(`smithy-model/local-additions.json` +
`src/ops/types/update_trace_segment_destination_types.rs`), by
`services/service-com-amazonaws-ecrpublic-spencerfrontendservice` and by
`services/service-com-amazonaws-connectcampaigns-amazonconnectcampaignservice`,
whose overlay restates an operation input whose enforced constraint is not the
published one.

## `CommandFilter$key` — the value set the service accepts

- **What AWS does**: `ListCommands` and `ListCommandInvocations` accept a filter
  key naming the command itself or the managed node beside the five that name a
  property of a command, and a request naming a key outside the type is refused
  with the constraint clause `Member must satisfy enum value set: [CommandId,
  DocumentName, ExecutionStage, InvokedBefore, InstanceId, InvokedAfter,
  Status]` — the service's own statement of the values its filter-key type
  admits.
- **What the snapshot declares**: `com.amazonaws.ssm#CommandFilterKey` with
  `InvokedAfter`, `InvokedBefore`, `Status`, `ExecutionStage` and `DocumentName`
  only, so a request naming either identity would be refused as a value outside
  the type — reported as a second validation error beside the fault the request
  actually had — and the refusal of any other value would state a set short of
  what the service admits.
- **Where it is declared**: `src/ops/types/shared_types.rs` (`CommandFilter`,
  the structure both listings carry, whose `key` targets the type) and
  `src/ops/types/list_commands_types.rs` /
  `src/ops/types/list_command_invocations_types.rs` (the two inputs that carry
  the filter list, declared from the same overlay so the two reads can never
  admit two different sets). What each key NARROWS BY is the store's own
  (`src/state/commands.rs`: `CommandRecord::matches_filter` and
  `matches_invocation_filter`); the ORDER a refusal states the set in is not a
  property of the model and lives where every other value-set order of this
  service does, in `src/service/refusal.rs`.

## `CommandFilterList` — the length the service admits

- **What AWS does**: a listing narrowed by one filter per key the type declares
  is served, and the same key named twice is refused
  `Cannot specify duplicate filter <key>` — so the longest filter list the
  service takes is one entry per key, seven of them.
- **What the snapshot declares**: `smithy.api#length` `1..5`, which refuses a
  list the service serves.
- **Where it is declared**: the two inputs above, through the overlay's
  `CommandFilterList`. The one-filter-per-key rule the ceiling follows from is
  the handlers' own (`src/state/node_filters.rs`'s
  `duplicate_filter_key_rejection`, the service's one statement of that refusal,
  applied in
  both listings).

## `NodeAggregator$AttributeName` — the value set the service accepts

- **What AWS does**: `ListNodesSummary` groups its counts by a node attribute,
  and the attributes it admits include the three a node's EXTENSIONS are
  described by — `ExtensionStatus`, `ExtensionVersion` and `ExtensionId` —
  beside the eight the snapshot declares. A request naming a value outside the
  type is refused with the constraint clause
  `Member must satisfy enum value set: [PlatformVersion, AvailabilityZone,
  ResourceType, PlatformType, ExtensionStatus, AgentVersion, Region, SourceType,
  ExtensionVersion, ExtensionId, PlatformName]`, which is the service's own
  statement of the eleven values its attribute type admits. RECORDED BEHAVIOUR:
  corpus `simparity-behavioral-aws-v1`, unit
  `ssm.list-nodes-summary-invalid-aggregator-rejected`, where an `AttributeName`
  outside the set is refused with that eleven-value set.
- **What the snapshot declares**: `com.amazonaws.ssm#NodeAttributeName` with the
  eight attributes only, so a request naming one of the three extension
  attributes was refused as a value outside the type and the refusal of any
  other value stated a set short of what the service admits.
- **Where it is declared**: `src/ops/types/list_nodes_summary_types.rs` (the
  `NodeAggregator` the summary's input carries, at every nesting depth, since an
  aggregator refines another one with an aggregator of the same shape). The
  value catalogue the aggregation path reads the attribute from is
  `ADMITTED_NODE_ATTRIBUTE_NAMES`, beside it. Which attributes a node RECORDS a
  value for is the store's own (`src/state/node_summary.rs`'s
  `UNRECORDED_ATTRIBUTES`, beside the node listing's one reading of a node's
  attributes); the ORDER a refusal states the set in is not a property of the
  model and lives where every other value-set order of this service does, in
  `src/service/refusal.rs`.

A nested struct is validated against its OWN schema (a list element is written
with the struct's own `SCHEMA`), so restating that one structure is what moves
both halves of the member's behaviour: which values it admits, and which values
a refusal of it states.

## `AutomationExecutionFilter$Key` — the value set the service accepts

- **What AWS does**: `DescribeAutomationExecutions` accepts a filter key naming
  the instant a Change Manager change request is SCHEDULED for —
  `ScheduledTimeAfter` and `ScheduledTimeBefore` — beside the twelve the
  snapshot declares, and a request naming a key outside the type is refused with
  the constraint clause `Member must satisfy enum value set: [OpsItemId,
  TargetResourceGroup, ScheduledTimeAfter, AutomationSubtype, TagKey,
  ParentExecutionId, ExecutionStatus, StartTimeAfter, StartTimeBefore,
  CurrentAction, AutomationType, ExecutionId, DocumentNamePrefix,
  ScheduledTimeBefore]`, which is the service's own statement of the fourteen
  values its filter-key type admits. RECORDED BEHAVIOUR: corpus
  `simparity-wire-aws-v1`, fixture `ssm-automation-executions-filter-key-enum`
  step `task#3`, where a `Key` outside the set is refused with that fourteen-value
  set.
- **What the snapshot declares**: `com.amazonaws.ssm#AutomationExecutionFilterKey`
  with the twelve other keys only, so a request filtering by either scheduled-time
  key would be refused as a value outside the type and the refusal of any other
  value would state a set short of what the service admits.
- **Where it is declared**: `src/ops/types/describe_automation_executions_types.rs`
  (the report's input and the `AutomationExecutionFilter` it carries, whose `Key`
  targets the type). What each key NARROWS BY is the store's own
  (`src/state/automation/report.rs`: `AutomationExecutionRecord::matches_filter`
  and `automation_execution_filter_value_rejection`, which holds a scheduled-time
  value to the timestamp its member carries); the ORDER a refusal states the set
  in is not a property of the model and lives where every other value-set order of
  this service does, in `src/service/refusal.rs`.

## What else is in the overlay

## `NodeAggregator$TypeName` — the value set the service accepts

- **What AWS does**: `ListNodesSummary` counts a node data type, and the types it
  admits are the node itself and the EXTENSIONS a node carries. A request naming
  a value outside the type is refused with the constraint clause
  `Member must satisfy enum value set: [Instance, Extension]`, which is the
  service's own statement of the two values its data-type-name type admits.
  RECORDED BEHAVIOUR: corpus `simparity-wire-aws-v1`, fixture
  `ssm-list-nodes-summary-aggregator-type-name-enum` step `task#1`, where a
  `TypeName` outside the set is refused with that two-value set.
- **What the snapshot declares**: `com.amazonaws.ssm#NodeTypeName` with
  `Instance` alone, so an extension aggregator was refused as a value outside
  the type and the refusal of any other value stated a set short of what the
  service admits.
- **Where it is declared**: `src/ops/types/list_nodes_summary_types.rs`, with
  the aggregator above — one structure carries both members. The value
  catalogue the aggregation path reads the type name from is
  `ADMITTED_NODE_TYPE_NAMES`, beside it. WHICH data a type name counts is the
  store's own (`src/state/node_summary.rs`'s `UNRECORDED_TYPE_NAMES`, beside the
  attributes nothing records): no shape of this model carries a node's
  extensions, so an extension aggregation counts nothing instead of counting
  nodes under another type's name.

## `DocumentRequires$Name` — the expression the service applies

- **What AWS does**: the `Name` of a `Requires` entry addresses a document, and the
  expression the service publishes for it admits a name of up to 200 characters:
  `^[a-zA-Z0-9_\-.:/]{3,200}$`. A name outside it is refused with that expression quoted,
  and a name of 129 to 200 characters names a document — the create is then answered about
  the DOCUMENT (the sentence a read answers a miss with) rather than about the name.
  RECORDED BEHAVIOUR: corpus `simparity-wire-aws-v1`, fixture
  `create-document-requires-name-grammar`, steps `task#3` to `task#6`.
- **What the snapshot declares**: `com.amazonaws.ssm#DocumentARN` with
  `^[a-zA-Z0-9_\-.:/]{3,128}$`, so every name between 129 and 200 characters was refused as
  a value outside the expression, and the refusal of any other name quoted an expression the
  service does not publish.
- **Where it is declared**: `src/ops/types/shared_types.rs` (`DocumentRequires`, the
  structure a `DocumentRequiresList` element is, whose `Name` targets that shape). Which
  expression a REFUSAL of one quotes is not a property of the model and lives where every
  other published expression of this service does, in
  `src/service/refusal/stated_constraints.rs`; whether the document a requirement names
  EXISTS is the create's own (`src/state/documents.rs`'s `unresolved_requirement`).
- The overlay restates the three other shapes that structure's members target
  (`DocumentVersion`, `RequireType`, `DocumentVersionName`) exactly as the snapshot spells
  them, because a restated structure's targets have to resolve in the overlay it is declared
  from.

## `AssociationFilter$key` — the value set the service accepts

- **What AWS does**: `ListAssociations` accepts a filter key naming the step of a
  document a per-node execution reports under — `PluginName` — beside the nine
  the snapshot declares, and a request naming a key outside the type is refused
  with the constraint clause `Member must satisfy enum value set:
  [LastExecutedBefore, Name, AssociationName, InstanceId, CloudConnectorId,
  LastExecutedAfter, ResourceGroupName, AssociationId, PluginName,
  AssociationStatusName]`, which is the service's own statement of the ten values
  its filter-key type admits. RECORDED BEHAVIOUR: corpus `simparity-wire-aws-v1`,
  fixture `ssm-list-associations-filter-key-enum` step `task#2`, where a `key`
  outside the set is refused with that ten-value set.
- **What the snapshot declares**: `com.amazonaws.ssm#AssociationFilterKey` with
  the nine other keys only, so a request filtering by the plugin name would be
  refused as a value outside the type and the refusal of any other value would
  state a set short of what the service admits.
- **Where it is declared**: `src/ops/types/list_associations_types.rs` (the
  `AssociationFilter` the listing's input carries, whose `key` targets the type).
  The value catalogue the listing reads a key from is
  `ADMITTED_ASSOCIATION_FILTER_KEYS`, beside it. What each key NARROWS BY is the
  store's own (`src/state/associations.rs`: `AssociationRecord::matches_filter`,
  where a key naming an attribute no association carries admits none); the ORDER
  a refusal states the set in is not a property of the model and lives where
  every other value-set order of this service does, in
  `src/service/refusal.rs`.

## `ComplianceQueryOperatorType` — the spellings the service accepts

- **What AWS does**: the three compliance reads (`ListComplianceItems`,
  `ListComplianceSummaries`, `ListResourceComplianceSummaries`) accept the
  comparison a `ComplianceStringFilter` names under either spelling the service
  publishes for it: the upper-case value its enumerated type declares, and the
  NAME the documentation of that member lists — "The type of comparison that
  should be performed for the value: Equal, NotEqual, BeginWith, LessThan, or
  GreaterThan" (`ComplianceStringFilter$Type`). A filter naming `Equal` is
  served exactly as one naming `EQUAL` is, and a value that is neither spelling
  is refused with the whole accepted set stated. RECORDED BEHAVIOUR: corpus
  `simparity-behavioral-aws-v1`, unit
  `ssm.compliance-items-filter-type-outside-enum-rejected`, where `Equal`
  answers normally and an unknown comparison is refused naming the values the
  service accepts.
- **What the snapshot declares**: `com.amazonaws.ssm#ComplianceQueryOperatorType`
  with the five upper-case values only, so a filter naming any of the five
  documented names was refused as a value outside the type.
- **Where it is declared**: `src/ops/types/shared_types.rs`
  (`ComplianceStringFilter`, the structure all three reads carry, whose `Type`
  targets the type). Which comparison each spelling NAMES is the store's own
  (`src/state/compliance_items.rs`: `canonical_operator`, read before any item
  is compared, so a filter accepted under either spelling narrows by the same
  thing); the ORDER a refusal states the set in is not a property of the model
  and lives where every other value-set order of this service does, in
  `src/service/refusal.rs`.
- The overlay states the type in Smithy 2.0's `enum` form where the snapshot
  states it as a string carrying `smithy.api#enum`; that is a difference in the
  model's own dialect rather than in what the type admits, and
  `tests/all/compliance_filter_local_addition.rs` compares the two by the values
  they admit.

## `PatchComplianceMaxResults` — the page-size band the service enforces

- **What AWS does**: `DescribeInstancePatchStates` serves a `MaxResults` of 9 and refuses
  one of 51 with the constraint clause `Member must have value less than or equal to
  50`, so the band it holds that member to is 1..50. RECORDED BEHAVIOUR: corpus
  `simparity-wire-aws-v1`, fixture `ssm-instance-patch-states-max-results-range`, where a
  page size of 9 is answered normally and one of 51 is refused stating that ceiling.
- **What the snapshot declares**: `com.amazonaws.ssm#PatchComplianceMaxResults` with
  `smithy.api#range` `10..100`, which refuses a page size the service serves and admits one
  it refuses.
- **Where it is declared**: `src/ops/types/describe_instance_patch_states_types.rs` (that
  read's input, whose `MaxResults` targets the type), together with the node id list its
  `InstanceIds` targets, restated exactly as the snapshot spells it. The page a request is
  then served is the handler's own
  (`src/state/instance_patch_states.rs`: `named_instance_patch_state_page_size`, which
  reads the same band). The patch-group read and the patch listing keep the snapshot's own
  declaration of the type, because neither of them is what the recording covers.

## What else is in the overlay

Only the shapes those inputs' and that structure's members target, and only as
much of each as codegen reads — the filter structures and their members, the
filter values' length bounds, the command id's, the node id's expression, the
page sizes' ranges, the continuation token, the boolean the invocation listing's
`Details` targets, the two other enumerated types an aggregator's members target
and the list a nested aggregator sits in with its length bound and its element's
element name, all restated exactly as the snapshot spells them.

`tests/all/command_filter_local_additions.rs`,
`tests/all/node_attribute_local_addition.rs`,
`tests/all/automation_execution_filter_local_addition.rs`,
`tests/all/compliance_filter_local_addition.rs`,
`tests/all/association_filter_local_addition.rs`,
`tests/all/document_requires_local_addition.rs` and
`tests/all/instance_patch_states_page_size_local_addition.rs` pin both halves of
each: the
overlay against the snapshot, declaration for declaration, so a restatement that
drops a member, a bound or a value fails and only the divergences above are
allowed; and the wire, where every accepted value is used and a value outside
the set is refused stating the whole set (the execution report's wire half is
`tests/all/automation_boundary_refusal_wording.rs` and the association listing's
is `tests/all/association_targets_and_refusals.rs`). Every shape of the overlay
is pinned by exactly one of those suites, which each name the shapes the others
own, so a shape added to the overlay that no suite pins fails. If the snapshot is
ever refreshed with
those keys, that wider list, the three extension attributes, the extension
type name, the two scheduled-time filter keys, the plugin-name filter key, the
five comparison names or the wider document-name expression, the
suite that pins it fails —
and the local declaration should then
give way to the modelled shape.
