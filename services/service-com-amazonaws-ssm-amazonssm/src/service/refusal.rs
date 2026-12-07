// SPDX-License-Identifier: CC0-1.0

//! The WORDS of this service's boundary refusal: how the modelled constraints one request
//! broke become the `message` its `ValidationException` carries.
//!
//! [`crate::service`] owns the SEAMS — which refusal is answered where — and this module
//! owns the sentence, so one request cannot be refused in two voices.
//!
//! Almost all of that sentence is the framework's own, and deliberately so: the envelope,
//! the member paths, the requirement clauses and the value each clause quotes are rendered
//! by `aws_smithy_schema_server`, the one writer of that sentence. Four things about a
//! refusal of this service are NOT the framework's, and are stated here as rules over every
//! operation rather than as cases keyed on one recorded request (three more, about WHICH
//! constraints a clause is stated over and HOW a `@pattern` is quoted, are
//! [`stated_constraints`]'s):
//!
//! 1. THE ORDER an enumerated type's value set is listed in. A refusal of a value outside
//!    an enumerated type names the values that type admits, and this service lists them in
//!    the order its own hash table enumerates them — ascending string-hash bucket, with two
//!    values that share a bucket read later-declared first — which
//!    `service_common::validation_message::in_hashed_enum_order` is this emulator's one
//!    statement of. It is computed from the values themselves, so it belongs to the
//!    enumerated TYPE: every member of every operation carrying one enum is listed alike,
//!    and a type the model gains needs no row here. Recorded behaviour pins it on four of
//!    this service's types, two of which the model declares in another order
//!    (`InventoryQueryOperatorType`, declared `Equal, NotEqual, BeginWith, LessThan,
//!    GreaterThan, Exists`, is listed `NotEqual, BeginWith, Equal, LessThan, GreaterThan,
//!    Exists`). A type whose listing the service PUBLISHES in an order that derivation does
//!    not produce is stated as the data it is ([`LISTED_VALUE_ORDERS`]), for the same reason
//!    rule 2 states a value set as data: the sequence is fixed text of the message, and it
//!    belongs to the type, so one row covers every member and every operation carrying it.
//! 2. WHICH VALUES that set holds. The set a refusal lists is the set the live service
//!    ACCEPTS, which for two of this service's enumerated types — the OpsItem filter key and
//!    the OpsItem status — is larger than this checkout's model declares: the model is behind
//!    the service, and a caller reads that list to pick a legal value. [`ACCEPTED_VALUE_SETS`] is that data,
//!    one row per type, recognised by the value set the violation carries so the row is
//!    found wherever the type appears. Which values a member ADMITS is NOT changed here, and
//!    cannot be from here: admission is the `@enum` constraint of the generated schema the
//!    member is validated against, which codegen builds from this crate's model and the
//!    framework's own walk enforces before any handler or wrapper of this crate runs — so a
//!    key no model of this crate declares stays refused. A type whose values the live
//!    service ACCEPTS is therefore declared in the model rather than widened here, which is
//!    what the command filter key and the attribute a node summary groups by each needed:
//!    the overlay beside the published snapshot (`smithy-model/LOCAL-ADDITIONS.md`) declares
//!    both types in full, which moves admission and the listed set together and leaves this
//!    rule with no row for either.
//! 3. WHETHER THE CLAUSE QUOTES THE VALUE. A clause of this service quotes the value it
//!    refused — `Value '<value>' at '<member path>' …` — except in the operations whose
//!    recorded refusals state none, which are listed in [`VALUELESS_OPERATIONS`] and report
//!    the member and the requirement alone (`Value at '<member path>' …`). The decision
//!    belongs to the OPERATION: the same `Contains` is withheld by the managed-node
//!    describe and quoted back by the inventory read, and in one of those operations a
//!    value outside an enumerated type, an absent member and a number above its maximum are
//!    all stated without a value. One of them words a REQUIREMENT of its own as well: the tag
//!    WRITE judges the KIND of resource it addresses itself, so a type outside the set it
//!    admits is stated as no resource type rather than against the schema's value set
//!    ([`stated_in_the_operations_own_words`]).
//!
//! 4. WHICH CONSTRAINTS of a member a refusal states, and WHICH EXPRESSION a
//!    regular-expression clause names. A clause names the expression the live service
//!    PUBLISHES for the member's shape, and a value outside SEVERAL constraints of one member
//!    is stated against each of them rather than against the first — including the
//!    constraints the live service enforces that this checkout's model does not declare.
//!    Both halves are [`stated_constraints`]'s, whose header states them in full, so one
//!    reading of an anchor and one statement of a shape's constraint set serve every clause.
//!
//! The fifth difference is not a wording rule but a reading one: the value a clause quotes
//! is the value the CALLER SUBMITTED. Two halves of that value no violation carries. The
//! value a clause stated at a COLLECTION member quotes is the collection itself — the
//! framework's walk has only its size (`<n> items`), which is not a
//! value any caller sent — and the value a clause about a LONG scalar quotes is the whole of
//! it, where that walk stored its own elision (a prefix and the byte count it stands for),
//! which is text this service never emits. Both come from the echo the shared walk collects
//! beside each violation (`service_common::validation`), so
//! [`validation_refusal_quoting_collections`] is the entry point [`crate::service`]'s
//! per-operation wrapper words a refusal with, and
//! `service_common::validation_message`'s `quoting_the_submitted_collection` and
//! `quoting_the_whole_submitted_value` are the one
//! statement of each restoring rule. Nothing else about a clause is restored: a value the
//! framework WITHHELD stays withheld, whatever the echo holds — a `@sensitive` member's value
//! is not a value a message of this service states.
//!
//! The same reading of the request answers the other two things no violation carries: the
//! VALUES the request submitted, which rule 4's constraint sets are applied to
//! ([`stated_constraints::restating_the_stated_sets`]), and the COLLECTION a clause grouped
//! at a collection member quotes ([`Submitted`], collected once per refused request). The
//! refusal path that has no modelled operation to read the request against states the same
//! sets over the value each violation itself carries.
//!
//! One refusal does not come from that envelope at all: an operation that validates a
//! member ITSELF, ahead of the schema's own clause, answers its own sentence for it
//! ([`service_worded_refusal`]). `CreateAssociationBatch` is the one such operation
//! recorded here — a batch entry's document NAME is judged by State Manager rather than
//! reported as a shape-level constraint failure — so the whole refusal is that sentence,
//! never half in one voice and half in the other. The SHAPE-level counterpart of that rule
//! is [`target_map_value_refusal`]: a value of a `TargetMap` is judged by its shape
//! wherever that map is carried, so one sentence naming the shape and its whole band stands
//! for every operation that takes one.

pub(crate) mod stated_constraints;
mod unapplied_patterns;

pub(super) use unapplied_patterns::refusing_violations;

use std::collections::HashMap;

use ::aws_smithy_runtime_api::http::Request as RtRequest;
use ::aws_smithy_schema::Schema;
use ::aws_smithy_schema_server::constraints::{Violation, ViolationKind};
use ::service_common::validation::SubmittedEcho;
use ::service_common::validation_message::{
    aws_validation_refusal_over_elements_stating, in_hashed_enum_order, in_stated_enum_order,
    quoting_the_submitted_collection, quoting_the_whole_submitted_value, stated_enum_value_set,
    StatedEnumValueSets,
};
use ::smithy_server_runtime::{
    DeserializableStruct, Operation, Refusal, Refused, ServerHttpProtocol,
};

/// `com.amazonaws.ssm#OpsItemFilterKey` as this checkout's model declares it
/// (`smithy_query(query="shape",shape="OpsItemFilterKey")`): 37 values.
const OPS_ITEM_FILTER_KEY_DECLARED: &[&str] = &[
    "Status",
    "CreatedBy",
    "Source",
    "Priority",
    "Title",
    "OpsItemId",
    "CreatedTime",
    "LastModifiedTime",
    "ActualStartTime",
    "ActualEndTime",
    "PlannedStartTime",
    "PlannedEndTime",
    "OperationalData",
    "OperationalDataKey",
    "OperationalDataValue",
    "ResourceId",
    "AutomationId",
    "Category",
    "Severity",
    "OpsItemType",
    "AccessRequestByRequesterArn",
    "AccessRequestByRequesterId",
    "AccessRequestByApproverArn",
    "AccessRequestByApproverId",
    "AccessRequestBySourceAccountId",
    "AccessRequestBySourceOpsItemId",
    "AccessRequestBySourceRegion",
    "AccessRequestByIsReplica",
    "AccessRequestByTargetResourceId",
    "ChangeRequestByRequesterArn",
    "ChangeRequestByRequesterName",
    "ChangeRequestByApproverArn",
    "ChangeRequestByApproverName",
    "ChangeRequestByTemplate",
    "ChangeRequestByTargetsResourceGroup",
    "InsightByType",
    "AccountId",
];

/// The `OpsItemFilterKey` values the live service accepts: the 37 the model declares, then
/// the five it does not — the Identity Center instance an access request is approved
/// through, the organization and organizational unit an OpsItem belongs to, and the two
/// halves of its assignee (recorded behaviour — fixture
/// `ssm-describe-ops-items-filter-paths` step `task#2`, where `DescribeOpsItems` with an
/// unknown `key` is refused with a 42-value set).
const OPS_ITEM_FILTER_KEY_ACCEPTED: &[&str] = &[
    "Status",
    "CreatedBy",
    "Source",
    "Priority",
    "Title",
    "OpsItemId",
    "CreatedTime",
    "LastModifiedTime",
    "ActualStartTime",
    "ActualEndTime",
    "PlannedStartTime",
    "PlannedEndTime",
    "OperationalData",
    "OperationalDataKey",
    "OperationalDataValue",
    "ResourceId",
    "AutomationId",
    "Category",
    "Severity",
    "OpsItemType",
    "AccessRequestByRequesterArn",
    "AccessRequestByRequesterId",
    "AccessRequestByApproverArn",
    "AccessRequestByApproverId",
    "AccessRequestBySourceAccountId",
    "AccessRequestBySourceOpsItemId",
    "AccessRequestBySourceRegion",
    "AccessRequestByIsReplica",
    "AccessRequestByTargetResourceId",
    "ChangeRequestByRequesterArn",
    "ChangeRequestByRequesterName",
    "ChangeRequestByApproverArn",
    "ChangeRequestByApproverName",
    "ChangeRequestByTemplate",
    "ChangeRequestByTargetsResourceGroup",
    "InsightByType",
    "AccountId",
    "IdcInstanceArn",
    "OrganizationId",
    "OrganizationalUnitId",
    "AssigneeType",
    "AssigneeId",
];

/// `com.amazonaws.ssm#OpsItemStatus` as this checkout's model declares it
/// (`smithy_query(query="shape",shape="OpsItemStatus")`): 20 values.
const OPS_ITEM_STATUS_DECLARED: &[&str] = &[
    "Open",
    "InProgress",
    "Resolved",
    "Pending",
    "TimedOut",
    "Cancelling",
    "Cancelled",
    "Failed",
    "CompletedWithSuccess",
    "CompletedWithFailure",
    "Scheduled",
    "RunbookInProgress",
    "PendingChangeCalendarOverride",
    "ChangeCalendarOverrideApproved",
    "ChangeCalendarOverrideRejected",
    "PendingApproval",
    "Approved",
    "Revoked",
    "Rejected",
    "Closed",
];

/// The `OpsItemStatus` values the live service accepts: the 20 the model declares, then the
/// three it does not — the Change Manager review states an approval can still be asked for
/// (`Unapproved`) and the two a review reaches after the change was already made
/// (`ApprovedInRetrospect`, `RejectedInRetrospect`) — recorded behaviour, fixture
/// `ssm-update-opsitem-status-enum-rejected` step `task#2`, where `UpdateOpsItem` with a
/// `Status` outside the type is refused with a 23-value set.
///
/// This row moves the LISTED set alone, and deliberately so: of the two things rule 2
/// distinguishes, only the listing is recorded here. Every unit that carries one of the three
/// is itself a REFUSAL, so nothing recorded shows the service SERVING a request that moves an
/// OpsItem to one of them, and ADMITTING a value is the generated schema's `@enum` rather
/// than anything this module can reach. Moving admission means declaring the type in the
/// overlay beside the snapshot (`smithy-model/LOCAL-ADDITIONS.md`), which restates the whole
/// closure of `UpdateOpsItemRequest` and should be done when a recording shows one of the
/// three being served — the test that pins this row
/// (`tests/all/opscenter_refusal_wording.rs`) asserts the three stay refused meanwhile, so
/// the gap between what the sentence lists and what the member admits is visible rather than
/// implied.
const OPS_ITEM_STATUS_ACCEPTED: &[&str] = &[
    "Open",
    "InProgress",
    "Resolved",
    "Pending",
    "TimedOut",
    "Cancelling",
    "Cancelled",
    "Failed",
    "CompletedWithSuccess",
    "CompletedWithFailure",
    "Scheduled",
    "RunbookInProgress",
    "PendingChangeCalendarOverride",
    "ChangeCalendarOverrideApproved",
    "ChangeCalendarOverrideRejected",
    "PendingApproval",
    "Approved",
    "Revoked",
    "Rejected",
    "Closed",
    "Unapproved",
    "ApprovedInRetrospect",
    "RejectedInRetrospect",
];

/// Every enumerated type of this service whose ACCEPTED value set is larger than this
/// checkout's model declares: the values as the model declares them, and the values the
/// service accepts.
///
/// A row is found by the value set the violation carries, matched as a SET
/// (`service_common::validation_message::stated_enum_value_set`), so one row covers every
/// member of every operation that targets that type. A type the model declares in full has
/// no row: its refusal lists exactly what the model declares — which includes the comparison
/// a compliance filter names, whose two spellings the overlay beside the snapshot declares
/// together and whose refusal therefore lists both.
const ACCEPTED_VALUE_SETS: &StatedEnumValueSets<'static> = &[
    (OPS_ITEM_FILTER_KEY_DECLARED, OPS_ITEM_FILTER_KEY_ACCEPTED),
    (OPS_ITEM_STATUS_DECLARED, OPS_ITEM_STATUS_ACCEPTED),
];

/// `com.amazonaws.ssm#OperatingSystem` as this checkout's model declares it
/// (`smithy_query(query="shape",shape="OperatingSystem")`): 15 values.
const OPERATING_SYSTEM_DECLARED: &[&str] = &[
    "WINDOWS",
    "AMAZON_LINUX",
    "AMAZON_LINUX_2",
    "AMAZON_LINUX_2022",
    "UBUNTU",
    "REDHAT_ENTERPRISE_LINUX",
    "SUSE",
    "CENTOS",
    "ORACLE_LINUX",
    "DEBIAN",
    "MACOS",
    "RASPBIAN",
    "ROCKY_LINUX",
    "ALMA_LINUX",
    "AMAZON_LINUX_2023",
];

/// The order the live service LISTS those 15 values in when it refuses a value outside the
/// type (recorded behaviour of every patch-baseline operation carrying an
/// `OperatingSystem`): the sequence is fixed text of the message, so it is stated here as
/// the data it is rather than derived.
///
/// The derivation rule 1 applies to every other enumerated type of this service agrees with
/// this sequence on 13 of the 15 and transposes the two values whose string hashes share a
/// bucket, which no derivation from the values themselves can settle — the chain order of a
/// collision is a property of the table the service built, not of the values — so the
/// published sequence is what a caller is handed.
const OPERATING_SYSTEM_LISTED: &[&str] = &[
    "RASPBIAN",
    "WINDOWS",
    "AMAZON_LINUX_2022",
    "AMAZON_LINUX_2023",
    "UBUNTU",
    "ROCKY_LINUX",
    "REDHAT_ENTERPRISE_LINUX",
    "CENTOS",
    "AMAZON_LINUX_2",
    "MACOS",
    "ORACLE_LINUX",
    "SUSE",
    "ALMA_LINUX",
    "DEBIAN",
    "AMAZON_LINUX",
];

/// Every enumerated type of this service whose LISTING ORDER is published rather than
/// derived: the values as the model declares them, and the values in the order a refusal
/// lists them.
///
/// A row is found by the value set the violation carries, matched as a SET (the same
/// reading [`ACCEPTED_VALUE_SETS`] rows are found by), so one row covers every member of
/// every operation that targets that type. A type with no row is listed in the order
/// rule 1 derives ([`in_hashed_enum_order`]), which is every other type of this model.
const LISTED_VALUE_ORDERS: &StatedEnumValueSets<'static> =
    &[(OPERATING_SYSTEM_DECLARED, OPERATING_SYSTEM_LISTED)];

/// The OPERATIONS whose boundary refusal states NO value — the member it was about and the
/// requirement it broke, and nothing of what the caller sent.
///
/// Recorded behaviour of this service, and recorded for every member and every constraint
/// class of each of them:
///
/// * `DescribeSessions` — fixture
///   `ssm-sshp-traj-session-manager-ssh-document-and-state-mistakes`, step `task#3` (a
///   `State` outside `SessionState`) and step `task#4` (the same member absent), both
///   stated `Value at 'state' …`.
/// * `DescribeInstanceProperties` — fixture `ssm-w22n-traj-instance-properties-route`,
///   step `task#1` (an `Operator` outside its enumerated type, stated
///   `Value at 'filtersWithOperator.1.member.operator' …`) and step `task#6` (a
///   `MaxResults` above its `@range` maximum, stated `Value at 'maxResults' …`).
/// * `DescribeInstanceInformation` — fixture
///   `ssm-w22n-traj-filter-combination-mistakes`, step `task#4` (a filter's `Values` list
///   shorter than its `@length` minimum, stated
///   `Value at 'filters.1.member.values' …`), so the node describe withholds the value its
///   sibling property describe withholds too.
/// * `StartExecutionPreview` — fixtures `ssm-execution-preview-automation-workflow`, step
///   `task#4`, and `ssm-execution-preview-invalid-document-error`, step `task#1` (a
///   `DocumentVersion` outside its expression AND over the length the service holds one to,
///   and a `DocumentName` outside the expression the service publishes for it), each clause
///   stated `Value at '<member>' …`.
/// * `ListOpsItemEvents` — fixtures `ssm-opsitem-read-apis-on-unknown-id`, step `task#3` (an
///   `Operator` outside `OpsItemEventFilterOperator`, stated
///   `Value at 'filters.1.member.operator' …`) and `ssm-ops-item-events-error-paths`, step
///   `task#1` (a filter VALUE outside what an OpsItem id may be, stated at the values member
///   with no value either).
/// * `DescribeAutomationStepExecutions` — fixture
///   `ssm-automation-signal-stopstep-and-invalid-filter-error`, step `task#5` (a filter
///   `Key` outside `StepExecutionFilterKey`, stated
///   `Value at 'filters.1.member.key' …`).
/// * `DescribeMaintenanceWindowsForTarget` — unit
///   `ssm.describe-maintenance-windows-for-target-rejects-invalid-resource-type` (a
///   `ResourceType` outside `MaintenanceWindowResourceType`, stated
///   `Value at 'resourceType' …` over the same value set every other member of that type is
///   refused against).
/// * `StartSession` — fixture
///   `ssm-sshp-traj-session-manager-ssh-document-and-state-mistakes`, step `task#2` (a
///   `Target` outside the expression the service publishes for that parameter, stated
///   `Value at 'target' …`), so the session START withholds the value the session reports
///   withhold too.
/// * `CreateOpsItem` — unit
///   `events__ssm.create-ops-item-priority-above-five-rejected-and-emits-no-create-event` (a
///   `Priority` above the `@range` maximum its modelled type carries, stated
///   `Value at 'priority' failed to satisfy constraint: Member must have value less than or
///   equal to 5`), so the OpsItem OPEN withholds the value, over the numeric constraint class
///   as the operations above withhold it over an enumerated type, an absent member and a
///   length.
/// * The nine MAINTENANCE WINDOW operations below, each recorded in corpus
///   `simparity-wire-aws-v1` and each over a member of its own: the window a
///   `CreateMaintenanceWindow` names (`ssm-maintenance-window-name-length-bounds` step
///   `task#1`, stated `Value at 'name' …`, and `ssm-maintenance-window-schedule-length-bound`
///   for its `Schedule`), the window a `DeleteMaintenanceWindow` addresses
///   (`ssm-delete-maintenance-window-id-pattern-and-legal-neighbour` step `task#2`), the task
///   a `DeregisterTaskFromMaintenanceWindow` removes (`maintenance-window-task-id-pattern`
///   step `task#6`), the target a `DeregisterTargetFromMaintenanceWindow` removes
///   (`ssm-deregister-window-target-id-fixed-length` step `task#3`), the execution a
///   `CancelMaintenanceWindowExecution` stops
///   (`ssm-cancel-maintenance-window-execution-id-length-bounds` step `task#2`), the
///   invocation a `GetMaintenanceWindowExecutionTaskInvocation` reads
///   (`ssm-maintenance-window-invocation-id-pattern` step `task#1`), the filter values a
///   `DescribeMaintenanceWindowExecutionTaskInvocations` narrows by
///   (`ssm-describe-task-invocations-filter-value-length-bounds` step `task#3`, a clause
///   stated at the collection member with no collection quoted either), the document version
///   a `RegisterTaskWithMaintenanceWindow` registers
///   (`ssm-maintenance-window-automation-task-document-version-grammar` step `task#6`) and
///   the page size a `DescribeMaintenanceWindowSchedule` asks for
///   (`ssm-maintenance-window-schedule-max-results-floor` step `task#3`, stated
///   `Value at 'maxResults' …`). The one maintenance-window read recorded BEFORE them is
///   stated the same way (`DescribeMaintenanceWindowsForTarget`, above).
/// * The four operations below, each recorded in corpus `simparity-wire-aws-v1` and each
///   over a member of its own: the preview a `GetExecutionPreview` reads
///   (`ssm-get-execution-preview-id-length-bounds` step `task#4`, stated
///   `Value at 'executionPreviewId' …` for the expression and the length alike), the keys a
///   `RemoveTagsFromResource` removes (`ssm-remove-document-tags-unicode-and-space-keys`
///   step `task#2`, a clause stated at the collection member with no collection quoted
///   either), the session a `ResumeSession` reopens (`ssm-resume-session-id-length-bound`
///   step `task#2`) and the version an `UpdateDocumentDefaultVersion` promotes
///   (`ssm-update-document-default-version-number-grammar` step `task#6`), beside the sibling
///   tag WRITE below.
/// * The tags an `AddTagsToResource` writes, recorded in corpus
///   `simparity-behavioral-aws-v1` over every constraint class of that member: units
///   `ssm.add-tags-key-outside-tag-charset-rejected`,
///   `ssm.add-tags-value-outside-character-set-rejected`,
///   `ssm.add-tags-to-parameter-key-length-bounds-rejected` and
///   `ssm.add-tags-to-parameter-value-over-256-rejected`, where a key outside the tag
///   character set, a value outside it, a key short of its floor and a value past its
///   ceiling are each stated `Value at 'tags.<n>.member.key' …` — so the tag WRITE withholds
///   the value the tag REMOVE withholds too, and the decision belongs to the pair of tag
///   operations rather than to the `Tag` shape they carry (a `PutParameter` carrying the
///   same shape quotes it).
/// * The three AUTOMATION entry points below, each recorded in corpus
///   `simparity-wire-aws-v1` and each over a member of its own: the idempotency token a
///   `StartAutomationExecution` carries (`ssm-automation-client-token-fixed-length` step
///   `task#3`, where a token short of the length its shape fixes and outside the UUID
///   expression is refused with BOTH clauses stated `Value at 'clientToken' …`), the stop
///   `Type` a `StopAutomationExecution` names (`ssm-automation-stop-type-enum` step
///   `task#4`, a value outside its enumerated type stated `Value at 'type' …`) and the
///   filter `Key` a `DescribeAutomationExecutions` narrows by
///   (`ssm-automation-executions-filter-key-enum` step `task#3`, stated
///   `Value at 'filters.1.member.key' …`), so the execution report withholds the value the
///   sibling step report (`DescribeAutomationStepExecutions`, above) withholds too.
///
/// * The four OPSCENTER operations below, each recorded in corpus `simparity-wire-aws-v1`
///   and each over a member of its own: the OpsItem an `OpsItemArn` addresses
///   (`ssm-ops-item-get-by-arn-account-segment` step `task#2` and
///   `ssm-opsitem-arn-length-bounds` step `task#3`, a `GetOpsItem` whose `OpsItemArn` is
///   outside the expression the service publishes for it, stated
///   `Value at 'opsItemArn' …`), the status an `UpdateOpsItem` moves an OpsItem to
///   (`ssm-update-opsitem-status-enum-rejected` step `task#2`, a value outside
///   `OpsItemStatus` stated `Value at 'status' …`), the OpsItem an
///   `AssociateOpsItemRelatedItem` attaches a resource to
///   (`ssm-ops-item-related-item-ops-item-id-grammar` step `task#3`, an `OpsItemId` outside
///   its expression stated `Value at 'opsItemId' …`) and the filter a
///   `ListOpsItemRelatedItems` narrows by
///   (`ssm-list-ops-item-related-items-filter-key-enum` step `task#6`, a `Key` outside its
///   enumerated type stated `Value at 'filters.1.member.key' …`) — so the OpsItem READ, the
///   OpsItem EDIT and the two RELATED-ITEM operations withhold the value the OpsItem OPEN
///   and the OpsItem EVENT report withhold too, over an expression, an enumerated type and
///   an ARN alike.
/// * The five operations below, each recorded in corpus `simparity-wire-aws-v1` and each
///   over a member of its own: the `Requires` entry a `CreateDocument` declares
///   (`create-document-requires-name-grammar` step `task#3`, a `Name` outside the expression
///   the service publishes stated `Value at 'requires.1.member.name' …`), the target a
///   `GetConnectionStatus` reports on (`ssm-connection-status-target-length-bounds` step
///   `task#2`, an empty `Target` stated `Value at 'target' …` for the floor and the
///   expression alike), the page size a `DescribeDocumentPermission` asks for
///   (`ssm-document-permission-max-results-range` step `task#4`, stated
///   `Value at 'maxResults' …`), the account list a `ModifyDocumentPermission` withdraws a
///   share from (`ssm-document-permission-remove-list-bound` step `task#4`, a list past its
///   modelled ceiling stated `Value at 'accountIdsToRemove' …` with no collection quoted
///   either) and the filter list a `ListDocuments` narrows by
///   (`ssm-list-documents-filters-count-bound` step `task#4`, stated `Value at 'filters' …`
///   with no collection quoted either) — so the document plane's listing, sharing and
///   create withhold the value the tag write and the session plane withhold too.
///
/// So the decision belongs to the OPERATION rather than to one member, one list position
/// or one constraint class — and every OTHER operation quotes the value the framework
/// recorded: the same `Contains` is withheld by the managed-node describe and quoted back
/// by `GetInventory` (fixture `ssm-w22n-traj-inventory-filter-mistakes`), the keys
/// `ListCloudConnectors`, `ListCommandInvocations` and `DescribeOpsItems` refuse are quoted
/// too, and so is the `ResourceType` the REGISTER of a window's target refuses, beside the
/// read of windows for a target that withholds it.
const VALUELESS_OPERATIONS: &[&str] = &[
    "StartAutomationExecution",
    "StopAutomationExecution",
    "DescribeAutomationExecutions",
    "DescribeSessions",
    "DescribeInstanceInformation",
    "DescribeInstanceProperties",
    "StartExecutionPreview",
    "ListOpsItemEvents",
    "DescribeAutomationStepExecutions",
    "DescribeMaintenanceWindowsForTarget",
    "StartSession",
    "CreateOpsItem",
    "CreateMaintenanceWindow",
    "DeleteMaintenanceWindow",
    "DeregisterTaskFromMaintenanceWindow",
    "DeregisterTargetFromMaintenanceWindow",
    "CancelMaintenanceWindowExecution",
    "GetMaintenanceWindowExecutionTaskInvocation",
    "DescribeMaintenanceWindowExecutionTaskInvocations",
    "RegisterTaskWithMaintenanceWindow",
    "DescribeMaintenanceWindowSchedule",
    "GetExecutionPreview",
    "RemoveTagsFromResource",
    "ResumeSession",
    "UpdateDocumentDefaultVersion",
    "AddTagsToResource",
    "GetOpsItem",
    "UpdateOpsItem",
    "AssociateOpsItemRelatedItem",
    "ListOpsItemRelatedItems",
    "CreateDocument",
    "GetConnectionStatus",
    "DescribeDocumentPermission",
    "ModifyDocumentPermission",
    "ListDocuments",
];

/// Whether the clauses of a refusal of `operation` state no value: it is one of
/// [`VALUELESS_OPERATIONS`]. `None` — a refusal that named no modelled operation at all —
/// quotes the value, which is what every operation but those does.
fn states_no_value(operation: Option<&str>) -> bool {
    operation.is_some_and(|operation| VALUELESS_OPERATIONS.contains(&operation))
}

/// The operations of [`VALUELESS_OPERATIONS`] whose clause stated at a COLLECTION member
/// still quotes the collection the request carried.
///
/// Withholding the value and quoting the COLLECTION a grouped clause is stated at are two
/// decisions, and an operation can take them differently: the value half of a clause about a
/// member is what rule 3 withholds, while a grouped clause's value is the whole collection
/// the elements belong to — a different thing from the element that broke the set.
///
/// RECORDED BEHAVIOUR (corpus `simparity-behavioral-aws-v1`, check
/// `ssm.modify-document-permission-validation-rejected`): a `ModifyDocumentPermission` whose
/// `AccountIdsToAdd` carries a value that is no account id is refused
/// `1 validation error detected: Value '[123]' at 'accountIdsToAdd' failed to satisfy
/// constraint: Member must satisfy constraint: [ … ]` — the collection QUOTED — while the same
/// operation's clause about the account list's own `@length` states no value at all (corpus
/// `simparity-wire-aws-v1`, fixture `ssm-document-permission-remove-list-bound` step `task#4`,
/// which is why the operation is in the list above).
const COLLECTION_QUOTING_OPERATIONS: &[&str] = &["ModifyDocumentPermission"];

/// Whether a clause of a refusal of `operation` stated at a collection member quotes that
/// collection even though the operation's other clauses state no value
/// ([`COLLECTION_QUOTING_OPERATIONS`]).
fn quotes_its_collections(operation: Option<&str>) -> bool {
    operation.is_some_and(|operation| COLLECTION_QUOTING_OPERATIONS.contains(&operation))
}

/// `violation` as this service states it: the accepted value set in place of the declared
/// one (rule 2), listed in this service's order (rule 1), with the value half dropped where
/// the operation states none (rule 3).
///
/// The CLAUSE is still the framework's — only what goes into it moves — so the member path,
/// the requirement's wording and the punctuation around them keep coming from the one place
/// that writes them. A valueless clause is the framework's own rendering of a violation
/// whose value a response does not carry, rather than a second sentence spelled here. The
/// EXPRESSION a `@pattern` clause names is rule 4's and is applied by the renderer
/// ([`stated_constraints::quoted_pattern`]), so one reading of an anchor serves every clause.
fn stated(violation: &Violation, valueless: bool) -> Violation {
    let accepted = in_stated_enum_order(violation, ACCEPTED_VALUE_SETS);
    let listed = in_listed_enum_order(&accepted);
    if valueless {
        return Violation {
            value: None,
            sensitive: true,
            ..listed
        };
    }
    listed
}

/// `violation` with an enumerated type's value set in the order a refusal LISTS it: the
/// order the service publishes for the types that have a row ([`LISTED_VALUE_ORDERS`]), and
/// the order rule 1 derives for every other type.
///
/// One decision, so a type is listed one way wherever it is carried: the row is found by the
/// value set itself, which belongs to the TYPE rather than to a member, an operation or a
/// depth.
fn in_listed_enum_order(violation: &Violation) -> Violation {
    if let ViolationKind::EnumValue(values) = &violation.kind {
        if stated_enum_value_set(values, LISTED_VALUE_ORDERS).is_some() {
            return in_stated_enum_order(violation, LISTED_VALUE_ORDERS);
        }
    }
    in_hashed_enum_order(violation)
}

/// What the REQUEST itself answers about a refusal of it — the two things no violation
/// carries — collected once for the request being refused.
///
/// Empty for a request no codec can read, which is a failure the framework's own walk words:
/// nothing of this service's wording rests on a body it could not open.
#[derive(Debug, Default)]
pub(super) struct Submitted {
    /// Every list of SCALAR elements the request carried, rendered the way a clause quotes a
    /// collection (`[<element>, …]`), keyed by the member path the validating walk reports
    /// that list at.
    lists: HashMap<String, String>,
    /// How a clause states the value of every member position the request filled, by the
    /// member path the validating walk reports that position at — the values the constraint
    /// sets this service states are applied to.
    ///
    /// The RENDERINGS rather than the submitted bytes, because a number is a value a clause
    /// states and not bytes a caller sent (the leaf walk records none for one), and a
    /// `@range` is a constraint the service states its own bound for.
    values: Vec<(String, String)>,
    /// The operation's own input schema, which the element constraint set of a collection
    /// this service states no set of its own for is read off.
    schema: Option<&'static Schema>,
}

/// Read `req` as the operation `O`'s input and collect [`Submitted`] from it.
///
/// The one shared collecting walk does both halves
/// (`service_common::validation::submitted_renderings` / `submitted_lists`), so a member path
/// spelled here is spelled the way the framework's constraint walk spells it and nothing of
/// that bookkeeping is mirrored in this crate. Both are bounded where those bounds are
/// stated: past them a value is simply not offered, and the framework's own clause stands.
pub(super) fn submitted_request<O: Operation>(
    protocol: &dyn ServerHttpProtocol,
    req: &RtRequest,
) -> Submitted {
    let Ok(mut deserializer) = protocol.deserialize_input(req, O::INPUT_SCHEMA) else {
        return Submitted::default();
    };
    let read = <O::Input as DeserializableStruct>::deserialize(&mut *deserializer);
    drop(deserializer);
    let Ok(input) = read else {
        return Submitted::default();
    };
    Submitted {
        lists: ::service_common::validation::submitted_lists(&input, O::INPUT_SCHEMA),
        values: ::service_common::validation::submitted_renderings(&input, O::INPUT_SCHEMA)
            .into_iter()
            .filter_map(|(path, rendering)| rendering.map(|rendering| (path, rendering)))
            .collect(),
        schema: Some(O::INPUT_SCHEMA),
    }
}

/// How this service states a set of broken constraints: its `ValidationException` (400, the
/// code the framework's own default picks for a broken constraint too, so a client branches
/// on one code whichever layer refused it), carrying AWS's envelope over the clauses of the
/// violations as this service states their contents. `operation` is the modelled operation
/// the request named, or `None` when it named none.
///
/// The envelope, the clauses and the grouping of a constraint broken by a collection's
/// elements are the shared statement of AWS's own wording
/// (`service_common::validation_message`), which this service chooses three things in: how a
/// `@pattern` is quoted, the element set a grouped clause nests, and whether that clause
/// quotes the collection ([`stated_constraints`]).
///
/// `None` when there is nothing to state, which keeps the framework's own wording rather
/// than answering with an empty message.
pub(super) fn validation_refusal(
    operation: Option<&str>,
    violations: &[Violation],
    submitted: &Submitted,
) -> Option<Refused> {
    let valueless = states_no_value(operation);
    // A member the SERVICE judges itself is refused in its own sentence, ahead of the
    // clause envelope ([`target_map_value_refusal`]).
    if let Some(stated) = target_map_value_refusal(violations) {
        return Some(stated);
    }
    // The member whose whole stated set a clause names is restated FIRST, so what follows
    // states the contents of each clause of that set exactly as it states any other.
    let restated = stated_constraints::restating_the_stated_sets(
        operation,
        violations.to_vec(),
        &submitted.values,
        submitted.schema,
    );
    let stated: Vec<Violation> = restated
        .iter()
        .map(|violation| stated(violation, valueless))
        .collect();
    let refused = aws_validation_refusal_over_elements_stating(
        &Refusal::Invalid(stated.clone()),
        stated_constraints::quoted_pattern,
        |collection| {
            if valueless && !quotes_its_collections(operation) {
                return None;
            }
            submitted.lists.get(collection).cloned()
        },
        |collection| stated_constraints::element_requirement(operation, collection, submitted.schema),
    )?;
    // One clause of that envelope is the OPERATION's own judgement rather than the schema's
    // ([`stated_in_the_operations_own_words`]); everything else about the message — the
    // envelope, the count, the other clauses and their order — is untouched.
    Some(stated_in_the_operations_own_words(
        operation, &stated, refused,
    ))
}

/// The operation that judges the KIND of resource it addresses itself.
const ADD_TAGS_TO_RESOURCE: &str = "AddTagsToResource";

/// The member that kind is named at, as a violation path spells it (lowerCamel,
/// `aws_smithy_schema_server::constraints::path`): the resource type a tag write names the
/// resource it is tagging by (`smithy_query(query="operation",operation="AddTagsToResource")`:
/// `ResourceType` targets `ResourceTypeForTagging`).
const RESOURCE_TYPE_MEMBER: &str = "resourceType";

/// The requirement the tag WRITE states for a resource type outside the set it admits: that
/// the member is no resource type, naming neither the value submitted nor the set.
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `add-tags-resource-type-outside-enum-rejected` step `task#2`): an `AddTagsToResource`
/// whose `ResourceType` is outside the enumerated type is refused
/// `1 validation error detected: Value at 'resourceType' failed to satisfy constraint: Member
/// is not a valid resourceType` — the write judges the type itself, where the schema clause
/// would have listed the value set, and the sibling tag REMOVE's refusal does list it, so the
/// decision belongs to the OPERATION exactly as rule 3 above does.
fn resource_type_requirement() -> String {
    format!("Member is not a valid {RESOURCE_TYPE_MEMBER}")
}

/// `refused` with the clause about a member the OPERATION judges ITSELF restated in that
/// operation's own words ([`resource_type_requirement`]), or `refused` unchanged when no
/// clause of it is about one.
///
/// The clause is replaced rather than the whole message rewritten, so a request that also
/// broke something else is still refused with every clause the envelope carried, in the order
/// it carried them: what the operation words is one REQUIREMENT, not the whole refusal. The
/// clause being replaced is the framework's own rendering of the violation as this service
/// states it ([`stated`]), which is the exact text the envelope put in the message.
fn stated_in_the_operations_own_words(
    operation: Option<&str>,
    stated: &[Violation],
    refused: Refused,
) -> Refused {
    if operation != Some(ADD_TAGS_TO_RESOURCE) {
        return refused;
    }
    let Some(violation) = stated.iter().find(|violation| {
        violation.path == RESOURCE_TYPE_MEMBER
            && matches!(violation.kind, ViolationKind::EnumValue(_))
    }) else {
        return refused;
    };
    let schema_clause = violation.message();
    let Some((member_half, _)) = schema_clause.split_once(CLAUSE_SEPARATOR) else {
        return refused;
    };
    let stated_clause =
        format!("{member_half}{CLAUSE_SEPARATOR}{}", resource_type_requirement());
    Refused {
        message: refused.message.replace(&schema_clause, &stated_clause),
        ..refused
    }
}

/// How a clause separates the member half the framework words from the requirement half — the
/// one this service words for the member above. The framework's own text, read back out of a
/// clause rather than spelled twice (`service_common::validation_message::requirement` splits
/// a clause at the same point).
const CLAUSE_SEPARATOR: &str = "failed to satisfy constraint: ";

/// The error code this service answers a refused request with, whichever layer worded it:
/// the code the shared envelope travels with
/// (`service_common::validation_message::aws_validation_refusal_over_elements_stating`) and
/// the one the framework's own default picks for a broken constraint, restated here because
/// a refusal this module words itself carries its own code.
const VALIDATION_EXCEPTION: &str = "ValidationException";

/// The member a `TargetMap` is carried under, as a violation path spells it (lowerCamel,
/// `aws_smithy_schema_server::constraints::path`): the list of maps an automation start and
/// an execution preview each bind their runbook's parameters through
/// (`smithy_query(query="shape",shape="TargetMaps")`).
const TARGET_MAPS_MEMBER: &str = "targetMaps";

/// `com.amazonaws.ssm#TargetMapValue`'s length band
/// (`smithy_query(query="shape",shape="TargetMapValue")`: `length 1..50`), which the live
/// service states as ONE sentence about the shape — both bounds at once, with the floor
/// stated as the value a member has to exceed.
const TARGET_MAP_VALUE_LENGTH: (usize, usize) = (1, 50);

/// Whether `path` names one VALUE of one `TargetMap`: the list of maps, the map inside it,
/// the entry the caller keyed and the element of that entry's value list.
///
/// A list element is `<list>.<1-based position>.member`
/// (`service_common::validation::list_of_element`) and a map entry is the key the caller
/// chose, so the tail of such a path is
/// `<map position>.member.<key>.member.<value position>.member` — matched as that structure
/// rather than by its last segment, which says nothing about which modelled member it
/// belongs to, and from the `targetMaps` segment rather than from the head, so the one rule
/// holds wherever the member is carried: at the top level of an automation start, and nested
/// inside the execution inputs of a preview.
fn names_a_target_map_value(path: &str) -> bool {
    let is_position =
        |segment: &str| !segment.is_empty() && segment.bytes().all(|byte| byte.is_ascii_digit());
    let segments: Vec<&str> = path.split('.').collect();
    let Some(maps) = segments.iter().position(|segment| *segment == TARGET_MAPS_MEMBER) else {
        return false;
    };
    match &segments[maps + 1..] {
        [entry, "member", key, "member", value, "member"] => {
            is_position(entry) && !key.is_empty() && is_position(value)
        }
        _ => false,
    }
}

/// Whether `kind` is a requirement on the LENGTH of a value — the band its shape holds one
/// to — as opposed to a requirement about its presence or its form.
fn states_a_length_requirement(kind: &ViolationKind) -> bool {
    matches!(
        kind,
        ViolationKind::MinLength(_) | ViolationKind::MaxLength(_)
    )
}

/// The refusal the SERVICE words itself for a `TargetMap` value outside the band its shape
/// holds one to, or `None` when no violation is about one.
///
/// A value of a target map is judged by the SHAPE rather than by the operation carrying it:
/// the sentence names the shape and both of its bounds and names neither the member path nor
/// the position of the offending value, so one target map broken in several places is one
/// sentence, and the same sentence stands wherever a `TargetMap` is carried
/// ([`names_a_target_map_value`]).
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-execution-preview-target-map-value-length` step `task#4`): a `StartExecutionPreview`
/// whose target map carries a value one character past the band is refused 400 with this
/// sentence alone, where the clause envelope would have stated the member path of the
/// offending element and the one bound it broke.
///
/// The sentence is the WHOLE message when it applies, so a refusal is never half in this
/// voice and half in the clause envelope's; the code is the one every refusal of this
/// service travels with ([`VALIDATION_EXCEPTION`]).
fn target_map_value_refusal(violations: &[Violation]) -> Option<Refused> {
    violations.iter().find(|violation| {
        names_a_target_map_value(&violation.path) && states_a_length_requirement(&violation.kind)
    })?;
    let (min, max) = TARGET_MAP_VALUE_LENGTH;
    Some(Refused {
        code: VALIDATION_EXCEPTION.to_string(),
        message: format!(
            "Member of TargetMap value must have length less than or equal to {max} and \
             greater than {}",
            min.saturating_sub(1)
        ),
    })
}

/// The operation that judges a member ITSELF, ahead of the schema clause that would
/// otherwise report it.
const CREATE_ASSOCIATION_BATCH: &str = "CreateAssociationBatch";

/// Whether `path` names the document NAME of one entry of a batch create — `entries.<n>`,
/// the list position the validating walk reports an element at, then that element's `name`.
///
/// Matched as the member it is rather than by its last segment: a path's last segment alone
/// does not say which modelled member it belongs to.
fn names_a_batch_entry_document(path: &str) -> bool {
    path.strip_prefix("entries.")
        .and_then(|rest| rest.strip_suffix(".member.name"))
        .is_some_and(|position| {
            !position.is_empty() && position.bytes().all(|byte| byte.is_ascii_digit())
        })
}

/// Whether `kind` is a requirement on the SHAPE of a name — the expression it must match or
/// the length it must have — as opposed to a requirement about its presence.
fn states_a_name_requirement(kind: &ViolationKind) -> bool {
    matches!(
        kind,
        ViolationKind::Pattern(_) | ViolationKind::MinLength(_) | ViolationKind::MaxLength(_)
    )
}

/// The read whose filter KEY Patch Manager judges against its own vocabulary rather than
/// against the length the model publishes for that member.
const DESCRIBE_AVAILABLE_PATCHES: &str = "DescribeAvailablePatches";

/// Whether `path` names the KEY of one `Filters` entry — `filters.<n>`, the list position the
/// validating walk reports an element at, then that element's `key`.
///
/// Matched as the member it is rather than by its last segment, the way
/// [`names_a_batch_entry_document`] is.
fn names_a_filter_key(path: &str) -> bool {
    path.strip_prefix("filters.")
        .and_then(|rest| rest.strip_suffix(".member.key"))
        .is_some_and(|position| {
            !position.is_empty() && position.bytes().all(|byte| byte.is_ascii_digit())
        })
}

/// The refusal the OPERATION words itself for one of `violations`, or `None` when the
/// envelope of clauses states the whole refusal.
///
/// State Manager validates the document NAME of each entry of a batch create itself, so a
/// name outside the expression a document name must match is refused with its own sentence —
/// "Invalid document name: <the name the entry carried>", fixed text followed by that name —
/// rather than as the shape-level constraint clause the schema would report. A client keying
/// on the message, or on the member path a clause names, is reading a service-level name
/// validation in both cases.
///
/// Patch Manager judges the KEY of an available-patch read's filter the same way: a key is
/// held to the VOCABULARY the service searches on
/// (`crate::state::available_patches::unknown_patch_filter_key`) and not to the length
/// ceiling the model publishes for the member, so a key too long for that ceiling is answered
/// with the unknown-key sentence the handler words for every other key outside the vocabulary
/// rather than with the clause the schema would report — the length a key may have is no part
/// of what that read accepts. The floor is the model's own and stays the schema's: an EMPTY
/// key is a member the caller left blank rather than a key naming nothing.
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-describe-available-patches-filter-key-length-bounds` steps `task#1` and `task#2`): a
/// filter key at the published ceiling and one past it are refused with the same
/// unknown-filter-key sentence, quoting the whole key either way.
///
/// The sentence is the WHOLE message when it applies, so a refusal is never half in this
/// voice and half in the clause envelope's; the code is the one every refusal of this
/// service travels with ([`VALIDATION_EXCEPTION`]).
fn service_worded_refusal(operation: &str, violations: &[Violation]) -> Option<Refused> {
    if operation == DESCRIBE_AVAILABLE_PATCHES {
        let refused = violations.iter().find(|violation| {
            names_a_filter_key(&violation.path)
                && matches!(violation.kind, ViolationKind::MaxLength(_))
        })?;
        let key = refused.value.as_deref()?;
        return Some(Refused {
            code: VALIDATION_EXCEPTION.to_string(),
            message: crate::state::available_patches::unknown_patch_filter_key(key),
        });
    }
    if operation != CREATE_ASSOCIATION_BATCH {
        return None;
    }
    let refused = violations.iter().find(|violation| {
        names_a_batch_entry_document(&violation.path) && states_a_name_requirement(&violation.kind)
    })?;
    let name = refused.value.as_deref()?;
    Some(Refused {
        code: VALIDATION_EXCEPTION.to_string(),
        message: format!("Invalid document name: {name}"),
    })
}

/// How this service states a set of broken constraints with the REQUEST in hand: the clause
/// stated at a COLLECTION member quotes the collection the caller submitted, where the
/// framework's walk stored its own summary of one, and every other clause is exactly
/// [`validation_refusal`]'s — which that entry point also states the whole constraint set of
/// a member over, from the values this request carried.
pub(super) fn validation_refusal_quoting_collections(
    operation: &str,
    refused: Vec<(Violation, SubmittedEcho)>,
    submitted: &Submitted,
) -> Option<Refused> {
    let quoting: Vec<Violation> = refused
        .into_iter()
        .map(|(violation, echo)| {
            // A long value is quoted WHOLE: the framework's walk stores its own elision of one
            // (a prefix and the byte count it stands for), which is wire text this service
            // never emits — a clause of it quotes the value the request carried, however long
            // that value was. A value that walk WITHHELD is NOT restored, whatever the echo
            // holds (the header's rule 5): a clause about a member whose value a response does
            // not carry states the constraint and no value.
            let whole = if violation.sensitive {
                violation
            } else {
                quoting_the_whole_submitted_value(violation, &echo)
            };
            quoting_the_submitted_collection(whole, echo)
        })
        .collect();
    // A member the OPERATION validates itself is refused in that operation's own words,
    // ahead of the clause envelope ([`service_worded_refusal`]).
    if let Some(stated) = service_worded_refusal(operation, &quoting) {
        return Some(stated);
    }
    validation_refusal(Some(operation), &quoting, submitted)
}

/// How this service states one framework-level [`Refusal`], or `None` to keep the
/// framework's own wording — the whole decision both refusal paths of
/// [`crate::service`] go through, so the two cannot answer one request differently.
///
/// This path has no modelled operation to read the request against (one that named a
/// modelled operation is answered by the per-operation wrapper, which also knows WHICH
/// operation), so its clauses quote the value — what every operation but the two of
/// [`VALUELESS_OPERATIONS`] does.
///
/// A caller the framework would not authenticate keeps the framework's 403 and its wording:
/// this service's boundary wording is about the REQUEST's values, and nothing recorded here
/// words that denial differently.
pub(super) fn stated_refusal(refusal: &Refusal) -> Option<Refused> {
    match refusal {
        Refusal::Invalid(violations) => {
            validation_refusal(None, violations, &Submitted::default())
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    //! The wording rules, driven on violations built by hand. The wire behaviour they add
    //! up to — which operations are refused this way, with which status and code — is
    //! `tests/all/boundary_refusal_wording.rs`.

    use super::*;
    use ::aws_smithy_schema_server::constraints::ViolationKind;
    use crate::state::MANAGED_NODE_ID_PATTERN;

    /// `com.amazonaws.ssm#SessionState`
    /// (`smithy_query(query="shape",shape="SessionState")`), written out here rather than
    /// read from the service so the test pins the listing instead of echoing it.
    const SESSION_STATE: &[&str] = &["Active", "History"];

    /// `com.amazonaws.ssm#InstancePropertyFilterOperator`
    /// (`smithy_query(query="shape",shape="InstancePropertyFilterOperator")`).
    const INSTANCE_PROPERTY_FILTER_OPERATOR: &[&str] =
        &["Equal", "NotEqual", "BeginWith", "LessThan", "GreaterThan"];

    /// `com.amazonaws.ssm#InventoryQueryOperatorType`
    /// (`smithy_query(query="shape",shape="InventoryQueryOperatorType")`).
    const INVENTORY_QUERY_OPERATOR_TYPE: &[&str] = &[
        "Equal",
        "NotEqual",
        "BeginWith",
        "LessThan",
        "GreaterThan",
        "Exists",
    ];

    /// `com.amazonaws.ssm#CommandFilterKey`
    /// (`smithy_query(query="shape",shape="CommandFilterKey")`), whose seven values the model
    /// declares in full — the five that name a property of a command and the two identities
    /// the service also accepts.
    const COMMAND_FILTER_KEY: &[&str] = &[
        "InvokedAfter",
        "InvokedBefore",
        "Status",
        "ExecutionStage",
        "DocumentName",
        "CommandId",
        "InstanceId",
    ];

    /// A violation of `kind` on `path`, carrying `value` as the framework's walk would.
    fn violation(path: &str, kind: ViolationKind, value: Option<&str>) -> Violation {
        Violation {
            path: path.to_string(),
            kind,
            value: value.map(ToString::to_string),
            sensitive: false,
        }
    }

    /// An enum violation of the type `declared`, with `value` refused at `path`.
    fn enum_violation(path: &str, declared: &[&str], value: &str) -> Violation {
        violation(
            path,
            ViolationKind::EnumValue(declared.iter().map(ToString::to_string).collect()),
            Some(value),
        )
    }

    /// The message of the refusal `violations` are stated as, for a request that named no
    /// operation of [`VALUELESS_OPERATIONS`].
    fn message(violations: &[Violation]) -> String {
        message_for(None, violations)
    }

    /// The message of the refusal `violations` are stated as, for a request that named
    /// `operation`.
    fn message_for(operation: Option<&str>, violations: &[Violation]) -> String {
        validation_refusal(operation, violations, &Submitted::default())
            .expect("violations to state are stated")
            .message
    }

    /// The value set one enum violation's clause lists, as text.
    fn listed_set(violation: &Violation) -> String {
        let stated = message(std::slice::from_ref(violation));
        let (_, set) = stated
            .split_once("enum value set: [")
            .unwrap_or_else(|| panic!("case {stated:?}: the clause lists no enum value set"));
        set.trim_end_matches(']').to_string()
    }

    /// RULE 1 and RULE 2 over every type recorded behaviour pins a listing of: the set is
    /// the one the service ACCEPTS, in the order the service lists it, whatever order the
    /// model declares its values in.
    #[test]
    fn an_enum_value_set_is_listed_as_the_service_lists_it() {
        // (case, the values a violation carries, the set the clause lists)
        let cases: &[(&str, &[&str], &str)] = &[
            (
                // `com.amazonaws.ssm#CloudConnectorFilterKey`, which this checkout's model
                // declares in FULL (`smithy_query(query="shape",
                // shape="CloudConnectorFilterKey")`: the two Azure keys and the two GCP
                // ones), so it has no accepted row of its own: rule 1 lists the four values
                // in the order recorded behaviour pins for them — corpus
                // `simparity-wire-aws-v1`, fixture `ssm-cloudconnector-list-empty-filter`
                // step `task#2`, where `ListCloudConnectors` with an unknown `FilterKey` is
                // refused with `[TenantId, OrganizationId, ProjectId, SubscriptionId]`.
                "a filter key the model declares in full",
                crate::ops::types::CLOUD_CONNECTOR_FILTER_KEY_VALUES,
                "TenantId, OrganizationId, ProjectId, SubscriptionId",
            ),
            (
                // The same seven values the live service lists for this type, now that the
                // model declares them all: no accepted row of its own, and rule 1 lists them
                // in the order recorded behaviour pins — fixture
                // `ssm-list-command-invocations-invalid-filter-key` step `task#1`, where
                // `ListCommandInvocations` with an unknown `key` is refused with this list.
                "a filter key the service accepts seven values for",
                COMMAND_FILTER_KEY,
                "CommandId, DocumentName, ExecutionStage, InvokedBefore, InstanceId, \
                 InvokedAfter, Status",
            ),
            (
                "an operator type the model declares in full, listed in another order",
                INVENTORY_QUERY_OPERATOR_TYPE,
                "NotEqual, BeginWith, Equal, LessThan, GreaterThan, Exists",
            ),
            (
                "the five-value operator type the same order holds over",
                INSTANCE_PROPERTY_FILTER_OPERATOR,
                "NotEqual, BeginWith, Equal, LessThan, GreaterThan",
            ),
            (
                "a two-value type the service lists as the model declares it",
                SESSION_STATE,
                "Active, History",
            ),
            (
                // `com.amazonaws.ssm#ParameterType`
                // (`smithy_query(query="shape",shape="ParameterType")`), a type recorded
                // behaviour pins no listing of: rule 1 holds over it all the same, because
                // the order is computed from the values and not read from a row.
                "a type with no row of its own is listed in the service's order too",
                &["String", "StringList", "SecureString"],
                "SecureString, StringList, String",
            ),
        ];
        for (case, declared, expected) in cases {
            let listed = listed_set(&enum_violation("key", declared, "NotAValue"));
            assert_eq!(
                &listed, expected,
                "case {case:?}: expected [{expected}], got [{listed}]"
            );
        }
    }

    /// RULE 3: the two operations whose clauses state no value state none for every member
    /// and every constraint class, and every other operation quotes the value the caller
    /// sent.
    #[test]
    fn only_the_valueless_operations_withhold_the_refused_value() {
        // (case, the operation the request named, the violation, the subject half its
        // clause opens with)
        let cases: &[(&str, &str, Violation, &str)] = &[
            (
                "a session state outside its enumerated type",
                "DescribeSessions",
                enum_violation("state", SESSION_STATE, "active"),
                "Value at 'state'",
            ),
            (
                "the same member absent altogether",
                "DescribeSessions",
                violation("state", ViolationKind::MissingRequiredMember, None),
                "Value at 'state'",
            ),
            (
                "a page size over the same operation's maximum",
                "DescribeSessions",
                violation(
                    "maxResults",
                    ViolationKind::MaxValue("200".to_string()),
                    Some("201"),
                ),
                "Value at 'maxResults'",
            ),
            (
                "a managed-node filter operator in the first list element",
                "DescribeInstanceProperties",
                enum_violation(
                    "filtersWithOperator.1.member.operator",
                    INSTANCE_PROPERTY_FILTER_OPERATOR,
                    "Contains",
                ),
                "Value at 'filtersWithOperator.1.member.operator'",
            ),
            (
                "the same member in a later list element",
                "DescribeInstanceProperties",
                enum_violation(
                    "filtersWithOperator.7.member.operator",
                    INSTANCE_PROPERTY_FILTER_OPERATOR,
                    "Contains",
                ),
                "Value at 'filtersWithOperator.7.member.operator'",
            ),
            (
                "a page size over that operation's maximum",
                "DescribeInstanceProperties",
                violation(
                    "maxResults",
                    ViolationKind::MaxValue("1000".to_string()),
                    Some("1001"),
                ),
                "Value at 'maxResults'",
            ),
            (
                "an inventory filter type, which quotes the same value",
                "GetInventory",
                enum_violation(
                    "filters.1.member.type",
                    INVENTORY_QUERY_OPERATOR_TYPE,
                    "Contains",
                ),
                "Value 'Contains' at 'filters.1.member.type'",
            ),
            (
                "a cloud-connector filter key",
                "ListCloudConnectors",
                enum_violation(
                    "filters.1.member.filterKey",
                    crate::ops::types::CLOUD_CONNECTOR_FILTER_KEY_VALUES,
                    "NotARealFilterKey",
                ),
                "Value 'NotARealFilterKey' at 'filters.1.member.filterKey'",
            ),
            (
                "a page size over another operation's maximum",
                "GetInventory",
                violation(
                    "maxResults",
                    ViolationKind::MaxValue("50".to_string()),
                    Some("51"),
                ),
                "Value '51' at 'maxResults'",
            ),
        ];
        for (case, operation, broken, expected_subject) in cases {
            let stated = message_for(Some(operation), std::slice::from_ref(broken));
            assert!(
                stated.contains(expected_subject),
                "case {case:?}: expected a clause opening {expected_subject:?}, got {stated:?}"
            );
        }
    }

    /// Every other violation keeps the framework's clause whole — including the value a
    /// clause stated at a COLLECTION member quotes, which is the collection the caller
    /// submitted — with the one exception the rules above own: the expression a `@pattern`
    /// requirement quotes is the one this service publishes.
    #[test]
    fn every_other_violation_keeps_the_frameworks_clause() {
        // (case, the violation the walk reported, the clause it is stated as)
        let cases: &[(&str, Violation, &str)] = &[
            (
                "a list over its length maximum, quoting the list",
                violation("names", ViolationKind::MaxLength(10), Some("[/a, /b, /c]")),
                "Value '[/a, /b, /c]' at 'names' failed to satisfy constraint: Member must \
                 have length less than or equal to 10",
            ),
            (
                "an absent required member",
                violation("name", ViolationKind::MissingRequiredMember, None),
                "Value null at 'name' failed to satisfy constraint: Member must not be null",
            ),
            (
                // The clause's requirement is the expression this service PUBLISHES, which
                // is the model's text without the whole-value pair it wraps one in
                // ([`stated_constraints::quoted_pattern`]); everything else about the clause
                // is the framework's.
                "a value outside a pattern",
                violation(
                    "documentName",
                    ViolationKind::Pattern("^[a-zA-Z0-9_\\-.:/]{3,128}$".to_string()),
                    Some("no"),
                ),
                "Value 'no' at 'documentName' failed to satisfy constraint: Member must \
                 satisfy regular expression pattern: [a-zA-Z0-9_\\-.:/]{3,128}",
            ),
            (
                "a number over its range maximum",
                violation(
                    "maxResults",
                    ViolationKind::MaxValue("50".to_string()),
                    Some("51"),
                ),
                "Value '51' at 'maxResults' failed to satisfy constraint: Member must have \
                 value less than or equal to 50",
            ),
        ];
        for (case, broken, clause) in cases {
            let stated = message(std::slice::from_ref(broken));
            let expected = format!("1 validation error detected: {clause}");
            assert_eq!(
                stated, expected,
                "case {case:?}: expected {expected:?}, got {stated:?}"
            );
        }
    }

    /// Two broken constraints are the framework's plural envelope over both clauses, each
    /// stated by the rules above.
    #[test]
    fn two_violations_are_stated_under_the_plural_envelope() {
        let page = violation(
            "maxResults",
            ViolationKind::MinValue("1".to_string()),
            Some("0"),
        );
        let state = enum_violation("state", SESSION_STATE, "active");
        let stated = message_for(Some("DescribeSessions"), &[page, state]);
        let expected = "2 validation errors detected: Value at 'maxResults' failed to satisfy \
                        constraint: Member must have value greater than or equal to 1; Value \
                        at 'state' failed to satisfy constraint: Member must satisfy enum \
                        value set: [Active, History]";
        assert_eq!(
            stated, expected,
            "case a page size and a session state: expected {expected:?}, got {stated:?}"
        );
    }

    /// RULE 4, the expression half: a clause names the expression the service PUBLISHES for
    /// the member's shape, which is the model's text without the whole-value pair the model
    /// wraps that expression in — and the model's own text for the shapes this service
    /// publishes as declared.
    ///
    /// The rows are the expressions of real members of this model, with the rendering each
    /// recorded refusal of one shows: the drop is recorded for the UUID of an inventory
    /// deletion (fixture `ssm-describe-inventory-deletions-listing-and-lookup`), the
    /// OpsMetadata ARN (`ssm-ops-metadata-error-paths`), a document version
    /// (`ssm-execution-preview-automation-workflow`) and the managed-node alternation
    /// (`ssm-vscan-traj-inventory-entries-type-and-id-mistakes`), and the model's own text is
    /// recorded for the inventory type name (same fixture, step `task#4`) and for the
    /// document name the execution preview publishes
    /// (`ssm-execution-preview-invalid-document-error`).
    #[test]
    fn a_pattern_clause_names_the_expression_the_service_validates_with() {
        // (case, the modelled pattern a violation carries, the value it refused, the
        // expression the clause names). Each value is one the member's whole stated set has
        // nothing else to say about, so each row states the one clause this rule is about.
        let cases: &[(&str, &str, &str, &str)] = &[
            (
                "the managed-node id alternation, anchored twice",
                r"^(^i-(\w{8}|\w{17})$)|(^mi-\w{17}$)$",
                "not-a-node-id",
                MANAGED_NODE_ID_PATTERN,
            ),
            (
                "a UUID, whose pair the model wrote around it",
                "^[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}$",
                "not-a-deletion-id",
                "[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}",
            ),
            (
                "an OpsMetadata ARN",
                r"^arn:(aws[a-zA-Z-]*)?:ssm:[a-z0-9-\.]{0,63}:[a-z0-9-\.]{0,63}:opsmetadata\/([a-zA-Z0-9-_\.\/]*)$",
                "not-an-arn",
                r"arn:(aws[a-zA-Z-]*)?:ssm:[a-z0-9-\.]{0,63}:[a-z0-9-\.]{0,63}:opsmetadata\/([a-zA-Z0-9-_\.\/]*)",
            ),
            (
                "a document version, anchored inside its own alternation",
                r"^([$]LATEST|[$]DEFAULT|^[1-9][0-9]*$)$",
                "nope",
                r"([$]LATEST|[$]DEFAULT|^[1-9][0-9]*$)",
            ),
            (
                "an unanchored expression, which has no pair to drop",
                r"[a-f0-9]{8}",
                "not-hexadecimal",
                r"[a-f0-9]{8}",
            ),
            (
                "an inventory type name, which this service publishes as declared",
                "^(AWS|Custom):.*$",
                "Application",
                "^(AWS|Custom):.*$",
            ),
        ];
        for (case, modelled, value, expected) in cases {
            let broken = violation(
                "documentVersion",
                ViolationKind::Pattern((*modelled).to_string()),
                Some(value),
            );
            let stated = message(std::slice::from_ref(&broken));
            let expected = format!(
                "1 validation error detected: Value '{value}' at 'documentVersion' failed \
                 to satisfy constraint: Member must satisfy regular expression pattern: \
                 {expected}"
            );
            assert_eq!(
                stated, expected,
                "case {case:?}: expected {expected:?}, got {stated:?}"
            );
        }
    }

    /// RULE 4, the constraint half: a value that is not a managed-node id is stated against
    /// every constraint of that shape it broke — its length as well as its pattern — in the
    /// order the service lists them, and a value inside a COLLECTION keeps the single clause
    /// its aggregated form carries.
    #[test]
    fn a_value_that_is_not_a_node_id_is_stated_against_every_constraint_it_broke() {
        let pattern =
            || ViolationKind::Pattern(r"^(^i-(\w{8}|\w{17})$)|(^mi-\w{17}$)$".to_string());
        let clause = |value: &str, requirement: &str| {
            format!("Value '{value}' at 'instanceId' failed to satisfy constraint: {requirement}")
        };
        let shape = format!(
            "Member must satisfy regular expression pattern: {MANAGED_NODE_ID_PATTERN}"
        );

        // (case, the value refused, the clauses the refusal states, in order)
        let too_short = "i-zzz";
        let right_length = "i-zzzzzzzzzz";
        let too_long = "not-a-valid-instance-id";
        let cases: Vec<(&str, &str, Vec<String>)> = vec![
            (
                "shorter than the shape's minimum",
                too_short,
                vec![
                    clause(too_short, "Member must have length greater than or equal to 10"),
                    clause(too_short, &shape),
                ],
            ),
            (
                "within the length but outside the pattern",
                right_length,
                vec![clause(right_length, &shape)],
            ),
            (
                "longer than the shape's maximum",
                too_long,
                vec![
                    clause(too_long, "Member must have length less than or equal to 20"),
                    clause(too_long, &shape),
                ],
            ),
        ];
        for (case, value, clauses) in cases {
            let stated = message(&[violation("instanceId", pattern(), Some(value))]);
            let count = clauses.len();
            let expected = if count == 1 {
                format!("1 validation error detected: {}", clauses[0])
            } else {
                format!("{count} validation errors detected: {}", clauses.join("; "))
            };
            assert_eq!(
                stated, expected,
                "case {case:?}: expected {expected:?}, got {stated:?}"
            );
        }

        // The same value inside a collection: one clause, as the collection's aggregated form
        // states it, rather than this shape's constraints one by one.
        let in_a_list = violation("instanceIds.1.member", pattern(), Some(too_short));
        let stated = message(std::slice::from_ref(&in_a_list));
        assert!(
            stated.starts_with("1 validation error detected:"),
            "case \"a node id inside a collection\": expected the one clause the collection \
             states, got {stated:?}"
        );
    }

    /// Nothing to state is no refusal of this kind at all, rather than an empty message.
    #[test]
    fn no_violations_state_no_refusal() {
        assert!(
            validation_refusal(None, &[], &Submitted::default()).is_none(),
            "case no violations: expected no refusal to be worded"
        );
        assert!(
            stated_refusal(&Refusal::Unauthenticated).is_none(),
            "case an unauthenticated caller: expected the framework's own wording"
        );
    }

    /// Each accepted row holds every value the model declares for that type, so rule 2 only
    /// ever ADDS to the set a caller is told about.
    #[test]
    fn an_accepted_set_holds_every_declared_value() {
        for (declared, accepted) in ACCEPTED_VALUE_SETS {
            for value in *declared {
                assert!(
                    accepted.contains(value),
                    "case {value:?}: the accepted set {accepted:?} drops a value the model \
                     declares"
                );
            }
            assert!(
                accepted.len() > declared.len(),
                "case {declared:?}: a row that adds nothing needs no row at all"
            );
        }
    }
}
