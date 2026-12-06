// SPDX-License-Identifier: CC0-1.0

//! WHICH constraints a clause of this service is stated over, and HOW the expression a
//! `@pattern` requirement quotes is rendered.
//!
//! [`super`] owns the envelope and the seams a refusal reaches it through; this module owns
//! the two things about a clause that are neither the framework's nor readable off this
//! checkout's model.
//!
//! ## 1. The expression a `@pattern` clause quotes
//!
//! A clause states the expression the service PUBLISHES for the member's shape. A Smithy
//! `@pattern` is a FIND, so a model expresses a whole-value match by writing the published
//! expression inside a `^`…`$` pair, and recovering what is published is the textual inverse
//! of that wrapping — `service_common::validation::unanchored`, the tree's one reading of
//! that pair. For the expressions this service publishes exactly as the model declares them
//! ([`PUBLISHED_AS_DECLARED`]) the model's text is quoted verbatim, for the ones it
//! publishes with the anchor they OPEN with and without the one they close with
//! ([`PUBLISHED_UNANCHORED_AT_THE_CLOSE`]) only that closing anchor is dropped
//! (`service_common::validation::unanchored_at_the_close`), and for the ones it publishes as
//! the bare expression the model's own GROUP encloses
//! ([`PUBLISHED_WITHOUT_THE_WRAPPING_GROUP`]) the pair and that group both go
//! (`service_common::validation::unanchored_dropping_the_wrapping_group`). Which of the four
//! forms a shape is published with cannot be read off the text, because all of them are
//! spelled `^…$` in the model, so it is reference data about the SHAPE, keyed by the
//! expression — what is published belongs to the shape, so one row holds for every member
//! targeting it, in any operation, and inside a constraint set stated at a collection of
//! them. The CHECK always uses the model's pattern as written, here as in the framework's own
//! walk; only the rendering differs.
//!
//! ## 2. The set a member's clauses are stated over
//!
//! The live service validates a value against the constraint set ITS model declares for the
//! member's shape, and states one clause per constraint of that set the value broke, in the
//! order that set declares them. For the shapes in [`STATED_SHAPES`] that set is larger than
//! this checkout's model declares — an id this model bounds only by its length is a UUID to
//! the service, and a node id this model bounds only by its expression has a length band too
//! — so a request this emulator refused for one constraint was refused for fewer reasons
//! than the service states. The rows carry that set, and [`restating_the_stated_sets`]
//! states it over the values the request actually carried, so a value breaking a constraint
//! this model does not declare is refused as well.
//!
//! A row is keyed by the constraints the model DECLARES for the shape ([`Declared`]), read
//! off the member's own schema, so it holds for every member of every operation that targets
//! that shape and for no member that targets another. A member a member schema cannot answer
//! for — one NESTED inside a structure or a list, whose target shape's constraints are
//! reachable from no schema here — is keyed by its PATH and its operations instead
//! ([`STATED_PATHS`]), which is the same set stated over the same values through the same
//! walk.
//!
//! ## 3. Where a constraint broken by a collection's elements is stated
//!
//! The framework reports such a violation at the offending ELEMENT, naming only the
//! constraint that failed; AWS states it once at the COLLECTION MEMBER with the element
//! shape's whole set nested inside `Member must satisfy constraint: [ … ]`
//! (`service_common::validation_message::element_set_requirement`). [`element_requirement`]
//! is that set: a row's where one holds for that collection ([`STATED_ELEMENTS`], keyed by
//! the member path with its element steps folded away, [`folded`]), else the set the MODEL
//! declares for that member's elements, read off the operation's own input schema
//! (`service_common::validation_message::element_constraint_set`) — so the grouping holds
//! for every collection of constrained scalars this service models and not only for the
//! members a row names.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use ::aws_smithy_schema::{Schema, ShapeId, TraitMap};
use ::aws_smithy_schema_server::constraints::{
    path, LengthTrait, PatternTrait, RangeTrait, Violation, ViolationKind,
};
use ::service_common::validation::{
    quoted_echo, unanchored, unanchored_at_the_close, unanchored_dropping_the_wrapping_group,
};
use ::service_common::validation_message::{
    element_constraint_set, element_set_requirement, hashed_enum_order, requirement,
};

/// The expression the live service holds the ARN an OpsItem is addressed by to: the whole
/// ARN of one OpsItem, the twelve digits of an account and the `opsitem/oi-<12 hex>` resource
/// included.
///
/// This checkout's model declares a PREFIX of it and nothing more
/// (`smithy_query(query="shape",shape="OpsItemArn")`: `length 20..2048`,
/// `pattern ^arn:(aws[a-zA-Z-]*)?:ssm:[a-z0-9-\.]{0,63}:[0-9]{12}:opsitem`), which admits an
/// ARN naming no OpsItem at all and an ARN with anything at all after the resource, while the
/// service holds the value to the whole resource an OpsItem ARN carries. Written in the
/// whole-value pair every anchored expression of this model is written in, so the CHECK is the
/// whole-value match the service applies and the clause QUOTES the expression the service
/// PUBLISHES, which is that text without the pair ([`quoted_pattern`]).
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixtures
/// `ssm-ops-item-get-by-arn-account-segment` step `task#2` and `ssm-opsitem-arn-length-bounds`
/// step `task#3`): a `GetOpsItem` whose `OpsItemArn` carries an account segment that is not
/// twelve digits, and one carrying more than one OpsItem's ARN can hold, are each refused with
/// this expression quoted without its pair — so the grammar a caller is told is the one the
/// service enforces, and an ARN outside it is a shape fault rather than a missing OpsItem.
const OPS_ITEM_ARN_PATTERN: &str =
    r"^arn:(aws[a-zA-Z-]*)?:ssm:[a-z0-9-\.]{0,63}:[0-9]{12}:opsitem/(oi)-[0-9a-f]{12}$";

/// `com.amazonaws.ssm#OpsMetadataArn`'s expression as the model declares it
/// (`smithy_query(query="shape",shape="OpsMetadataArn")`: `length 1..1011` with this pattern),
/// which this service publishes without the whole-value pair the model wrote around it.
const OPS_METADATA_ARN_PATTERN: &str =
    r"^arn:(aws[a-zA-Z-]*)?:ssm:[a-z0-9-\.]{0,63}:[a-z0-9-\.]{0,63}:opsmetadata\/([a-zA-Z0-9-_\.\/]*)$";

/// `com.amazonaws.ssm#OpsItemId`'s expression, which `OpsItemEventFilterValue` carries too
/// (`smithy_query(query="shape",shape="OpsItemId,OpsItemEventFilterValues")`).
const OPS_ITEM_ID_PATTERN: &str = "^(oi)-[0-9a-f]{12}$";

/// The UUID a `CommandId` is. The shape this checkout's model declares carries a `@length`
/// of exactly 36 and no `@pattern` at all
/// (`smithy_query(query="shape",shape="CommandId")`), while the live service also requires
/// the hyphenated hexadecimal form — which is the form this emulator itself mints
/// (`crate::state::ComAmazonawsSsmAmazonssmState::mint_command_id`), so no id it hands a
/// caller is refused by it.
const COMMAND_ID_PATTERN: &str =
    "^[A-Fa-f0-9]{8}-[A-Fa-f0-9]{4}-[A-Fa-f0-9]{4}-[A-Fa-f0-9]{4}-[A-Fa-f0-9]{12}$";

/// `com.amazonaws.ssm#InstanceId`'s expression as the model declares it
/// (`smithy_query(query="shape",shape="InstanceId")`). What a clause QUOTES for it is the
/// alternation inside the pair the model wraps it in, which this crate states once as
/// `crate::state::MANAGED_NODE_ID_PATTERN` — the expression a node id read out of a filter is
/// refused with too — and which [`quoted_pattern`] renders from the text below.
const INSTANCE_ID_PATTERN: &str = r"^(^i-(\w{8}|\w{17})$)|(^mi-\w{17}$)$";

/// `com.amazonaws.ssm#DocumentVersion`'s expression as the model declares it
/// (`smithy_query(query="shape",shape="DocumentVersion")`).
const DOCUMENT_VERSION_PATTERN: &str = r"^([$]LATEST|[$]DEFAULT|^[1-9][0-9]*$)$";

/// `com.amazonaws.ssm#InventoryItemTypeName`'s expression, which this service publishes as
/// the model declares it (`smithy_query(query="shape",shape="InventoryItemTypeName")`).
const INVENTORY_ITEM_TYPE_NAME_PATTERN: &str = "^(AWS|Custom):.*$";

/// `com.amazonaws.ssm#InventoryItemCaptureTime`'s expression, which this service publishes as
/// the model declares it (`smithy_query(query="shape",shape="InventoryItemCaptureTime")`): the
/// whole-value pair is part of the published expression, so a clause about a capture time
/// quotes it anchored.
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-put-inventory-capture-time-pattern` step `task#2`): a `CaptureTime` carrying a
/// fraction of a second is refused with this expression quoted, the anchors included, AND for
/// the length the service holds a capture time to ([`INVENTORY_ITEM_CAPTURE_TIME`]).
const INVENTORY_ITEM_CAPTURE_TIME_PATTERN: &str =
    "^(20)[0-9][0-9]-(0[1-9]|1[012])-([12][0-9]|3[01]|0[1-9])(T)(2[0-3]|[0-1][0-9])(:[0-5][0-9])(:[0-5][0-9])(Z)$";

/// The name a document is ADDRESSED by, as the live service publishes it: wider than the
/// shapes this checkout's model declares for one
/// (`smithy_query(query="shape",shape="DocumentName,DocumentARN")` are
/// `^[a-zA-Z0-9_\-.]{3,128}$` and `^[a-zA-Z0-9_\-.:/]{3,128}$`), since the service admits the
/// ARN punctuation and a name of up to 200 characters, and published as declared.
///
/// ONE text, published at every parameter a document is addressed by at that width, which is
/// why publishing it belongs to the text rather than to one of them: the execution preview's
/// own `DocumentName` ([`PREVIEW_DOCUMENT_NAME`]) and the `Name` of each `Requires` entry a
/// document declares ([`DOCUMENT_REQUIRES_NAME`]).
const ADDRESSED_DOCUMENT_NAME_PATTERN: &str = r"^[a-zA-Z0-9_\-.:/]{3,200}$";

/// The version NAME a document's version carries, and the require TYPE a requirement names:
/// ONE text, which two shapes of this model declare alike
/// (`smithy_query(query="shape",shape="DocumentVersionName,RequireType")`), published as the
/// model declares it — the whole-value pair included, the way this service publishes the other
/// name expression of the document plane ([`MAINTENANCE_WINDOW_NAME_PATTERN`], which the
/// document NAME declares too). Publishing it belongs to the text rather than to one of them,
/// as it does for every other entry of [`PUBLISHED_AS_DECLARED`].
const DOCUMENT_VERSION_NAME_PATTERN: &str = r"^[a-zA-Z0-9_\-.]{1,128}$";

/// `com.amazonaws.ssm#DocumentName`'s expression as the model declares it
/// (`smithy_query(query="shape",shape="DocumentName")`).
const DOCUMENT_NAME_PATTERN: &str = r"^[a-zA-Z0-9_\-.]{3,128}$";

/// `com.amazonaws.ssm#AccountId`'s expression as the model declares it
/// (`smithy_query(query="shape",shape="AccountId")`), which is the only constraint this
/// checkout's model carries on an account id.
const ACCOUNT_ID_PATTERN: &str = "^(?i)all|[0-9]{12}$";

/// The id of a MAINTENANCE WINDOW, as the model declares it
/// (`smithy_query(query="shape",shape="MaintenanceWindowId")`: `length 20..20`,
/// `pattern ^mw-[0-9a-f]{17}$`) and as this service publishes it — the whole-value pair
/// included.
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-delete-maintenance-window-id-pattern-and-legal-neighbour` step `task#2`): a
/// `DeleteMaintenanceWindow` whose `WindowId` is outside the expression is refused with it
/// quoted, the anchors included.
const MAINTENANCE_WINDOW_ID_PATTERN: &str = "^mw-[0-9a-f]{17}$";

/// The UUID every id of a maintenance window's PARTS is: the model declares this one text,
/// with the hyphens escaped, for the five shapes that name one
/// (`smithy_query(query="shape",shape="MaintenanceWindowTaskId,MaintenanceWindowTargetId,
/// MaintenanceWindowExecutionId,MaintenanceWindowExecutionTaskId,
/// MaintenanceWindowExecutionTaskInvocationId")`: each `length 36..36` with this pattern),
/// and this service publishes it as declared.
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`): the task id of a deregister
/// (fixture `maintenance-window-task-id-pattern` step `task#6`), the execution id of a
/// cancel (`ssm-cancel-maintenance-window-execution-id-length-bounds` step `task#2`), the
/// target id of a target deregister (`ssm-deregister-window-target-id-fixed-length` step
/// `task#3`) and the invocation id of an invocation read
/// (`ssm-maintenance-window-invocation-id-pattern` step `task#1`) are each refused with this
/// expression quoted, the anchors included.
///
/// The ids of this service's OTHER resources that are UUIDs carry their own texts — an
/// association id spells the same groups with bare hyphens, an inventory deletion id and an
/// activation id in lower case — so a row keyed by this text is about the maintenance-window
/// plane alone.
const MAINTENANCE_WINDOW_UUID_PATTERN: &str =
    r"^[0-9a-fA-F]{8}\-[0-9a-fA-F]{4}\-[0-9a-fA-F]{4}\-[0-9a-fA-F]{4}\-[0-9a-fA-F]{12}$";

/// The NAME a caller gives a resource of this service, as the model declares it and as the
/// service publishes it — the whole-value pair included.
///
/// ONE expression text, which four shapes of this model declare alike
/// (`smithy_query(query="shape",shape="MaintenanceWindowName,DocumentName,BaselineName,
/// AssociationName")`), so publishing it belongs to the text rather than to one of them, as
/// it does for every other entry of [`PUBLISHED_AS_DECLARED`]. It is NOT the text
/// `DocumentARN` declares (`^[a-zA-Z0-9_\-.:/]{3,128}$`, which this service publishes without
/// the pair) nor the one the service publishes for a document name it ADDRESSES one by
/// ([`ADDRESSED_DOCUMENT_NAME_PATTERN`]).
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-maintenance-window-name-length-bounds` step `task#1`): a `CreateMaintenanceWindow`
/// whose `Name` is too short is refused with this expression quoted, the anchors included.
///
/// The TEXT is written once, where the first of those four shapes states it
/// ([`DOCUMENT_NAME_PATTERN`]): the rendering and the row signatures are keyed by the
/// expression, so two literals of one text could not be told apart by either.
const MAINTENANCE_WINDOW_NAME_PATTERN: &str = DOCUMENT_NAME_PATTERN;

/// The version of the Automation runbook a maintenance window TASK runs, as the live service
/// publishes it for that parameter: the same alternation
/// [`DOCUMENT_VERSION_PATTERN`] holds, widened by the two DOCUMENT REVIEW labels a shared
/// runbook may be selected by.
///
/// This checkout's model gives the member the shape `DocumentVersion` carried by every other
/// document-version member of this service, whose recorded refusals publish the narrower
/// alternation, so the wider one belongs to this PARAMETER — which is why the row stating it
/// names the operations it holds for ([`STATED_PATHS`]).
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-maintenance-window-automation-task-document-version-grammar` step `task#6`): a
/// `RegisterTaskWithMaintenanceWindow` whose automation `DocumentVersion` is outside the
/// alternation is refused with the five-branch expression quoted.
const MAINTENANCE_WINDOW_TASK_DOCUMENT_VERSION_PATTERN: &str =
    r"^([$]LATEST|[$]DEFAULT|[$]APPROVED|[$]PENDING_REVIEW|^[1-9][0-9]*$)$";

/// `com.amazonaws.ssm#ConfigConnectorArn`'s expression, which this service publishes as the
/// model declares it (`smithy_query(query="shape",shape="ConfigConnectorArn")`) — recorded
/// behaviour, fixture `ssm-cloudconnector-create-invalid-input` step `task#1`, where a
/// `configConnectorArn` outside it is refused with the whole-value pair still quoted.
const CONFIG_CONNECTOR_ARN_PATTERN: &str =
    r"^arn:aws(-cn|-us-gov)?:config:([^:]+):\d{12}:connector/.+$";

/// `com.amazonaws.ssm#CloudConnectorIamRoleArn`'s expression, which this service publishes as
/// the model declares it (`smithy_query(query="shape",shape="CloudConnectorIamRoleArn")`) —
/// recorded behaviour, fixture `ssm-cloudconnector-create-invalid-input` step `task#2`, where
/// a `roleArn` outside it is refused with the whole-value pair still quoted.
const CLOUD_CONNECTOR_IAM_ROLE_ARN_PATTERN: &str =
    r"^arn:aws[a-z0-9-]*:iam::\d{12}:role\/[\w-\/.@+=,]{1,1017}$";

/// The hyphenated lowercase-hex identifier `com.amazonaws.ssm#CloudConnectorId` is, which
/// this service publishes as the model declares it
/// (`smithy_query(query="shape",shape="CloudConnectorId")`).
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-delete-cloud-connector-id-length-bounds` step `task#2`): a `DeleteCloudConnector`
/// whose `cloudConnectorId` is one character short of the fixed length is refused with this
/// expression quoted, the pair included.
///
/// `ActivationId` declares the same text and no length at all
/// (`smithy_query(query="shape",shape="ActivationId")`). What a service publishes belongs to
/// the expression rather than to one member ([`PUBLISHED_AS_DECLARED`]), so a clause about an
/// activation id quotes it the same way.
const CLOUD_CONNECTOR_ID_PATTERN: &str =
    "^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$";

/// `com.amazonaws.ssm#ParameterKeyId`'s expression as the model declares it
/// (`smithy_query(query="shape",shape="PutParameterRequest",member="KeyId")`: the member
/// targets `ParameterKeyId`, `length 1..256`, `pattern ^([a-zA-Z0-9:/_-]+)$`), which this
/// service publishes as declared — the whole-value pair and the group inside it included.
///
/// RECORDED BEHAVIOUR (corpus `simparity-behavioral-aws-v1`, unit
/// `ssm.put-parameter-key-id-outside-pattern-rejected`): a `KeyId` carrying a character the
/// expression does not admit is refused with it quoted that way.
const PARAMETER_KEY_ID_PATTERN: &str = "^([a-zA-Z0-9:/_-]+)$";

/// The grammar Patch Manager publishes for the `baselineId` of a patch-baseline operation:
/// the id it mints for a baseline, or an ARN.
///
/// This checkout's model bounds `BaselineId` by the characters an id or an ARN is spelled
/// with and by their shared length band alone
/// (`smithy_query(query="shape",shape="BaselineId")`: `length 20..128`,
/// `pattern ^[a-zA-Z0-9_\-:/]{20,128}$`), while the live service holds the value to the two
/// FORMS a baseline can be named by — `pb-` and seventeen lowercase hexadecimal digits,
/// which is the id this emulator mints too
/// (`crate::state::patch_baselines::mint_baseline_id`), or a value opening with `arn` — and
/// publishes that alternation with the pair it is written in. Matched as a WHOLE value
/// ([`Constraint::WholeValuePattern`]), because the pair the service publishes does not
/// enclose the alternation: a value that merely OPENS with a well-formed id is not one.
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-patch-baseline-delete-id-charset-grammar` steps `task#2` and `task#4`): a
/// `baselineId` carrying a character after a well-formed id is refused with this expression
/// quoted, the pair included — and refused at all, where the character set the model
/// declares admits it.
const BASELINE_ID_PATTERN: &str = "^(pb-[0-9a-f]{17})|(arn.*)$";

/// The run of characters a NAME a caller chooses is held to, as the model declares it
/// (`smithy_query(query="shape",shape="PatchGroup")`; `ActivationDefaultInstanceName`
/// carries the same text), and as this service publishes it: a refusal of a patch group
/// outside it quotes the expression with the pair, so the sentence states the whole-value
/// match it was refused for rather than a run a rejected value contains.
const CHOSEN_NAME_PATTERN: &str = r"^([\p{L}\p{Z}\p{N}_.:/=+\-@]*)$";

/// The target a Session Manager connection is opened to, as the live service publishes it for
/// `StartSession`'s own parameter: this checkout's model bounds `SessionTarget` by its length
/// alone and declares no expression at all
/// (`smithy_query(query="shape",shape="SessionTarget")`), while the service holds the value to
/// the characters the addresses it connects to are spelled with — a managed-node id, a
/// hybrid-node id, and the colon-separated address of a container target — and publishes the
/// expression with the whole-value pair it is written in.
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-sshp-traj-session-manager-ssh-document-and-state-mistakes` step `task#2`): a
/// `StartSession` whose `Target` carries a character outside this expression is refused with
/// it quoted, the anchors included — before anything about the target's CONNECTIVITY is read,
/// which is the other condition that operation refuses and a different claim about the
/// request.
const SESSION_TARGET_PATTERN: &str = "^[a-zA-Z0-9_:-]{1,400}$";

/// The reason a session is opened for, as the model declares it and as the service publishes
/// it — the whole-value pair included (`smithy_query(query="shape",shape="SessionReason")`:
/// `length 1..256` with this pattern, which is that band written as an expression).
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-start-session-reason-length-bounds` step `task#2`): a `Reason` past the band is
/// refused for the ceiling AND for this expression, which is quoted with the anchors.
const SESSION_REASON_PATTERN: &str = "^.{1,256}$";

/// The value a SESSION filter carries, as the live service publishes it for
/// `SessionFilter$value`: this checkout's model bounds the shape by its length alone and
/// declares no expression (`smithy_query(query="shape",shape="SessionFilterValue")`:
/// `length 1..400`), while the service holds the value to that band written as the expression
/// it publishes, the whole-value pair included — the form this model itself declares for the
/// length-bounded strings it does publish an expression for ([`SESSION_REASON_PATTERN`]).
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-describe-sessions-filter-value-length-bounds` step `task#2`): a filter `value` past
/// the band is refused for the ceiling AND for this expression.
const SESSION_FILTER_VALUE_PATTERN: &str = "^.{1,400}$";

/// The id a Session Manager session is addressed by, as the live service publishes it: this
/// checkout's model bounds `SessionId` by its length alone and declares no expression
/// (`smithy_query(query="shape",shape="SessionId")`: `length 1..96`), while the service holds
/// the value to the grammar a session id is spelled with — the alphanumerics and the
/// punctuation a principal's name and the draw appended to it carry — and publishes that
/// expression with the whole-value pair it is written in.
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-resume-session-id-length-bound` step `task#3`): a `ResumeSession` whose `SessionId` is
/// EMPTY breaks the floor and this expression at once and is refused with TWO clauses about
/// that one member, the floor first and the expression second.
///
/// Every id this service mints for a session is inside it
/// (`crate::state::sessions::mint_session_id` draws alphanumerics, `-`, `_`, `.` and `@`), so
/// no session a caller was handed is refused by it.
const SESSION_ID_PATTERN: &str = "^[a-zA-Z0-9-_:+@.=,]{1,105}$";

/// The step name a per-node Run Command read asks about, as the live service publishes it for
/// `GetCommandInvocation`'s own `PluginName` parameter: this checkout's model bounds
/// `CommandPluginName` by a length FLOOR alone and declares neither a ceiling nor an
/// expression (`smithy_query(query="shape",shape="CommandPluginName")`), while the service
/// holds the value to a band of 4 to 128 characters and publishes that band as the expression
/// it is written in, the whole-value pair included.
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-get-command-invocation-plugin-name-length-bound`): a `pluginName` that is too short is
/// refused for the expression AND for the floor, and one that is too long for the expression
/// AND for the ceiling — before anything about the command or the node is resolved, which is a
/// different claim about the request.
const COMMAND_PLUGIN_NAME_PATTERN: &str = "^.{4,128}$";

/// The value a command history filter carries, as the live service publishes it for
/// `CommandFilter$value`: this checkout's model bounds the shape by its length alone and
/// declares no expression (`smithy_query(query="shape",shape="CommandFilterValue")`:
/// `length 1..128`), while the service holds the value to that band written as the expression
/// it publishes, the whole-value pair included — the form this model itself declares for the
/// length-bounded strings it does publish an expression for (`SessionReason` is
/// `length 1..256` with `pattern ^.{1,256}$`).
const COMMAND_FILTER_VALUE_PATTERN: &str = "^.{1,128}$";

/// `com.amazonaws.ssm#OpsAggregatorType`'s expression as the model declares it
/// (`smithy_query(query="shape",shape="OpsAggregatorType")`), which this service publishes
/// with the `^` it OPENS with and without the `$` it closes with.
///
/// RECORDED BEHAVIOUR (corpus `simparity-behavioral-aws-v1`, unit
/// `ssm.get-ops-summary-invalid-aggregator-rejected`): an `AggregatorType` outside it is
/// refused with the clause `Member must satisfy regular expression pattern:
/// ^(range|count|sum)` — the opening anchor is part of the expression the service publishes
/// and only the closing one is the model's own wrapping.
const OPS_AGGREGATOR_TYPE_PATTERN: &str = "^(range|count|sum)$";

/// `com.amazonaws.ssm#MetadataKey`'s expression as the model declares it
/// (`smithy_query(query="shape",shape="MetadataMap")`: the key targets `MetadataKey`,
/// `length 1..256`, `pattern ^(?!\s*$).+$`), which this service publishes with the `^` it
/// OPENS with and without the `$` it closes with.
///
/// RECORDED BEHAVIOUR (corpus `simparity-behavioral-aws-v1`, unit
/// `ssm.update-ops-metadata-invalid-argument-rejected`): a whitespace-only metadata key is
/// refused with the clause `Member must satisfy regular expression pattern: ^(?!\s*$).+` —
/// the opening anchor is part of the expression the service publishes, and the negative
/// lookahead it opens needs it, while only the closing one is the model's own wrapping.
///
/// Declared ONCE for the whole service, at the key shape's own home
/// (`crate::state::ops_metadata`), which holds a key to it and quotes the same text through
/// [`quoted_pattern`] for the clauses a HANDLER words about a map's KEY.
const METADATA_KEY_PATTERN: &str = crate::state::ops_metadata::METADATA_KEY_PATTERN;

/// `com.amazonaws.ssm#ExecutionPreviewId`'s expression as the model declares it
/// (`smithy_query(query="shape",shape="ExecutionPreviewId")`: `length 36..36` with this
/// pattern), which this service publishes without the whole-value pair the model wrote
/// around it.
const EXECUTION_PREVIEW_ID_PATTERN: &str =
    "^[a-fA-F0-9]{8}-[a-fA-F0-9]{4}-[a-fA-F0-9]{4}-[a-fA-F0-9]{4}-[a-fA-F0-9]{12}$";

/// `com.amazonaws.ssm#ParameterStringFilterKey`'s expression as the model declares it
/// (`smithy_query(query="shape",shape="ParameterStringFilterKey")`: `length 1..132` with this
/// pattern), which this service publishes as the bare alternation inside it — without the
/// whole-value pair AND without the group the model wrapped that alternation in
/// ([`PUBLISHED_WITHOUT_THE_WRAPPING_GROUP`]).
const PARAMETER_STRING_FILTER_KEY_PATTERN: &str =
    "^(tag:.+|Name|Type|KeyId|Path|Label|Tier|DataType)$";

/// `com.amazonaws.ssm#MaxConcurrency`'s expression as the model declares it
/// (`smithy_query(query="shape",shape="MaxConcurrency")`: `length 1..7` with this pattern),
/// which this service publishes as declared — the whole-value pair included, so the grammar a
/// clause hands a caller admits exactly the values the service accepts.
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-association-target-location-targets-max-concurrency-pattern` step `task#1`): a
/// `CreateAssociation` whose target location carries a concurrency outside the expression is
/// refused with it quoted, the anchors included.
///
/// One text, which every concurrency member of this service targets — the rate control of a
/// command, of an automation, of a maintenance-window task and of a target location alike —
/// so publishing it belongs to the expression, as it does for every other entry of
/// [`PUBLISHED_AS_DECLARED`].
const MAX_CONCURRENCY_PATTERN: &str = "^([1-9][0-9]*|[1-9][0-9]%|[1-9]%|100%)$";

/// `com.amazonaws.ssm#AssociationVersion`'s expression as the model declares it
/// (`smithy_query(query="shape",shape="AssociationVersion")`), which this service publishes
/// as the bare alternation the model's own GROUP encloses — without the whole-value pair AND
/// without that group ([`PUBLISHED_WITHOUT_THE_WRAPPING_GROUP`]).
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-describe-association-version-pattern` step `task#4`): a `DescribeAssociation` whose
/// `AssociationVersion` is outside the alternation is refused quoting
/// `([$]LATEST)|([1-9][0-9]*)`, which is neither group the model wrote around it.
const ASSOCIATION_VERSION_PATTERN: &str = "^(([$]LATEST)|([1-9][0-9]*))$";

/// The expression a value of a MANAGED-NODE filter has to satisfy, which this service
/// publishes with the whole-value pair the model wrote it in: any run of 1 to 100000
/// characters.
///
/// The model declares it for the elements of the property describe's filter values
/// (`smithy_query(query="shape",shape="InstancePropertyFilterValue")`: `length 1..100000`
/// with this pattern) and declares nothing but a floor for the elements of the node
/// describe's (`InstanceInformationFilterValue`: `length 1..`), while the live service holds
/// both to the same set ([`NODE_FILTER_VALUE`]).
const NODE_FILTER_VALUE_PATTERN: &str = "^.{1,100000}$";

/// The expressions this service publishes exactly as the model declares them, the outer
/// anchors included — every other expression is published without the whole-value pair the
/// model wrote around it ([`quoted_pattern`]).
///
/// Keyed by the EXPRESSION rather than by a member, because what a service publishes belongs
/// to the shape: the same text is quoted the same way wherever that shape is carried.
const PUBLISHED_AS_DECLARED: &[&str] = &[
    OPS_ITEM_ID_PATTERN,
    COMMAND_ID_PATTERN,
    INVENTORY_ITEM_TYPE_NAME_PATTERN,
    INVENTORY_ITEM_CAPTURE_TIME_PATTERN,
    ADDRESSED_DOCUMENT_NAME_PATTERN,
    DOCUMENT_VERSION_NAME_PATTERN,
    CONFIG_CONNECTOR_ARN_PATTERN,
    CLOUD_CONNECTOR_IAM_ROLE_ARN_PATTERN,
    CLOUD_CONNECTOR_ID_PATTERN,
    CHOSEN_NAME_PATTERN,
    SESSION_TARGET_PATTERN,
    SESSION_REASON_PATTERN,
    SESSION_FILTER_VALUE_PATTERN,
    SESSION_ID_PATTERN,
    COMMAND_PLUGIN_NAME_PATTERN,
    COMMAND_FILTER_VALUE_PATTERN,
    MAINTENANCE_WINDOW_ID_PATTERN,
    MAINTENANCE_WINDOW_UUID_PATTERN,
    MAINTENANCE_WINDOW_NAME_PATTERN,
    NODE_FILTER_VALUE_PATTERN,
    RESOURCE_DATA_SYNC_KMS_KEY_ARN_PATTERN,
    PARAMETER_KEY_ID_PATTERN,
    MAX_CONCURRENCY_PATTERN,
    BASELINE_ID_PATTERN,
];

/// The expressions this service publishes as the bare expression the model's own GROUP
/// encloses — the whole-value pair dropped, and with it the one group the model wrapped
/// inside that pair — which is one more form of the same reference data
/// [`PUBLISHED_AS_DECLARED`] carries, keyed by the expression for the same reason.
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-get-parameters-by-path-filter-key-length` step `task#5`): a `GetParametersByPath`
/// whose filter `Key` is empty is refused quoting
/// `tag:.+|Name|Type|KeyId|Path|Label|Tier|DataType` — neither the pair nor the group around
/// the alternation. A name a caller chooses is published the other way, the group included
/// ([`CHOSEN_NAME_PATTERN`]), so which form a shape is published with is reference data about
/// the SHAPE exactly as the two lists above are.
const PUBLISHED_WITHOUT_THE_WRAPPING_GROUP: &[&str] =
    &[PARAMETER_STRING_FILTER_KEY_PATTERN, ASSOCIATION_VERSION_PATTERN];

/// The expressions this service publishes with the anchor they OPEN with and without the one
/// they close with — one more form of the same reference data [`PUBLISHED_AS_DECLARED`]
/// carries, keyed by the expression for the same reason.
///
/// Which of the four forms a shape is published with cannot be read off the text, because
/// all of them are spelled `^…$` in the model: it is reference data about the SHAPE, so one
/// row holds for every member targeting it, in any operation.
const PUBLISHED_UNANCHORED_AT_THE_CLOSE: &[&str] =
    &[OPS_AGGREGATOR_TYPE_PATTERN, METADATA_KEY_PATTERN];

/// One constraint of a shape's stated set.
///
/// The classes the framework's own walk reports, so a clause built here carries the same
/// requirement sentence as one the walk reported
/// (`service_common::validation_message::requirement` over [`ViolationKind`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Constraint {
    /// The greatest length a value may have.
    MaxLength(i64),
    /// The least length a value may have.
    MinLength(i64),
    /// The greatest value a number may have.
    MaxValue(i64),
    /// The least value a number may have.
    MinValue(i64),
    /// The expression a value has to satisfy, as the model writes it where the model
    /// declares one and as the service publishes it where it does not.
    Pattern(&'static str),
    /// The expression a value has to satisfy AS A WHOLE, for a member the live service
    /// matches the published expression against the entire value rather than finding it
    /// anywhere inside one.
    ///
    /// Quoted exactly as [`Self::Pattern`] is — the clause is the same sentence about the
    /// same expression — and differs only in the CHECK: an expression whose own `^`…`$` pair
    /// does not enclose every branch of an alternation would accept a value that merely
    /// opens with one of them under a find ([`satisfies`]), while the service refuses it.
    WholeValuePattern(&'static str),
    /// The VALUES an enumerated type admits, as the model declares them — listed in a clause
    /// in the order this service lists a value set ([`in_hashed_enum_order`]'s derivation).
    EnumValues(&'static [&'static str]),
    /// The value has to be there at all — what a set stated at a collection says about an
    /// element of a list that is not `@sparse`.
    Present,
}

impl Constraint {
    /// The violation this constraint is reported as, with a `@pattern` already quoted the
    /// way this service publishes it.
    fn kind(self) -> ViolationKind {
        match self {
            Self::MaxLength(max) => ViolationKind::MaxLength(max),
            Self::MinLength(min) => ViolationKind::MinLength(min),
            Self::MaxValue(max) => ViolationKind::MaxValue(max.to_string()),
            Self::MinValue(min) => ViolationKind::MinValue(min.to_string()),
            Self::Pattern(regex) => ViolationKind::Pattern(quoted_pattern(regex)),
            Self::WholeValuePattern(regex) => ViolationKind::Pattern(quoted_pattern(regex)),
            // The ORDER a value set is listed in belongs to the enumerated type and is
            // derived from the values themselves, so a set nested inside a clause is listed
            // exactly as the clause about one value of that type lists it.
            Self::EnumValues(values) => ViolationKind::EnumValue(
                hashed_enum_order(values)
                    .into_iter()
                    .map(str::to_string)
                    .collect(),
            ),
            Self::Present => ViolationKind::MissingRequiredMember,
        }
    }

    /// Whether `value` breaks this constraint.
    ///
    /// A `@length` counts CHARACTERS and a `@pattern` is applied as a find, the way the
    /// framework's own walk applies both, so a constraint this module shares with the model
    /// is decided identically whichever layer sees it. A `@range` bound is read off the
    /// value's own digits, and a value that is not a number breaks no numeric bound: its
    /// member is one the codec already refused. A value the request carried is PRESENT by
    /// construction, so that constraint is never broken here.
    fn broken_by(self, value: &str) -> bool {
        match self {
            Self::MaxLength(max) => characters(value) > max,
            Self::MinLength(min) => characters(value) < min,
            Self::MaxValue(max) => value.parse::<i64>().is_ok_and(|number| number > max),
            Self::MinValue(min) => value.parse::<i64>().is_ok_and(|number| number < min),
            Self::Pattern(regex) => !satisfies(regex, value),
            Self::WholeValuePattern(regex) => !satisfies_as_a_whole(regex, value),
            Self::EnumValues(values) => !values.contains(&value),
            Self::Present => false,
        }
    }
}

/// How many characters `value` holds, as a `@length` counts one.
fn characters(value: &str) -> i64 {
    i64::try_from(value.chars().count()).unwrap_or(i64::MAX)
}

/// The constraints this checkout's MODEL declares for a shape: the SIGNATURE a member
/// targeting it is recognised by.
///
/// A row is keyed by it rather than by a member name because the set belongs to the SHAPE: a
/// member schema carries the constraints of the shape it targets (that is what the
/// framework's own walk validates against) and nothing of that shape's name, so the
/// constraints are what identifies it — and one row then holds for every member targeting
/// that shape. A member name would not: this model spells `instanceId` over two different
/// shapes, one of which is a hybrid-node id with a length band and an expression of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Declared {
    /// The `@pattern` the model declares, if it declares one.
    pattern: Option<&'static str>,
    /// `@length`'s minimum, if the model declares one.
    min_length: Option<i64>,
    /// `@length`'s maximum, if the model declares one.
    max_length: Option<i64>,
    /// `@range`'s minimum, if the model declares one.
    min_value: Option<i64>,
    /// `@range`'s maximum, if the model declares one.
    max_value: Option<i64>,
}

/// One SHAPE whose values the live service constrains beyond what this checkout's model
/// declares, with the constraints in the order its clauses state them.
#[derive(Debug)]
struct StatedShape {
    /// The shapes the constraints belong to — what the row is ABOUT, and what the tests
    /// below read the model for. More than one where this model declares the SAME id under
    /// two names, in which case the signature is the same for both and so is the set the
    /// service enforces.
    ///
    /// Read by the tests that hold the rows to the model rather than by the lookup, which
    /// recognises a member by what the model declares for it: the shape's NAME is nowhere in
    /// the runtime schemas, and a row that named no shape could not be checked against the
    /// model at all.
    #[cfg_attr(not(test), allow(dead_code))]
    shapes: &'static [&'static str],
    /// What this checkout's model declares for them, which a member carrying one is
    /// recognised by.
    declared: Declared,
    /// The member names this row holds at, or EMPTY when the signature alone names the
    /// shapes. Named only where OTHER shapes of this model declare the same constraints
    /// without being the same id — three shapes are bounded to exactly 36 characters and
    /// nothing else — in which case the pair (member name, signature) is what identifies
    /// the shape, and the test below pins that it does.
    members: &'static [&'static str],
    /// The operations this row holds for, or EMPTY for every operation carrying such a
    /// member. Named where what the service enforces is a property of the PARAMETER rather
    /// than of the shape alone — an API reference publishes a `Pattern` and a `Valid Range`
    /// per operation parameter, and one operation's can be wider or narrower than the shape
    /// this checkout's model gives every member targeting it — in which case every other
    /// operation keeps the model's own constraints.
    operations: &'static [&'static str],
    /// The constraints the live service enforces, in the order its clauses state them.
    constraints: &'static [Constraint],
}

/// One NESTED member whose stated constraint set is keyed by its PATH.
///
/// The schema-keyed rows above recognise a member by the constraints the model declares for
/// it ([`Declared`]), which is readable off a TOP-LEVEL member's own schema and off no
/// other: a member schema carries nothing of its target shape's members, so a member inside
/// a structure inside a list is reachable from no schema a refusal has in hand. Such a
/// member is keyed by the path the validating walk reports it at instead, with every step
/// into a collection element folded away ([`folded`]) so one row covers every position — and
/// by the OPERATIONS it holds for, because a path is not a shape: two operations spell the
/// same filter path over different value shapes.
#[derive(Debug)]
struct StatedPath {
    /// The operations this row holds for. Never empty, for the reason above.
    operations: &'static [&'static str],
    /// The member as a violation path names it, with its element steps folded away.
    member: &'static str,
    /// The shape the constraints belong to, read by the test that holds the rows to the
    /// model (see [`StatedShape::shapes`]).
    #[cfg_attr(not(test), allow(dead_code))]
    shape: &'static str,
    /// The constraints the live service enforces, in the order its clauses state them.
    constraints: &'static [Constraint],
}

/// One COLLECTION member whose ELEMENTS' constraint set this service states itself, rather
/// than leaving it to be read off the model.
///
/// Keyed by the member PATH, because the elements of a collection nested inside a structure
/// are reachable from no schema a refusal has in hand (a member schema carries nothing of
/// its target shape's members), and a path is the one thing every violation carries.
#[derive(Debug)]
struct StatedElements {
    /// The operations this row holds for, or EMPTY for every operation carrying the member —
    /// a row names them only where another operation spells the same path over another
    /// element shape.
    operations: &'static [&'static str],
    /// The collection member as a violation path names it, with every step into an element
    /// folded away ([`folded`]).
    collection: &'static str,
    /// The element shape the constraints belong to, read by the test that holds the rows to
    /// the model (see [`StatedShape::shapes`]).
    #[cfg_attr(not(test), allow(dead_code))]
    shape: &'static str,
    /// The element shape's whole set, in the order the nested list states it.
    constraints: &'static [Constraint],
}

/// `com.amazonaws.ssm#CommandId`: the modelled exact length, and the UUID the live service
/// requires, stated before it (recorded behaviour — fixtures
/// `ssm-ecsm-run-command-on-an-unmanaged-instance-refusals` and
/// `ssm-vscan-traj-send-command-validation-order`, where a `commandId` that is neither
/// refuses the expression first and the length second).
const COMMAND_ID: &[Constraint] = &[
    Constraint::Pattern(COMMAND_ID_PATTERN),
    Constraint::MaxLength(36),
    Constraint::MinLength(36),
];

/// `com.amazonaws.ssm#InstanceId`: the length band the live service holds a node id to, then
/// the expression the model declares (recorded behaviour — fixtures
/// `ssm-vscan-traj-inventory-entries-type-and-id-mistakes` and
/// `ssm-vscan-traj-patch-and-compliance-read-mistakes`, where a short `instanceId` refuses
/// the length first and the expression second).
///
/// The band is this crate's one statement of it (`crate::state::MANAGED_NODE_ID_MIN_LENGTH` /
/// `MANAGED_NODE_ID_MAX_LENGTH`, where the same recordings are cited), so a node id read out
/// of a FILTER and one read at an input member are held to the same bounds. It admits every
/// id the expression does — `i-` with 8 or 17 word characters is 10 or 19, `mi-` with 17 is
/// 20 — so no id this service mints or accepts is refused by it.
const INSTANCE_ID: &[Constraint] = &[
    Constraint::MaxLength(crate::state::MANAGED_NODE_ID_MAX_LENGTH),
    Constraint::MinLength(crate::state::MANAGED_NODE_ID_MIN_LENGTH),
    Constraint::Pattern(INSTANCE_ID_PATTERN),
];

/// `com.amazonaws.ssm#InstanceId` at the `instanceId` of the per-node Run Command read: the
/// expression first and the length band after it, which is the order that operation's OTHER
/// id is stated in too ([`COMMAND_ID`]) — recorded behaviour, corpus
/// `simparity-wire-aws-v1`, fixture `ssm-vscan-traj-send-command-validation-order` step
/// `task#10`, where `GetCommandInvocation` with an `instanceId` that is neither inside the
/// expression nor long enough refuses the expression first and the length second.
///
/// The band and the expression are the same ones every other member targeting this shape is
/// held to ([`INSTANCE_ID`]); only the ORDER the two clauses are stated in is this row's, and
/// it is keyed to the operation the recordings state that order for — the inventory and
/// patch reads' recorded refusals of the same shape state the band first, which is why the
/// shape-wide row keeps that order.
const RUN_COMMAND_INSTANCE_ID: &[Constraint] = &[
    Constraint::Pattern(INSTANCE_ID_PATTERN),
    Constraint::MaxLength(crate::state::MANAGED_NODE_ID_MAX_LENGTH),
    Constraint::MinLength(crate::state::MANAGED_NODE_ID_MIN_LENGTH),
];

/// `com.amazonaws.ssm#InstanceId` as an ELEMENT of `InstanceIdList`: the shape's own set,
/// and the presence every element of that list has to have (recorded behaviour — fixtures
/// `ssm-ecsm-run-command-on-an-unmanaged-instance-refusals` and
/// `ssm-vscan-traj-patch-and-compliance-read-mistakes`, where the whole set is stated at the
/// `instanceIds` member).
const INSTANCE_ID_ELEMENT: &[Constraint] = &[
    Constraint::MaxLength(crate::state::MANAGED_NODE_ID_MAX_LENGTH),
    Constraint::MinLength(crate::state::MANAGED_NODE_ID_MIN_LENGTH),
    Constraint::Pattern(INSTANCE_ID_PATTERN),
    Constraint::Present,
];

/// `com.amazonaws.ssm#DocumentVersion`: the expression the model declares, then the length
/// the live service holds a version to (recorded behaviour — fixtures
/// `ssm-execution-preview-automation-workflow` and
/// `ssm-execution-preview-invalid-document-error`, where a `documentVersion` that is neither
/// `$LATEST`, `$DEFAULT` nor a number refuses the expression first and the length second).
///
/// The length admits every version the expression does but a number of nine digits or more.
const DOCUMENT_VERSION: &[Constraint] = &[
    Constraint::Pattern(DOCUMENT_VERSION_PATTERN),
    Constraint::MaxLength(8),
];

/// `com.amazonaws.ssm#OpsItemEventFilterValue`: the set the model declares for the elements
/// of an OpsItem event filter's values, stated at the values member (recorded behaviour —
/// fixtures `ssm-ops-item-events-error-paths` and `ssm-opsitem-read-apis-on-unknown-id`,
/// where the clause states no value at all).
const OPS_ITEM_EVENT_FILTER_VALUE: &[Constraint] = &[
    Constraint::MaxLength(15),
    Constraint::MinLength(1),
    Constraint::Pattern(OPS_ITEM_ID_PATTERN),
];

/// The page size a patch-compliance read serves at most, which the live service holds below
/// the maximum this checkout's model declares (recorded behaviour — fixture
/// `ssm-vscan-traj-patch-and-compliance-read-mistakes` step `task#4`, where
/// `DescribeInstancePatches` with a `MaxResults` of 101 is refused with a ceiling of 50).
/// The floor is the model's own, so it is stated exactly where the model would state it.
const PATCH_COMPLIANCE_PAGE_SIZE: &[Constraint] =
    &[Constraint::MaxValue(50), Constraint::MinValue(10)];

/// The document name the execution preview admits: the expression the live service
/// publishes for that parameter, which is wider than the shape this checkout's model gives
/// it (recorded behaviour — fixture `ssm-execution-preview-invalid-document-error` step
/// `task#1`).
const PREVIEW_DOCUMENT_NAME: &[Constraint] =
    &[Constraint::Pattern(ADDRESSED_DOCUMENT_NAME_PATTERN)];

/// The `Name` of one `Requires` entry a document declares: the expression the live service
/// publishes for a document a request ADDRESSES ([`ADDRESSED_DOCUMENT_NAME_PATTERN`]), which
/// is wider than the shape this checkout's model gives that member
/// (`smithy_query(query="shape",shape="DocumentRequires")`: the `Name` targets `DocumentARN`).
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `create-document-requires-name-grammar`): a `CreateDocument` whose required document's
/// `Name` carries a character the expression does not admit is refused with that expression
/// quoted, the anchors included and the upper bound of 200 in it (step `task#3`), a name
/// SHORTER than the three characters the expression spells is refused for the expression
/// alone (step `task#4`), and one past the 200 it spells is refused for the expression AND
/// for that ceiling (step `task#5`) — so the band the service holds the name to is one
/// character to 200, where the expression's own floor of three is stated by the expression
/// alone.
const DOCUMENT_REQUIRES_NAME: &[Constraint] = &[
    Constraint::Pattern(ADDRESSED_DOCUMENT_NAME_PATTERN),
    Constraint::MaxLength(200),
    Constraint::MinLength(1),
];

/// `com.amazonaws.ssm#SessionTarget` at the `target` a session START names: the expression the
/// live service publishes for that parameter ([`SESSION_TARGET_PATTERN`]), then the length
/// band the model declares for the shape — the same order the other two ids this service
/// states an expression and a band for are stated in ([`COMMAND_ID`]).
///
/// Scoped to the operation whose parameter the expression belongs to: the sibling connection
/// report asks about "the managed node ID" and refuses a value outside THAT narrower form in
/// its own sentence ([`crate::state::sessions::INVALID_TARGET_ID_FORMAT`]), so the two are not
/// one rule about the shape.
const SESSION_TARGET: &[Constraint] = &[
    Constraint::Pattern(SESSION_TARGET_PATTERN),
    Constraint::MaxLength(400),
    Constraint::MinLength(1),
];

/// `com.amazonaws.ssm#SessionTarget` at the `target` the CONNECTION report asks about: the
/// length band the model declares for the shape, then the expression the live service
/// publishes for that parameter ([`SESSION_TARGET_PATTERN`]) — the LENGTH FIRST, where the
/// session START states the same two clauses the other way round ([`SESSION_TARGET`]).
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-connection-status-target-length-bounds` step `task#2`): a `GetConnectionStatus` whose
/// `Target` is EMPTY breaks the floor and the expression at once and is refused with TWO
/// clauses about that one member, the floor first and the expression second.
///
/// What this report makes of a target the expression ADMITS is the OPERATION's own and not a
/// shape-level constraint: it asks about "the managed node ID", so a value inside the
/// expression that is no node id is refused in its own sentence
/// ([`crate::state::sessions::INVALID_TARGET_ID_FORMAT`]) after this boundary let it through.
const CONNECTION_STATUS_TARGET: &[Constraint] = &[
    Constraint::MaxLength(400),
    Constraint::MinLength(1),
    Constraint::Pattern(SESSION_TARGET_PATTERN),
];

/// `com.amazonaws.ssm#SessionReason`: the band the model declares for the reason a session is
/// opened for, then the expression it declares beside it ([`SESSION_REASON_PATTERN`]) — the
/// LENGTH FIRST, the ceiling before the floor, which is the order the other member of the
/// session plane stated as a band and an expression states them in
/// ([`CONNECTION_STATUS_TARGET`]).
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-start-session-reason-length-bounds` step `task#2`): a `Reason` past the band is
/// refused with TWO clauses about that one member, the ceiling first and the expression
/// second. The model declares both halves, so the row only fixes which clauses are stated
/// and in which order.
const SESSION_REASON: &[Constraint] = &[
    Constraint::MaxLength(256),
    Constraint::MinLength(1),
    Constraint::Pattern(SESSION_REASON_PATTERN),
];

/// `com.amazonaws.ssm#SessionFilterValue`: the band the model declares for a session filter's
/// value, then the expression the live service publishes for it
/// ([`SESSION_FILTER_VALUE_PATTERN`]) — the same order the two other members of the session
/// plane are stated in ([`CONNECTION_STATUS_TARGET`], [`SESSION_REASON`]).
const SESSION_FILTER_VALUE: &[Constraint] = &[
    Constraint::MaxLength(400),
    Constraint::MinLength(1),
    Constraint::Pattern(SESSION_FILTER_VALUE_PATTERN),
];

/// `com.amazonaws.ssm#SessionId`: the band the model declares for a session's id, then the
/// grammar the live service publishes for it ([`SESSION_ID_PATTERN`]) — the LENGTH FIRST, the
/// ceiling before the floor, which is the order every other member of the session plane
/// stated as a band and an expression states them in ([`CONNECTION_STATUS_TARGET`],
/// [`SESSION_REASON`], [`SESSION_FILTER_VALUE`]).
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-resume-session-id-length-bound` step `task#3`): an EMPTY `SessionId` is refused with
/// TWO clauses about that one member, the floor first and the expression second.
const SESSION_ID: &[Constraint] = &[
    Constraint::MaxLength(96),
    Constraint::MinLength(1),
    Constraint::Pattern(SESSION_ID_PATTERN),
];

/// `com.amazonaws.ssm#CommandPluginName`: the expression the live service publishes for the
/// step name ([`COMMAND_PLUGIN_NAME_PATTERN`]), then the band it holds that name to — the
/// ceiling the model declares none of, and the floor it does. The expression first, which is
/// the order the other two ids of the per-node Run Command read are stated in
/// ([`COMMAND_ID`], [`RUN_COMMAND_INSTANCE_ID`]).
const COMMAND_PLUGIN_NAME: &[Constraint] = &[
    Constraint::Pattern(COMMAND_PLUGIN_NAME_PATTERN),
    Constraint::MaxLength(128),
    Constraint::MinLength(4),
];

/// The id of a maintenance window: the expression the service publishes for it, then the
/// fixed length the model declares.
///
/// The EXPRESSION FIRST, which is the order every recorded refusal of the maintenance-window
/// plane states the two clauses in — corpus `simparity-wire-aws-v1`, fixtures
/// `ssm-delete-maintenance-window-id-pattern-and-legal-neighbour`,
/// `ssm-maintenance-window-delete-window-id-length` and
/// `ssm-cancel-maintenance-window-execution-id-length-bounds`, where an id that is neither
/// the published form nor the declared length refuses the expression first and the length
/// second. (The order belongs to the PARAMETER: the managed-node id of the inventory and
/// patch reads is recorded the other way round, which is why [`INSTANCE_ID`] keeps it.)
const MAINTENANCE_WINDOW_ID: &[Constraint] = &[
    Constraint::Pattern(MAINTENANCE_WINDOW_ID_PATTERN),
    Constraint::MaxLength(20),
    Constraint::MinLength(20),
];

/// The id of one of a maintenance window's PARTS — an execution, one task of an execution,
/// one invocation of such a task, a registered target or a registered task: the UUID the
/// service publishes for it ([`MAINTENANCE_WINDOW_UUID_PATTERN`]), then the fixed length the
/// model declares, in the order [`MAINTENANCE_WINDOW_ID`] states its own two clauses in.
///
/// A value of exactly 36 characters that is not that form breaks the expression alone, and a
/// shorter or longer one breaks the expression and the one length bound it falls outside.
const MAINTENANCE_WINDOW_UUID: &[Constraint] = &[
    Constraint::Pattern(MAINTENANCE_WINDOW_UUID_PATTERN),
    Constraint::MaxLength(36),
    Constraint::MinLength(36),
];

/// The id of a CLOUD CONNECTOR: the fixed length the model declares, longest bound first, and
/// then the expression the service publishes for it ([`CLOUD_CONNECTOR_ID_PATTERN`]).
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-delete-cloud-connector-id-length-bounds` step `task#2`): a `DeleteCloudConnector`
/// whose `cloudConnectorId` is one character short states the LENGTH clause first and the
/// expression second — the other way round from the maintenance-window ids above, which is
/// why this shape carries a set of its own. The model declares both halves, so the row only
/// fixes the order they are stated in.
const CLOUD_CONNECTOR_ID: &[Constraint] = &[
    Constraint::MaxLength(36),
    Constraint::MinLength(36),
    Constraint::Pattern(CLOUD_CONNECTOR_ID_PATTERN),
];

/// The name a maintenance window, one of its targets or one of its tasks carries: the
/// expression the service publishes for it, then the band the model declares, in the order
/// [`MAINTENANCE_WINDOW_ID`] states its own two clauses in (recorded behaviour — fixture
/// `ssm-maintenance-window-name-length-bounds` step `task#1`, where a `Name` shorter than
/// the floor refuses the expression first and the floor second).
const MAINTENANCE_WINDOW_NAME: &[Constraint] = &[
    Constraint::Pattern(MAINTENANCE_WINDOW_NAME_PATTERN),
    Constraint::MaxLength(128),
    Constraint::MinLength(3),
];

/// `com.amazonaws.ssm#InventoryItemTypeName`: the expression the model declares, then the
/// length band it declares with it — the EXPRESSION FIRST.
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-delete-inventory-type-name-length-bound` step `task#3`): a `TypeName` that is neither
/// inside the expression nor long enough is refused with TWO clauses about that one member,
/// the expression first and the length second. The model declares both halves, so the row
/// only fixes the order they are stated in.
const INVENTORY_ITEM_TYPE_NAME: &[Constraint] = &[
    Constraint::Pattern(INVENTORY_ITEM_TYPE_NAME_PATTERN),
    Constraint::MaxLength(100),
    Constraint::MinLength(1),
];

/// `com.amazonaws.ssm#InventoryItemCaptureTime` at the `captureTime` of an inventory item a
/// put writes: the expression the model declares for it
/// ([`INVENTORY_ITEM_CAPTURE_TIME_PATTERN`]), then the LENGTH the live service holds a capture
/// time to — 20 characters, which is the whole of the one instant that expression admits, and
/// which this checkout's model declares nothing of
/// (`smithy_query(query="shape",shape="InventoryItemCaptureTime")` carries the pattern alone).
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-put-inventory-capture-time-pattern` step `task#2`): a `CaptureTime` of 24 characters
/// carrying a fraction of a second is refused with TWO clauses about that one member, the
/// expression first and the ceiling second.
const INVENTORY_ITEM_CAPTURE_TIME: &[Constraint] = &[
    Constraint::Pattern(INVENTORY_ITEM_CAPTURE_TIME_PATTERN),
    Constraint::MaxLength(20),
];

/// `com.amazonaws.ssm#ExecutionPreviewId`: the expression the service publishes for the id of
/// an execution preview, then the fixed length the model declares beside it — the EXPRESSION
/// FIRST, which is the order every other id of this service whose model declares both halves
/// is stated in ([`MAINTENANCE_WINDOW_ID`], [`MAINTENANCE_WINDOW_UUID`]).
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-get-execution-preview-id-length-bounds` step `task#4`): a `GetExecutionPreview` whose
/// `ExecutionPreviewId` is one character past the fixed length is refused with TWO clauses
/// about that one member, the expression first and the ceiling second. The model declares
/// both halves, so the row only fixes the order they are stated in.
const EXECUTION_PREVIEW_ID: &[Constraint] = &[
    Constraint::Pattern(EXECUTION_PREVIEW_ID_PATTERN),
    Constraint::MaxLength(36),
    Constraint::MinLength(36),
];

/// `com.amazonaws.ssm#ParameterKeyId`: the expression the model declares for the key a
/// `SecureString` is sealed under ([`PARAMETER_KEY_ID_PATTERN`]), then the band it declares
/// beside it — the EXPRESSION FIRST, the ceiling before the floor, which is the order every
/// other member of this service whose set carries both is stated in
/// ([`INVENTORY_ITEM_TYPE_NAME`], [`PARAMETER_STRING_FILTER_KEY`],
/// [`RESOURCE_DATA_SYNC_KMS_KEY_ARN`]).
///
/// RECORDED BEHAVIOUR (corpus `simparity-behavioral-aws-v1`, check
/// `kms__ssm.put-parameter-key-id-outside-one-to-256-chars-rejected`): a `KeyId` that is
/// EMPTY breaks the expression and the floor at once and is refused with TWO clauses about
/// that one member, the expression first and the floor second. The model declares both
/// halves, so the row only fixes the order they are stated in.
const PARAMETER_KEY_ID: &[Constraint] = &[
    Constraint::Pattern(PARAMETER_KEY_ID_PATTERN),
    Constraint::MaxLength(256),
    Constraint::MinLength(1),
];

/// `com.amazonaws.ssm#OpsItemArn`: the expression the live service holds the ARN an OpsItem
/// is addressed by to ([`OPS_ITEM_ARN_PATTERN`]), then the band the model declares beside
/// it — the EXPRESSION FIRST, the ceiling before the floor, which is the order every other
/// member of this service whose set carries both is stated in ([`EXECUTION_PREVIEW_ID`],
/// [`PARAMETER_STRING_FILTER_KEY`]).
///
/// The expression admits every ARN this emulator mints for an OpsItem
/// (`crate::state::ops_items::ops_item_arn`), so no ARN it hands a caller is refused by it,
/// and the band admits every ARN the expression does: the shortest it can spell is 45
/// characters.
const OPS_ITEM_ARN: &[Constraint] = &[
    Constraint::Pattern(OPS_ITEM_ARN_PATTERN),
    Constraint::MaxLength(2048),
    Constraint::MinLength(20),
];

/// `com.amazonaws.ssm#OpsMetadataArn`: the expression the model declares for the ARN an
/// OpsMetadata object is addressed by ([`OPS_METADATA_ARN_PATTERN`]), then the band it
/// declares beside it — the EXPRESSION FIRST, the ceiling before the floor, which is the order
/// every other member of this service whose set carries both is stated in
/// ([`EXECUTION_PREVIEW_ID`], [`PARAMETER_STRING_FILTER_KEY`]).
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-delete-ops-metadata-arn-length-bound` step `task#3`): a `DeleteOpsMetadata` whose
/// `OpsMetadataArn` is EMPTY breaks the expression and the floor at once and is refused with
/// TWO clauses about that one member, the expression first and the floor second. The model
/// declares both halves, so the row only fixes the order they are stated in.
const OPS_METADATA_ARN: &[Constraint] = &[
    Constraint::Pattern(OPS_METADATA_ARN_PATTERN),
    Constraint::MaxLength(1011),
    Constraint::MinLength(1),
];

/// Every SHAPE of this service whose stated constraint set is its own.
///
/// `com.amazonaws.ssm#BaselineId`: the grammar the live service publishes for the
/// `baselineId` of a patch-baseline operation ([`BASELINE_ID_PATTERN`]), then the length band
/// the model declares beside it — the EXPRESSION FIRST, the ceiling before the floor, which
/// is the order every other id of this service whose set carries both is stated in
/// ([`MAINTENANCE_WINDOW_ID`], [`EXECUTION_PREVIEW_ID`]).
///
/// The band admits every value the grammar does: a bare id is exactly 20 characters and an
/// ARN of a baseline of this service is 60-odd.
const BASELINE_ID: &[Constraint] = &[
    Constraint::WholeValuePattern(BASELINE_ID_PATTERN),
    Constraint::MaxLength(128),
    Constraint::MinLength(20),
];

const STATED_SHAPES: &[StatedShape] = &[
    StatedShape {
        shapes: &["com.amazonaws.ssm#OpsMetadataArn"],
        declared: Declared {
            pattern: Some(OPS_METADATA_ARN_PATTERN),
            min_length: Some(1),
            max_length: Some(1011),
            min_value: None,
            max_value: None,
        },
        members: &[],
        operations: &[],
        constraints: OPS_METADATA_ARN,
    },
    StatedShape {
        shapes: &["com.amazonaws.ssm#OpsItemArn"],
        declared: Declared {
            pattern: Some(r"^arn:(aws[a-zA-Z-]*)?:ssm:[a-z0-9-\.]{0,63}:[0-9]{12}:opsitem"),
            min_length: Some(20),
            max_length: Some(2048),
            min_value: None,
            max_value: None,
        },
        members: &[],
        // The two operations whose INPUT carries one
        // (`smithy_query(query="operation",operation="GetOpsItem,UpdateOpsItem")`); the
        // create REPORTS an ARN and takes none. Named because the expression is the one the
        // service publishes rather than the one the model declares.
        operations: &["GetOpsItem", "UpdateOpsItem"],
        constraints: OPS_ITEM_ARN,
    },
    StatedShape {
        shapes: &["com.amazonaws.ssm#CommandId"],
        declared: Declared {
            pattern: None,
            min_length: Some(36),
            max_length: Some(36),
            min_value: None,
            max_value: None,
        },
        members: &["commandId"],
        operations: &[],
        constraints: COMMAND_ID,
    },
    StatedShape {
        // The per-node Run Command read states this shape's two clauses the other way round
        // ([`RUN_COMMAND_INSTANCE_ID`]), so it is matched before the shape-wide row below:
        // the lookup takes the first row whose signature, member and operation all hold.
        shapes: &["com.amazonaws.ssm#InstanceId"],
        declared: Declared {
            pattern: Some(INSTANCE_ID_PATTERN),
            min_length: None,
            max_length: None,
            min_value: None,
            max_value: None,
        },
        members: &["instanceId"],
        operations: &["GetCommandInvocation"],
        constraints: RUN_COMMAND_INSTANCE_ID,
    },
    StatedShape {
        // `NodeId` is the same managed-node id under a second name: it declares the same
        // expression, so the band the service holds one to is the same band.
        shapes: &["com.amazonaws.ssm#InstanceId", "com.amazonaws.ssm#NodeId"],
        declared: Declared {
            pattern: Some(INSTANCE_ID_PATTERN),
            min_length: None,
            max_length: None,
            min_value: None,
            max_value: None,
        },
        members: &[],
        operations: &[],
        constraints: INSTANCE_ID,
    },
    StatedShape {
        shapes: &["com.amazonaws.ssm#DocumentVersion"],
        declared: Declared {
            pattern: Some(DOCUMENT_VERSION_PATTERN),
            min_length: None,
            max_length: None,
            min_value: None,
            max_value: None,
        },
        members: &[],
        operations: &[],
        constraints: DOCUMENT_VERSION,
    },
    StatedShape {
        shapes: &["com.amazonaws.ssm#DocumentName"],
        declared: Declared {
            pattern: Some(DOCUMENT_NAME_PATTERN),
            min_length: None,
            max_length: None,
            min_value: None,
            max_value: None,
        },
        members: &["documentName"],
        operations: &["StartExecutionPreview"],
        constraints: PREVIEW_DOCUMENT_NAME,
    },
    StatedShape {
        shapes: &["com.amazonaws.ssm#PatchComplianceMaxResults"],
        declared: Declared {
            pattern: None,
            min_length: None,
            max_length: None,
            min_value: Some(10),
            max_value: Some(100),
        },
        members: &["maxResults"],
        operations: &["DescribeInstancePatches"],
        constraints: PATCH_COMPLIANCE_PAGE_SIZE,
    },
    StatedShape {
        // The CONNECTION report states this shape's two clauses the other way round
        // ([`CONNECTION_STATUS_TARGET`]), so it is matched before the session START's row
        // below: the lookup takes the first row whose signature, member and operation all
        // hold.
        shapes: &["com.amazonaws.ssm#SessionTarget"],
        declared: Declared {
            pattern: None,
            min_length: Some(1),
            max_length: Some(400),
            min_value: None,
            max_value: None,
        },
        members: &["target"],
        operations: &["GetConnectionStatus"],
        constraints: CONNECTION_STATUS_TARGET,
    },
    StatedShape {
        shapes: &["com.amazonaws.ssm#SessionTarget"],
        declared: Declared {
            pattern: None,
            min_length: Some(1),
            max_length: Some(400),
            min_value: None,
            max_value: None,
        },
        members: &["target"],
        operations: &["StartSession"],
        constraints: SESSION_TARGET,
    },
    StatedShape {
        // The one parameter of this model that carries a session's reason, named because
        // another shape of this model could declare the same band and the same expression
        // without being the same id.
        shapes: &["com.amazonaws.ssm#SessionReason"],
        declared: Declared {
            pattern: Some(SESSION_REASON_PATTERN),
            min_length: Some(1),
            max_length: Some(256),
            min_value: None,
            max_value: None,
        },
        members: &["reason"],
        operations: &["StartSession"],
        constraints: SESSION_REASON,
    },
    StatedShape {
        // The one parameter of this model that carries a session's id. The grammar belongs
        // to the SHAPE — a session id is spelled the same way wherever one is carried — so
        // the row holds for every member targeting it, in any operation.
        shapes: &["com.amazonaws.ssm#SessionId"],
        declared: Declared {
            pattern: None,
            min_length: Some(1),
            max_length: Some(96),
            min_value: None,
            max_value: None,
        },
        members: &[],
        operations: &[],
        constraints: SESSION_ID,
    },
    StatedShape {
        shapes: &["com.amazonaws.ssm#CommandPluginName"],
        declared: Declared {
            pattern: None,
            min_length: Some(4),
            max_length: None,
            min_value: None,
            max_value: None,
        },
        members: &["pluginName"],
        operations: &[],
        constraints: COMMAND_PLUGIN_NAME,
    },
    StatedShape {
        shapes: &["com.amazonaws.ssm#MaintenanceWindowId"],
        declared: Declared {
            pattern: Some(MAINTENANCE_WINDOW_ID_PATTERN),
            min_length: Some(20),
            max_length: Some(20),
            min_value: None,
            max_value: None,
        },
        members: &[],
        operations: &[],
        constraints: MAINTENANCE_WINDOW_ID,
    },
    StatedShape {
        // The five ids of a maintenance window's parts declare ONE signature, so one row
        // holds for all of them: the same constraints in the same order, wherever one is
        // carried.
        shapes: &[
            "com.amazonaws.ssm#MaintenanceWindowExecutionId",
            "com.amazonaws.ssm#MaintenanceWindowExecutionTaskId",
            "com.amazonaws.ssm#MaintenanceWindowExecutionTaskInvocationId",
            "com.amazonaws.ssm#MaintenanceWindowTargetId",
            "com.amazonaws.ssm#MaintenanceWindowTaskId",
        ],
        declared: Declared {
            pattern: Some(MAINTENANCE_WINDOW_UUID_PATTERN),
            min_length: Some(36),
            max_length: Some(36),
            min_value: None,
            max_value: None,
        },
        members: &[],
        operations: &[],
        constraints: MAINTENANCE_WINDOW_UUID,
    },
    StatedShape {
        shapes: &["com.amazonaws.ssm#CloudConnectorId"],
        declared: Declared {
            pattern: Some(CLOUD_CONNECTOR_ID_PATTERN),
            min_length: Some(36),
            max_length: Some(36),
            min_value: None,
            max_value: None,
        },
        members: &[],
        operations: &[],
        constraints: CLOUD_CONNECTOR_ID,
    },
    StatedShape {
        // `BaselineName` declares the same signature without being the same shape, so the
        // row names the member and the operations whose parameter the recorded order
        // belongs to: every maintenance-window operation that takes a `Name`.
        shapes: &["com.amazonaws.ssm#MaintenanceWindowName"],
        declared: Declared {
            pattern: Some(MAINTENANCE_WINDOW_NAME_PATTERN),
            min_length: Some(3),
            max_length: Some(128),
            min_value: None,
            max_value: None,
        },
        members: &["name"],
        operations: &[
            "CreateMaintenanceWindow",
            "UpdateMaintenanceWindow",
            "RegisterTargetWithMaintenanceWindow",
            "RegisterTaskWithMaintenanceWindow",
            "UpdateMaintenanceWindowTarget",
            "UpdateMaintenanceWindowTask",
        ],
        constraints: MAINTENANCE_WINDOW_NAME,
    },
    StatedShape {
        // `IdempotencyToken` declares the same signature \u2014 the same UUID expression and the
        // same fixed length \u2014 without being the same shape, so the row names the member whose
        // recorded order it is about. A client token is a value the CALLER mints and this
        // service states no order for it.
        shapes: &["com.amazonaws.ssm#ExecutionPreviewId"],
        declared: Declared {
            pattern: Some(EXECUTION_PREVIEW_ID_PATTERN),
            min_length: Some(36),
            max_length: Some(36),
            min_value: None,
            max_value: None,
        },
        members: &["executionPreviewId"],
        operations: &[],
        constraints: EXECUTION_PREVIEW_ID,
    },
    StatedShape {
        // `OpsDataTypeName` is the same inventory type-name form under a second name \u2014 it
        // declares the same expression and the same band, so the clauses about one are
        // stated in the same order as the clauses about the other.
        shapes: &[
            "com.amazonaws.ssm#InventoryItemTypeName",
            "com.amazonaws.ssm#OpsDataTypeName",
        ],
        declared: Declared {
            pattern: Some(INVENTORY_ITEM_TYPE_NAME_PATTERN),
            min_length: Some(1),
            max_length: Some(100),
            min_value: None,
            max_value: None,
        },
        members: &[],
        operations: &[],
        constraints: INVENTORY_ITEM_TYPE_NAME,
    },
    StatedShape {
        shapes: &["com.amazonaws.ssm#ParameterKeyId"],
        declared: Declared {
            pattern: Some(PARAMETER_KEY_ID_PATTERN),
            min_length: Some(1),
            max_length: Some(256),
            min_value: None,
            max_value: None,
        },
        members: &[],
        operations: &[],
        constraints: PARAMETER_KEY_ID,
    },
    StatedShape {
        // The grammar belongs to the `baselineId` PARAMETER of Patch Manager's own
        // operations — the seven that take one, which are every operation of this model
        // carrying that member — so the row names them rather than holding for every member
        // this model gives the shape (an identity a listing REPORTS is no request value, and
        // this service states no set for one).
        shapes: &["com.amazonaws.ssm#BaselineId"],
        declared: Declared {
            pattern: Some(r"^[a-zA-Z0-9_\-:/]{20,128}$"),
            min_length: Some(20),
            max_length: Some(128),
            min_value: None,
            max_value: None,
        },
        members: &["baselineId"],
        operations: &[
            "DeletePatchBaseline",
            "GetPatchBaseline",
            "UpdatePatchBaseline",
            "RegisterDefaultPatchBaseline",
            "RegisterPatchBaselineForPatchGroup",
            "DeregisterPatchBaselineForPatchGroup",
            "DescribeEffectivePatchesForPatchBaseline",
        ],
        constraints: BASELINE_ID,
    },
];

/// `com.amazonaws.ssm#CommandFilterValue`: the expression the live service publishes for a
/// command filter's value, then the band it holds that value to.
///
/// This checkout's model bounds the shape by its length alone and declares no expression
/// (`smithy_query(query="shape",shape="CommandFilterValue")`: `length 1..128`), while the
/// service holds the value to the same band written as the expression it publishes — the form
/// this model itself declares for the length-bounded strings it does publish an expression
/// for (`SessionReason` is `length 1..256` with `pattern ^.{1,256}$`). The expression is
/// stated FIRST, which is the order the other members whose band the model declares and whose
/// expression it does not are stated in ([`COMMAND_ID`], [`COMMAND_PLUGIN_NAME`]).
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-list-command-invocations-filter-value-length-bounds`): a filter value one character
/// past the band is refused with TWO clauses about that one member.
const COMMAND_FILTER_VALUE: &[Constraint] = &[
    Constraint::Pattern(COMMAND_FILTER_VALUE_PATTERN),
    Constraint::MaxLength(128),
    Constraint::MinLength(1),
];

/// The version of the Automation runbook a maintenance window task runs: the expression the
/// live service publishes for that parameter
/// ([`MAINTENANCE_WINDOW_TASK_DOCUMENT_VERSION_PATTERN`]), which admits the two document
/// review labels the narrower alternation of every other document-version member does not.
///
/// The LENGTH half of [`DOCUMENT_VERSION`] is not stated here: the recorded refusal of this
/// parameter carries the expression clause alone.
const MAINTENANCE_WINDOW_TASK_DOCUMENT_VERSION: &[Constraint] =
    &[Constraint::Pattern(MAINTENANCE_WINDOW_TASK_DOCUMENT_VERSION_PATTERN)];

/// `com.amazonaws.ssm#ParameterStringFilterKey`: the expression the service publishes for a
/// parameter filter's key ([`PARAMETER_STRING_FILTER_KEY_PATTERN`]), then the band the model
/// declares beside it — the EXPRESSION FIRST, which is the order every other member of this
/// service whose model declares both halves is stated in ([`EXECUTION_PREVIEW_ID`],
/// [`MAINTENANCE_WINDOW_NAME`], [`INVENTORY_ITEM_TYPE_NAME`]), the ceiling before the floor.
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-get-parameters-by-path-filter-key-length` step `task#5`): a `GetParametersByPath`
/// whose filter `Key` is empty is refused with TWO clauses about that one member, the
/// expression first and the floor second. The model declares both halves, so the row only
/// fixes the order they are stated in.
const PARAMETER_STRING_FILTER_KEY: &[Constraint] = &[
    Constraint::Pattern(PARAMETER_STRING_FILTER_KEY_PATTERN),
    Constraint::MaxLength(132),
    Constraint::MinLength(1),
];

/// The expression the live service publishes for the encryption key a resource data sync's
/// S3 destination is written with: an ARN, written as the prefix every ARN opens with
/// followed by the rest of it.
///
/// This checkout's model declares the PREFIX alone
/// (`smithy_query(query="shape",shape="ResourceDataSyncS3Destination"`): the member targets
/// `ResourceDataSyncAWSKMSKeyARN`, `length 1..512`, `pattern ^arn:`), while the clause the
/// live service states names the whole expression it publishes for that member — the prefix
/// every ARN opens with and the rest of it — which is what a caller handed a bare key id has
/// to change the value into.
const RESOURCE_DATA_SYNC_KMS_KEY_ARN_PATTERN: &str = "arn:.*";

/// `com.amazonaws.ssm#ResourceDataSyncAWSKMSKeyARN`: the expression the live service publishes
/// for that member ([`RESOURCE_DATA_SYNC_KMS_KEY_ARN_PATTERN`]), then the band the model
/// declares beside it — the EXPRESSION FIRST, the ceiling before the floor, which is the order
/// every other member of this service whose set carries both is stated in
/// ([`PARAMETER_STRING_FILTER_KEY`], [`INVENTORY_ITEM_TYPE_NAME`]).
///
/// RECORDED BEHAVIOUR (corpus `simparity-behavioral-aws-v1`, unit
/// `ssm.resource-data-sync-bare-kms-key-id-rejected`): a destination carrying a bare key id
/// rather than a key ARN is refused with a clause naming that member and that expression.
const RESOURCE_DATA_SYNC_KMS_KEY_ARN: &[Constraint] = &[
    Constraint::Pattern(RESOURCE_DATA_SYNC_KMS_KEY_ARN_PATTERN),
    Constraint::MaxLength(512),
    Constraint::MinLength(1),
];

/// `com.amazonaws.ssm#ParameterStringFilterValue`: the band the model declares for the
/// elements of a parameter filter's values
/// (`smithy_query(query="shape",shape="ParameterStringFilterValueList")`: the member targets
/// `ParameterStringFilterValue`, `length 1..1024`), stated at the VALUES member that holds
/// them rather than at the element that broke the band — the grouping every other filter's
/// values of this service is stated with ([`MAINTENANCE_WINDOW_FILTER_VALUE`],
/// [`AUTOMATION_FILTER_VALUE`]), the ceiling before the floor.
const PARAMETER_STRING_FILTER_VALUE: &[Constraint] =
    &[Constraint::MaxLength(1024), Constraint::MinLength(1)];

/// `com.amazonaws.ssm#ParametersFilterValue`: the same band under the DEPRECATED filter's own
/// value shape (`smithy_query(query="shape",shape="ParametersFilterValueList")`: the member
/// targets `ParametersFilterValue`, `length 1..1024`), so the two spellings of one filter are
/// stated alike.
const PARAMETERS_FILTER_VALUE: &[Constraint] =
    &[Constraint::MaxLength(1024), Constraint::MinLength(1)];

/// Every NESTED member of this service whose stated constraint set is its own.
const STATED_PATHS: &[StatedPath] = &[
    StatedPath {
        // The one read whose `Filters` are a `SessionFilterList`
        // (`smithy_query(query="shape",shape="SessionFilter")`). Named because a path is not
        // a shape: the member sits inside a structure inside a list, whose target shape no
        // schema here can read, and other reads of this service spell a filter's `value`
        // over value shapes of their own.
        operations: &["DescribeSessions"],
        member: "filters.member.value",
        shape: "com.amazonaws.ssm#SessionFilterValue",
        constraints: SESSION_FILTER_VALUE,
    },
    StatedPath {
        // The one operation that declares what a document REQUIRES
        // (`smithy_query(query="operation",operation="CreateDocument,UpdateDocument")`: only
        // the create carries `Requires`). Named because the expression is this PARAMETER's
        // rather than the shape's, and because the member sits inside a structure inside a
        // list, whose target shape no schema here can read.
        operations: &["CreateDocument"],
        member: "requires.member.name",
        shape: "com.amazonaws.ssm#DocumentARN",
        constraints: DOCUMENT_REQUIRES_NAME,
    },
    StatedPath {
        // The two parameter reads whose `ParameterFilters` are a `ParameterStringFilterList`
        // (`smithy_query(query="shape",shape="ParameterStringFilter")` lists them), each of
        // which spells this path over that filter's key. Named because a path is not a
        // shape: the member sits inside a structure inside a list, whose target shape no
        // schema here can read.
        operations: &["GetParametersByPath", "DescribeParameters"],
        member: "parameterFilters.member.key",
        shape: "com.amazonaws.ssm#ParameterStringFilterKey",
        constraints: PARAMETER_STRING_FILTER_KEY,
    },
    StatedPath {
        // The one operation that WRITES inventory items, which is where a capture time is
        // carried. Named because a path is not a shape: the member sits inside a structure
        // inside a list, whose target shape no schema here can read.
        operations: &["PutInventory"],
        member: "items.member.captureTime",
        shape: "com.amazonaws.ssm#InventoryItemCaptureTime",
        constraints: INVENTORY_ITEM_CAPTURE_TIME,
    },
    StatedPath {
        // The two Run Command history reads, whose `Filters` carry this shape. Named because
        // the path alone is not a shape: other reads of this service spell a filter's
        // `value` over value shapes of their own.
        operations: &["ListCommands", "ListCommandInvocations"],
        member: "filters.member.value",
        shape: "com.amazonaws.ssm#CommandFilterValue",
        constraints: COMMAND_FILTER_VALUE,
    },
    StatedPath {
        // The two operations that WRITE a maintenance window task's invocation parameters,
        // which is where this parameter is carried. Named because the expression is this
        // PARAMETER's rather than the shape's: every other member targeting
        // `DocumentVersion` keeps the alternation the model declares.
        operations: &["RegisterTaskWithMaintenanceWindow", "UpdateMaintenanceWindowTask"],
        member: "taskInvocationParameters.automation.documentVersion",
        shape: "com.amazonaws.ssm#DocumentVersion",
        constraints: MAINTENANCE_WINDOW_TASK_DOCUMENT_VERSION,
    },
    StatedPath {
        // The one operation that WRITES a resource data sync's S3 destination, which is where
        // that destination's encryption key is carried. Named because a path is not a shape:
        // the member sits inside a structure, whose target shape no schema here can read.
        operations: &["CreateResourceDataSync"],
        member: "s3Destination.aWSKMSKeyARN",
        shape: "com.amazonaws.ssm#ResourceDataSyncAWSKMSKeyARN",
        constraints: RESOURCE_DATA_SYNC_KMS_KEY_ARN,
    },
];

/// `com.amazonaws.ssm#DocumentKeyValuesFilterValue`: the band the model declares for the
/// elements of a document filter's values
/// (`smithy_query(query="shape",shape="DocumentKeyValuesFilterValues")`: the member targets
/// `DocumentKeyValuesFilterValue`, `length 1..256`), stated at the VALUES member that holds
/// them rather than at the element that broke the band — the grouping every other filter's
/// values of this service is stated with ([`PARAMETER_STRING_FILTER_VALUE`],
/// [`MAINTENANCE_WINDOW_FILTER_VALUE`]), the ceiling before the floor.
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-list-documents-tag-filter-value-length-bounds` step `task#5`): a value past the
/// ceiling is stated at `filters.<n>.member.values` with the band nested inside it.
const DOCUMENT_FILTER_VALUE: &[Constraint] =
    &[Constraint::MaxLength(256), Constraint::MinLength(1)];

/// Every COLLECTION member of this service whose element set a clause states itself.
const STATED_ELEMENTS: &[StatedElements] = &[
    StatedElements {
        // `OpsMetadataFilter$Values`, the OpsMetadata listing's own filter values: a list
        // nested inside a structure element, so the set its elements have to satisfy is
        // reachable from no schema here. Named for the one read whose `Filters` carry them;
        // the other reads of this service spell `filters.member.values` over value shapes of
        // their own.
        operations: &["ListOpsMetadata"],
        collection: "filters.member.values",
        shape: "com.amazonaws.ssm#OpsMetadataFilterValue",
        constraints: OPS_METADATA_FILTER_VALUE,
    },
    StatedElements {
        // `DocumentKeyValuesFilter$Values` on the document listing, whose elements sit inside
        // a structure inside a list, so the set they have to satisfy is reachable from no
        // schema here. Named for the listing whose `Filters` are a
        // `DocumentKeyValuesFilterList`; the other reads of this service spell
        // `filters.member.values` over value shapes of their own.
        operations: &["ListDocuments"],
        collection: "filters.member.values",
        shape: "com.amazonaws.ssm#DocumentKeyValuesFilterValue",
        constraints: DOCUMENT_FILTER_VALUE,
    },
    StatedElements {
        // `ParameterStringFilter$Values` on the metadata describe, whose elements sit inside a
        // structure inside a list, so the set they have to satisfy is reachable from no schema
        // here. Named for the read whose filters carry them; the other reads of this service
        // spell `parameterFilters.member.values` over the same shape and are not recorded
        // here, so each keeps the framework's own clause until one is.
        operations: &["DescribeParameters"],
        collection: "parameterFilters.member.values",
        shape: "com.amazonaws.ssm#ParameterStringFilterValue",
        constraints: PARAMETER_STRING_FILTER_VALUE,
    },
    StatedElements {
        // `ParametersFilter$Values`, the DEPRECATED filter's values on the same read: the
        // same band under a value shape of its own, so the two spellings of one filter are
        // stated alike.
        operations: &["DescribeParameters"],
        collection: "filters.member.values",
        shape: "com.amazonaws.ssm#ParametersFilterValue",
        constraints: PARAMETERS_FILTER_VALUE,
    },
    StatedElements {
        operations: &[],
        collection: "instanceIds",
        shape: "com.amazonaws.ssm#InstanceId",
        constraints: INSTANCE_ID_ELEMENT,
    },
    StatedElements {
        // `OpsItemEventFilter$Values`. The sibling OpsItem reads spell `values` under a
        // `filters` member of their own over ANOTHER filter shape, so this row names the
        // operation whose filters carry these elements.
        operations: &["ListOpsItemEvents"],
        collection: "filters.member.values",
        shape: "com.amazonaws.ssm#OpsItemEventFilterValue",
        constraints: OPS_ITEM_EVENT_FILTER_VALUE,
    },
    StatedElements {
        // `NotificationConfig$NotificationEvents`, a list nested inside a structure member:
        // the set its elements have to satisfy is reachable from no schema here, so it is
        // stated as the data it is. Named for the operation whose input carries that
        // configuration.
        operations: &["SendCommand"],
        collection: "notificationConfig.notificationEvents",
        shape: "com.amazonaws.ssm#NotificationEvent",
        constraints: NOTIFICATION_EVENT,
    },
    StatedElements {
        // `MaintenanceWindowFilter$Values`, a list nested inside a structure element: no
        // schema here can read the set its elements have to satisfy, so it is stated as the
        // data it is. Named for the six reads whose `Filters` are a
        // `MaintenanceWindowFilterList` (`smithy_query(query="shape",
        // shape="MaintenanceWindowFilter")` lists them), each of which spells the same path
        // over these elements; the other reads of this service spell `filters.member.values`
        // over value shapes of their own.
        operations: &[
            "DescribeMaintenanceWindows",
            "DescribeMaintenanceWindowTargets",
            "DescribeMaintenanceWindowTasks",
            "DescribeMaintenanceWindowExecutions",
            "DescribeMaintenanceWindowExecutionTasks",
            "DescribeMaintenanceWindowExecutionTaskInvocations",
        ],
        collection: "filters.member.values",
        shape: "com.amazonaws.ssm#MaintenanceWindowFilterValue",
        constraints: MAINTENANCE_WINDOW_FILTER_VALUE,
    },
    StatedElements {
        // `CloudConnectorFilter$FilterValues`, a list nested inside a structure element too:
        // no schema here can read the set its elements have to satisfy. Named for the one
        // read whose `Filters` carry them — this path is spelled nowhere else in the model.
        operations: &["ListCloudConnectors"],
        collection: "filters.member.filterValues",
        shape: "com.amazonaws.ssm#CloudConnectorFilterValue",
        constraints: CLOUD_CONNECTOR_FILTER_VALUE,
    },
    StatedElements {
        // `AccountIdList`, whose elements this model constrains by their expression alone
        // while the live service states a length band beside it ([`ACCOUNT_ID`]). One row per
        // account list, because a row is keyed by the member path a clause is stated at;
        // neither names the operations it holds for, because each name keys ONE list of this
        // model and that list holds these elements
        // (`smithy_query(query="operation",operation="ModifyDocumentPermission")`).
        operations: &[],
        collection: "accountIdsToAdd",
        shape: "com.amazonaws.ssm#AccountId",
        constraints: ACCOUNT_ID,
    },
    StatedElements {
        // The other half of the same rule: removing a share states the same set as granting
        // one, because the set belongs to the account id rather than to either member.
        operations: &[],
        collection: "accountIdsToRemove",
        shape: "com.amazonaws.ssm#AccountId",
        constraints: ACCOUNT_ID,
    },
    StatedElements {
        // `InstanceInformationFilter$valueSet`, the legacy managed-node filter's values: a
        // list nested inside a structure element, so the set its elements have to satisfy is
        // reachable from no schema here. Named for the one read whose input carries that
        // legacy list.
        operations: &["DescribeInstanceInformation"],
        collection: "instanceInformationFilterList.member.valueSet",
        shape: "com.amazonaws.ssm#InstanceInformationFilterValue",
        constraints: NODE_FILTER_VALUE,
    },
    StatedElements {
        // The other half of the same rule: `InstanceInformationStringFilter$Values` holds the
        // same element shape (`smithy_query(query="shape",
        // shape="InstanceInformationFilterValueSet")` is the list both members target), so
        // the set is stated at that member too \u2014 it belongs to the element shape rather than
        // to either filter. Named for the read whose filters carry it; the other reads of
        // this service spell `filters.member.values` over value shapes of their own.
        operations: &["DescribeInstanceInformation"],
        collection: "filters.member.values",
        shape: "com.amazonaws.ssm#InstanceInformationFilterValue",
        constraints: NODE_FILTER_VALUE,
    },
    StatedElements {
        // `InstancePropertyFilter$valueSet`, the property describe's own filter values, whose
        // element shape the model declares the whole set for \u2014 unreachable from a schema here
        // all the same, because the list sits inside a structure element.
        operations: &["DescribeInstanceProperties"],
        collection: "instancePropertyFilterList.member.valueSet",
        shape: "com.amazonaws.ssm#InstancePropertyFilterValue",
        constraints: NODE_FILTER_VALUE,
    },
    StatedElements {
        // And `InstancePropertyStringFilter$Values`, the same element shape under the
        // property describe's other filter member.
        operations: &["DescribeInstanceProperties"],
        collection: "filtersWithOperator.member.values",
        shape: "com.amazonaws.ssm#InstancePropertyFilterValue",
        constraints: NODE_FILTER_VALUE,
    },
    StatedElements {
        // `AutomationExecutionFilter$Values`, the execution report's own filter values: a
        // list nested inside a structure element, so the set its elements have to satisfy is
        // reachable from no schema here. Named for the one read whose `Filters` carry them;
        // the other reads of this service spell `filters.member.values` over value shapes of
        // their own.
        operations: &["DescribeAutomationExecutions"],
        collection: "filters.member.values",
        shape: "com.amazonaws.ssm#AutomationExecutionFilterValue",
        constraints: AUTOMATION_FILTER_VALUE,
    },
    StatedElements {
        // `StepExecutionFilter$Values`, the step report's filter values: the same band under
        // a shape of its own (`smithy_query(query="shape",shape="StepExecutionFilterValue")`
        // and `AutomationExecutionFilterValue` are both `length 1..150`), so the two
        // automation reports state one set.
        operations: &["DescribeAutomationStepExecutions"],
        collection: "filters.member.values",
        shape: "com.amazonaws.ssm#StepExecutionFilterValue",
        constraints: AUTOMATION_FILTER_VALUE,
    },
];

/// The set a value of a MANAGED-NODE filter has to satisfy: the band the live service holds
/// one to and the expression it publishes for it ([`NODE_FILTER_VALUE_PATTERN`]), stated at
/// the VALUES member that holds the elements rather than at the element that broke the set.
///
/// ONE set for both managed-node describes, because it belongs to the element shape: the
/// property describe's model declares all three requirements
/// (`smithy_query(query="shape",shape="InstancePropertyFilterValue")`: `length 1..100000`
/// with that expression) and the node describe's declares the floor alone
/// (`InstanceInformationFilterValue`: `length 1..`), while the live service states the same
/// three for either.
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixtures
/// `ssm-instance-information-legacy-filter-value-length-bound` step `task#1` and
/// `ssm-instance-property-filter-value-length-bounds` step `task#2`): a filter value one
/// character short of the floor is refused with ONE clause, stated at the `valueSet` member
/// that holds it with these three requirements nested inside it in this order.
const NODE_FILTER_VALUE: &[Constraint] = &[
    Constraint::MaxLength(100_000),
    Constraint::MinLength(1),
    Constraint::Pattern(NODE_FILTER_VALUE_PATTERN),
];

/// `com.amazonaws.ssm#MaintenanceWindowFilterValue`: the band the model declares for the
/// elements of a maintenance-window filter's values
/// (`smithy_query(query="shape",shape="MaintenanceWindowFilterValues")`: the member targets
/// `MaintenanceWindowFilterValue`, `length 1..256`), stated at the VALUES member that holds
/// them rather than at the element that broke the band.
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-describe-task-invocations-filter-value-length-bounds` step `task#3`): a
/// `DescribeMaintenanceWindowExecutionTaskInvocations` whose filter carries a value one
/// character past the band is refused with ONE clause, stated at
/// `filters.1.member.values` with the element shape's whole band nested inside it.
const MAINTENANCE_WINDOW_FILTER_VALUE: &[Constraint] =
    &[Constraint::MaxLength(256), Constraint::MinLength(1)];

/// `com.amazonaws.ssm#CloudConnectorFilterValue`: the band the model declares for the
/// elements of a cloud connector filter's values
/// (`smithy_query(query="shape",shape="CloudConnectorFilterValues")`: the member targets
/// `CloudConnectorFilterValue`, `length 1..256`), stated at the VALUES member that holds them
/// rather than at the element that broke the band.
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-cloud-connector-filter-value-length-bounds` step `task#4`): a `ListCloudConnectors`
/// whose filter carries a value one character past the band is refused with ONE clause,
/// stated at `filters.1.member.filterValues` with the list quoted and the element shape's
/// whole band nested inside it.
const CLOUD_CONNECTOR_FILTER_VALUE: &[Constraint] =
    &[Constraint::MaxLength(256), Constraint::MinLength(1)];

/// The band the model declares for the elements of an AUTOMATION report's filter values —
/// `AutomationExecutionFilterValue` for the execution report and
/// `StepExecutionFilterValue` for the step report, both `length 1..150`
/// (`smithy_query(query="shape",shape="AutomationExecutionFilterValue,StepExecutionFilterValue")`)
/// — stated at the VALUES member that holds them rather than at the element that broke the
/// band, the ceiling before the floor.
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-automation-step-filter-value-length-bound` step `task#5`): a
/// `DescribeAutomationStepExecutions` whose filter carries a value past the band is refused
/// with ONE clause, stated at `filters.1.member.values` with the element shape's whole band
/// nested inside it rather than at the offending element with the one bound it broke.
const AUTOMATION_FILTER_VALUE: &[Constraint] =
    &[Constraint::MaxLength(150), Constraint::MinLength(1)];

/// `com.amazonaws.ssm#OpsMetadataFilterValue`: the band the model declares for the elements
/// of an OpsMetadata filter's values
/// (`smithy_query(query="shape",shape="OpsMetadataFilterValueList")`: the member targets
/// `OpsMetadataFilterValue`, `length 1..1024`), stated at the VALUES member that holds them
/// rather than at the element that broke the band, the ceiling before the floor — the
/// grouping every other filter's values of this service is stated with
/// ([`MAINTENANCE_WINDOW_FILTER_VALUE`], [`AUTOMATION_FILTER_VALUE`]).
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-list-ops-metadata-filter-value-length-limit` step `task#3`): a `ListOpsMetadata`
/// whose filter carries a value one character past the band is refused with ONE clause,
/// stated at `filters.1.member.values` with the list quoted and the element shape's whole
/// band nested inside it.
const OPS_METADATA_FILTER_VALUE: &[Constraint] =
    &[Constraint::MaxLength(1024), Constraint::MinLength(1)];

/// `com.amazonaws.ssm#NotificationEvent`: the values the model declares for the events a
/// notification configuration may ask for
/// (`smithy_query(query="shape",shape="NotificationEvent")`), stated at the LIST member that
/// holds them rather than at the element that broke the set.
///
/// RECORDED BEHAVIOUR (corpus `simparity-wire-aws-v1`, fixture
/// `ssm-send-command-notification-events-enum` step `task#2`): a `SendCommand` whose
/// `NotificationEvents` carries a value outside the type is refused with ONE clause, stated at
/// `notificationConfig.notificationEvents` with the list quoted and the element shape's set
/// nested inside it — the grouping rule 3 of this module's header states, which no schema here
/// can read for a list nested inside a structure member.
const NOTIFICATION_EVENT: &[Constraint] = &[Constraint::EnumValues(&[
    "All",
    "InProgress",
    "Success",
    "TimedOut",
    "Cancelled",
    "Failed",
])];

/// `com.amazonaws.ssm#AccountId`: the length band the live service holds an account id to,
/// then the expression the model declares, stated at the LIST member that holds the ids
/// rather than at the element that broke the set.
///
/// This checkout's model constrains the shape by its expression alone
/// (`smithy_query(query="shape",shape="AccountId")`), while the live service holds an
/// account id to a band as well — at most the twelve characters the twelve digits of the
/// expression spell, and at least none — and states all three requirements, the ceiling, the
/// floor and the expression, in that order. The band admits every id the expression does:
/// twelve digits is twelve characters and the public alternative is three.
///
/// RECORDED BEHAVIOUR (corpus `simparity-behavioral-aws-v1`, check
/// `ssm.modify-document-permission-validation-rejected`): a `ModifyDocumentPermission` whose
/// account list carries a value that is neither form is refused with ONE clause at that
/// member, nesting those three requirements in that order.
const ACCOUNT_ID: &[Constraint] = &[
    Constraint::MaxLength(12),
    Constraint::MinLength(0),
    Constraint::Pattern(ACCOUNT_ID_PATTERN),
];

/// Every expression a row states, compiled once.
///
/// The expressions are MODEL (and service) CONSTANTS, never built from a request, so the set
/// is known at startup and one compile serves every request. An expression this engine
/// cannot compile is absent, which leaves it SATISFIED — the framework's own treatment of
/// one (`vendor/smithy-schema-server/src/constraints.rs`), so no value is refused for an
/// expression nothing evaluated.
static COMPILED: LazyLock<HashMap<&'static str, ::regex::Regex>> = LazyLock::new(|| {
    stated_constraint_set()
        .filter_map(|constraint| match constraint {
            Constraint::Pattern(regex) => Some(*regex),
            _ => None,
        })
        .filter_map(|regex| ::regex::Regex::new(regex).ok().map(|re| (regex, re)))
        .collect()
});

/// Every expression a row states as a WHOLE-VALUE requirement, compiled once as the
/// whole-value match it is: the published expression inside a `^`…`$` pair of this reading's
/// own, which is what makes the match cover the whole value whatever anchors the expression
/// itself carries (an anchor inside it holds at the same position either way).
///
/// Compiled apart from [`COMPILED`] rather than rewritten into the row, so the text a clause
/// QUOTES stays the one the service publishes ([`quoted_pattern`] keys by it).
static COMPILED_AS_A_WHOLE: LazyLock<HashMap<&'static str, ::regex::Regex>> = LazyLock::new(|| {
    stated_constraint_set()
        .filter_map(|constraint| match constraint {
            Constraint::WholeValuePattern(regex) => Some(*regex),
            _ => None,
        })
        .filter_map(|regex| {
            ::regex::Regex::new(&format!("^(?:{regex})$"))
                .ok()
                .map(|re| (regex, re))
        })
        .collect()
});

/// Every constraint every row of this module states, in no particular order: what the two
/// compiled sets above are built from.
fn stated_constraint_set() -> impl Iterator<Item = &'static Constraint> {
    STATED_SHAPES
        .iter()
        .flat_map(|row| row.constraints.iter())
        .chain(STATED_PATHS.iter().flat_map(|row| row.constraints.iter()))
        .chain(STATED_ELEMENTS.iter().flat_map(|row| row.constraints.iter()))
}

/// Whether `value` satisfies `regex` as a Smithy `@pattern` is applied: a find rather than a
/// whole-value match, which is what the framework's own walk makes of one.
fn satisfies(regex: &str, value: &str) -> bool {
    COMPILED.get(regex).is_none_or(|re| re.is_match(value))
}

/// Whether the WHOLE of `value` satisfies `regex` ([`COMPILED_AS_A_WHOLE`]) — the reading the
/// live service applies to the expressions it publishes for a member whose value it holds to
/// one of several forms. An expression this engine cannot compile is absent, which leaves it
/// satisfied, exactly as [`satisfies`] treats one.
fn satisfies_as_a_whole(regex: &str, value: &str) -> bool {
    COMPILED_AS_A_WHOLE
        .get(regex)
        .is_none_or(|re| re.is_match(value))
}

/// The expression a `@pattern` clause of this service quotes for `regex`: the model's text
/// without the whole-value pair it wraps the published expression in, that text verbatim for
/// the expressions this service publishes as declared, that text without its CLOSING
/// anchor alone for the expressions it publishes that way
/// ([`PUBLISHED_UNANCHORED_AT_THE_CLOSE`]), and the bare expression inside the model's own
/// group for the expressions it publishes that way
/// ([`PUBLISHED_WITHOUT_THE_WRAPPING_GROUP`]).
///
/// Every DROP is a shared one (`service_common::validation`'s `unanchored` and
/// `unanchored_at_the_close`), called rather than restated, so this service cannot read an
/// anchor differently from any other.
///
/// `pub(crate)` because a clause a HANDLER words about a value no walk ahead of it reported
/// — a map's KEY above all — quotes its expression through this one reading too.
pub(crate) fn quoted_pattern(regex: &str) -> String {
    if PUBLISHED_AS_DECLARED.contains(&regex) {
        return regex.to_string();
    }
    if PUBLISHED_UNANCHORED_AT_THE_CLOSE.contains(&regex) {
        return unanchored_at_the_close(regex);
    }
    if PUBLISHED_WITHOUT_THE_WRAPPING_GROUP.contains(&regex) {
        return unanchored_dropping_the_wrapping_group(regex);
    }
    unanchored(regex)
}

/// `path` with every step into a collection ELEMENT folded away: the 1-based position a walk
/// spells such a step with is dropped, so one row covers the member at every position
/// (`instanceIds.1.member` and `instanceIds.7.member` both fold to `instanceIds.member`).
///
/// A MAP entry whose key is all digits folds the same way, which is the ambiguity every
/// dotted path carries: the key a caller chose is not distinguishable from a position.
fn folded(path: &str) -> String {
    let kept: Vec<&str> = path
        .split('.')
        .filter(|segment| segment.is_empty() || !segment.bytes().all(|byte| byte.is_ascii_digit()))
        .collect();
    kept.join(".")
}

/// The `@pattern`, `@length` and `@range` this checkout's model declares for `input`'s
/// TOP-LEVEL member `member_path`, read off the member's own schema.
///
/// Codegen attaches the constraints of the shape a member TARGETS to that member's schema,
/// which is what the framework's walk validates against, so this is the shape's signature as
/// the running service holds it. TOP-LEVEL only, and that is the frozen schema crate's
/// limit rather than a choice: a member schema carries nothing of its target shape's
/// members, so a nested member's declared constraints are reachable from no schema here —
/// such a member keeps the framework's own clause, which is the fail-safe direction.
fn declared_of(input: &Schema, member_path: &str) -> Option<Declared> {
    let member = input.members().iter().find(|member| {
        member
            .member_name()
            .is_some_and(|name| path::member(name) == member_path)
    })?;
    let traits = member.traits()?;
    let length = constraint_trait::<LengthTrait>(traits, &LengthTrait::TRAIT_ID);
    let range = constraint_trait::<RangeTrait>(traits, &RangeTrait::TRAIT_ID);
    Some(Declared {
        pattern: constraint_trait::<PatternTrait>(traits, &PatternTrait::TRAIT_ID)
            .map(|pattern| pattern.regex),
        min_length: length.and_then(|length| length.min),
        max_length: length.and_then(|length| length.max),
        min_value: range.and_then(|range| integral(range.min)),
        max_value: range.and_then(|range| integral(range.max)),
    })
}

/// A `@range` bound as a row states one: the whole number it is. `None` for a bound the
/// model writes fractionally, which no row states — a page size is a whole number.
fn integral(bound: Option<f64>) -> Option<i64> {
    let bound = bound?;
    (bound.fract() == 0.0 && bound.is_finite()).then_some(bound as i64)
}

/// One constraint trait off a trait map, downcast to the type carrying its bounds.
fn constraint_trait<'map, T: 'static>(traits: &'map TraitMap, id: &ShapeId) -> Option<&'map T> {
    traits.get(id)?.as_any().downcast_ref::<T>()
}

/// The shape row that holds for `input`'s top-level member `member_path` under `operation`,
/// or `None` when this service states no set of its own for the shape that member targets.
fn shape_for(
    operation: Option<&str>,
    input: Option<&Schema>,
    member_path: &str,
) -> Option<&'static StatedShape> {
    let declared = declared_of(input?, member_path)?;
    STATED_SHAPES.iter().find(|row| {
        row.declared == declared
            && (row.members.is_empty() || row.members.contains(&member_path))
            && (row.operations.is_empty()
                || operation.is_some_and(|operation| row.operations.contains(&operation)))
    })
}

/// The path row that holds for the member `member_path` under `operation`, or `None` when
/// this service states no set of its own for that member.
///
/// Keyed by the path with its element steps folded away ([`folded`]) and by the operation,
/// which [`StatedPath`] says why.
fn path_for(operation: Option<&str>, member_path: &str) -> Option<&'static StatedPath> {
    let folded_path = folded(member_path);
    STATED_PATHS.iter().find(|row| {
        row.member == folded_path
            && operation.is_some_and(|operation| row.operations.contains(&operation))
    })
}

/// The constraint set this service states for the member `member_path` under `operation`, by
/// whichever of the two keyings recognises it: its path, else the shape the operation's own
/// input schema says that top-level member targets.
fn stated_set_for(
    operation: Option<&str>,
    input: Option<&'static Schema>,
    member_path: &str,
) -> Option<&'static [Constraint]> {
    if let Some(row) = path_for(operation, member_path) {
        return Some(row.constraints);
    }
    shape_for(operation, input, member_path).map(|row| row.constraints)
}

/// The element row that holds for the collection member `collection` under `operation`, or
/// `None` when this service states no set of its own for that collection's elements.
fn elements_for(operation: Option<&str>, collection: &str) -> Option<&'static StatedElements> {
    let folded_path = folded(collection);
    STATED_ELEMENTS.iter().find(|row| {
        row.collection == folded_path
            && (row.operations.is_empty()
                || operation.is_some_and(|operation| row.operations.contains(&operation)))
    })
}

/// The shape row a VIOLATION identifies on its own, with no schema in hand: one whose
/// declared constraints are what the violation reports.
///
/// The same keying as [`shape_for`] read from the other side. A violation carries the
/// constraint it broke, which for a `@pattern` or a `@length` bound the model declares IS the
/// signature of the shape that declares it, so the member is recognised without the schema —
/// which is what the refusal path that has no modelled operation to read the request against
/// has to work from.
///
/// A violation inside a COLLECTION identifies nothing: a clause stated at a collection member
/// aggregates its elements' whole set ([`element_requirement`]) rather than stating the
/// constraints of one element one by one.
fn shape_of_violation(
    operation: Option<&str>,
    violation: &Violation,
) -> Option<&'static StatedShape> {
    if violation.path.contains('.') {
        return None;
    }
    STATED_SHAPES.iter().find(|row| {
        let reports_the_signature = match &violation.kind {
            ViolationKind::Pattern(pattern) => row.declared.pattern == Some(pattern.as_str()),
            ViolationKind::MinLength(min) => row.declared.min_length == Some(*min),
            ViolationKind::MaxLength(max) => row.declared.max_length == Some(*max),
            ViolationKind::MinValue(min) => {
                row.declared.min_value.map(|min| min.to_string()).as_deref() == Some(min.as_str())
            }
            ViolationKind::MaxValue(max) => {
                row.declared.max_value.map(|max| max.to_string()).as_deref() == Some(max.as_str())
            }
            _ => false,
        };
        reports_the_signature
            && (row.members.is_empty() || row.members.contains(&violation.path.as_str()))
            && (row.operations.is_empty()
                || operation.is_some_and(|operation| row.operations.contains(&operation)))
    })
}

/// The shape row that holds for the member `violation` is about, by whichever side can
/// recognise it: the operation's own input schema where that schema answers for the member,
/// and the violation itself where it cannot.
///
/// The SCHEMA is the better witness and takes precedence: it carries what the model declares
/// for the member's target shape, which is the whole signature a row is keyed by
/// ([`shape_for`]). A violation carries only the ONE constraint it broke, so recognising a
/// member from it alone would let a length bound another shape happens to declare pull in
/// that other shape's set — stating an expression the member is never checked against. Where
/// the schema answers for the member, a signature matching no row therefore means this
/// service states no set of its own for it and the framework's own clauses stand.
fn row_of_violation(
    operation: Option<&str>,
    input: Option<&'static Schema>,
    violation: &Violation,
) -> Option<&'static StatedShape> {
    if input.is_some_and(|input| declared_of(input, &violation.path).is_some()) {
        return shape_for(operation, input, &violation.path);
    }
    shape_of_violation(operation, violation)
}

/// `violations` with the clauses about a member whose set this service states replaced by
/// that whole set — one clause per constraint of it the submitted value broke, in the order
/// the row states them.
///
/// `values` are the values the request carried, by the member path a violation names them
/// (`service_common::validation::submitted_renderings`), which is why this is reached with
/// the REQUEST in hand: a value that breaks only a constraint the model does not declare
/// carries no violation at all, and the service refuses it all the same. `input` is the
/// operation's own input schema, which a TOP-LEVEL member's shape is recognised by
/// ([`Declared`]); a NESTED member is recognised by its path instead ([`StatedPath`]).
/// Where neither the request nor the schema answers for a member — the refusal path with no
/// modelled operation, and a member no schema here can read — it is recognised from the
/// violation itself ([`row_of_violation`]) and its set is stated over the value that
/// violation carries.
///
/// A member the framework also reported keeps the value half of the clause the framework
/// wrote for it, so a long value is quoted back under exactly the ceiling every other clause
/// of this service carries; a member only this set refused quotes the value the request
/// carried. Every violation about any OTHER member is kept exactly as it arrived, in the
/// order the walk found them.
pub(super) fn restating_the_stated_sets(
    operation: Option<&str>,
    violations: Vec<Violation>,
    values: &[(String, String)],
    input: Option<&'static Schema>,
) -> Vec<Violation> {
    let mut stated: Vec<(String, Vec<Violation>)> = values
        .iter()
        .filter_map(|(path, value)| {
            let constraints = stated_set_for(operation, input, path)?;
            let reported = violations.iter().find(|violation| violation.path == *path);
            let broken = broken_by(constraints, path, value, reported);
            (!broken.is_empty()).then_some((path.clone(), broken))
        })
        .collect();
    // The members the request's own values did not answer for, recognised from the schema
    // where it answers for them and from the violation the walk reported where it does not
    // ([`row_of_violation`]).
    for violation in &violations {
        if stated.iter().any(|(path, _)| *path == violation.path) {
            continue;
        }
        let Some(row) = row_of_violation(operation, input, violation) else {
            continue;
        };
        let Some(value) = violation.value.as_deref() else {
            continue;
        };
        let broken = broken_by(row.constraints, &violation.path, value, Some(violation));
        if !broken.is_empty() {
            stated.push((violation.path.clone(), broken));
        }
    }
    if stated.is_empty() {
        return violations;
    }

    let mut restated: Vec<Violation> = Vec::new();
    let mut written: HashSet<&str> = HashSet::new();
    for violation in &violations {
        match stated.iter().find(|(path, _)| *path == violation.path) {
            // The member's whole set stands in place of the first clause the walk reported
            // about it, and the walk's other clauses about it are already in that set.
            Some((path, broken)) => {
                if written.insert(path.as_str()) {
                    restated.extend(broken.iter().cloned());
                }
            }
            None => restated.push(violation.clone()),
        }
    }
    for (path, broken) in &stated {
        if !written.contains(path.as_str()) {
            restated.extend(broken.iter().cloned());
        }
    }
    restated
}

/// One clause per constraint of `constraints` that `value` breaks, stated at `path`, in the
/// order they are stated in.
///
/// `reported` is the clause the framework's walk wrote about that member, when it wrote one:
/// its value half is kept, so a value is quoted back under exactly the ceiling every other
/// clause of this service carries, and a value that walk WITHHELD stays withheld.
fn broken_by(
    constraints: &'static [Constraint],
    path: &str,
    value: &str,
    reported: Option<&Violation>,
) -> Vec<Violation> {
    constraints
        .iter()
        .copied()
        .filter(|constraint| constraint.broken_by(value))
        .map(|constraint| Violation {
            path: path.to_string(),
            kind: constraint.kind(),
            value: match reported {
                Some(reported) => reported.value.clone(),
                None => Some(quoted_echo(value).into_owned()),
            },
            sensitive: reported.is_some_and(|reported| reported.sensitive),
        })
        .collect()
}

/// The requirement a clause states at the COLLECTION member `collection` for a constraint
/// its ELEMENTS broke: the element shape's whole set, nested the way AWS nests it.
///
/// A row's set where one holds for those elements, else the set the MODEL declares for them,
/// read off `input` — the operation's own input schema — so every collection of constrained
/// scalars this service models is stated at its member and not at the element the walk
/// happened to report. `None` leaves the framework's own per-element clause, which is what a
/// collection whose element set is not known here keeps.
pub(super) fn element_requirement(
    operation: Option<&str>,
    collection: &str,
    input: Option<&'static Schema>,
) -> Option<String> {
    if let Some(row) = elements_for(operation, collection) {
        let requirements: Vec<String> = row
            .constraints
            .iter()
            .map(|constraint| requirement(constraint.kind()))
            .collect();
        return Some(element_set_requirement(&requirements));
    }
    let declared = element_constraint_set(&[input?], collection)?;
    let requirements: Vec<String> = declared
        .into_iter()
        .map(|kind| match kind {
            // The CHECK used the model's pattern as written; only the rendering of the
            // expression is this service's.
            ViolationKind::Pattern(pattern) => {
                requirement(ViolationKind::Pattern(quoted_pattern(&pattern)))
            }
            other => requirement(other),
        })
        .collect();
    Some(element_set_requirement(&requirements))
}

#[cfg(test)]
mod tests {
    //! The rows against the model they are about, and the two renderings they feed.

    use super::*;

    /// This service's Smithy model, as it ships beside this crate. Read at test time rather
    /// than embedded: it is megabytes of JSON that no non-test build needs.
    const MODEL_PATH: &str = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/smithy-model/com-amazonaws-ssm-amazonssm.json"
    );

    /// The model as JSON.
    fn model() -> ::serde_json::Value {
        let read = std::fs::read_to_string(MODEL_PATH)
            .expect("the model that generated this crate ships beside it");
        ::serde_json::from_str(&read).expect("the model that generated this crate is JSON")
    }

    /// The expression a row states for its shape, if it states one — whichever reading the
    /// service applies it with.
    fn row_pattern(constraints: &'static [Constraint]) -> Option<&'static str> {
        constraints.iter().find_map(|constraint| match constraint {
            Constraint::Pattern(regex) | Constraint::WholeValuePattern(regex) => Some(*regex),
            _ => None,
        })
    }

    /// Whether a row carries a length bound of `bound`.
    fn carries_length(constraints: &'static [Constraint], bound: Constraint) -> bool {
        constraints.contains(&bound)
    }

    /// What the model declares for one shape, as a row's signature states it: its
    /// `@pattern`, then the bounds of its `@length` and of its `@range`.
    type Declaration<'model> = (
        Option<&'model str>,
        Option<i64>,
        Option<i64>,
        Option<i64>,
        Option<i64>,
    );

    /// What the model declares for the shape `shape`: its `@pattern`, and the bounds of its
    /// `@length` and `@range`. A shape the model does not declare, or declares with no
    /// constraint at all, reads as all `None`s.
    fn declared_in<'model>(
        model: &'model ::serde_json::Value,
        shape: &str,
    ) -> Declaration<'model> {
        let traits = &model["shapes"][shape]["traits"];
        (
            traits["smithy.api#pattern"].as_str(),
            traits["smithy.api#length"]["min"].as_i64(),
            traits["smithy.api#length"]["max"].as_i64(),
            traits["smithy.api#range"]["min"].as_i64(),
            traits["smithy.api#range"]["max"].as_i64(),
        )
    }

    /// Whether the model declares for `shape` exactly the signature `declared` states.
    fn declares(model: &::serde_json::Value, shape: &str, declared: Declared) -> bool {
        declared_in(model, shape)
            == (
                declared.pattern,
                declared.min_length,
                declared.max_length,
                declared.min_value,
                declared.max_value,
            )
    }

    /// RULE: a row states the MODEL's own constraints for its shape and adds to them — every
    /// length bound the model declares is in the row, and the expression it quotes is the one
    /// the model declares, except for a row scoped to the OPERATIONS whose parameter the
    /// service publishes its own expression for (an API reference publishes a `Pattern` per
    /// operation parameter, which can be wider than the shape every other member shares).
    ///
    /// So a shape-wide row can only widen what a caller is refused for, and a model revision
    /// that changes one of these shapes fails here instead of silently leaving a row behind.
    #[test]
    fn a_row_states_the_models_constraints_too() {
        let model = model();
        // (the shape a row is about, the constraints it states, the operations the row is
        // scoped to)
        let rows: Vec<(&str, &'static [Constraint], &'static [&'static str])> = STATED_SHAPES
            .iter()
            .flat_map(|row| {
                row.shapes
                    .iter()
                    .map(move |shape| (*shape, row.constraints, row.operations))
            })
            .chain(
                STATED_PATHS
                    .iter()
                    .map(|row| (row.shape, row.constraints, row.operations)),
            )
            .chain(
                STATED_ELEMENTS
                    .iter()
                    .map(|row| (row.shape, row.constraints, row.operations)),
            )
            .collect();
        for (shape, constraints, operations) in rows {
            assert!(
                !model["shapes"][shape].is_null(),
                "case {shape}: the model declares the shape a row is about"
            );
            let (pattern, min_length, max_length, _, _) = declared_in(&model, shape);
            match (pattern, row_pattern(constraints)) {
                (Some(declared), Some(stated)) => assert!(
                    stated == declared || !operations.is_empty(),
                    "case {shape}: a shape-wide row quotes the expression the model declares; \
                     this one states {stated:?} for {declared:?}"
                ),
                (Some(declared), None) => panic!(
                    "case {shape}: the model declares {declared:?} and the row states no \
                     expression"
                ),
                // A `@pattern` the model does not declare at all is the service's own.
                (None, _) => {}
            }
            for (bound, declared) in [
                (Constraint::MinLength as fn(i64) -> Constraint, min_length),
                (Constraint::MaxLength as fn(i64) -> Constraint, max_length),
            ] {
                if let Some(declared) = declared {
                    assert!(
                        carries_length(constraints, bound(declared)),
                        "case {shape}: the model declares a length bound of {declared} and \
                         the row states no such bound"
                    );
                }
            }
        }
    }

    /// RULE: every expression this service publishes as declared, and every expression it
    /// publishes as the bare text its own group encloses, is one the MODEL declares for a
    /// shape of this service, or one a row above states for a shape — the service's own
    /// requirement, which no shape of this model carries.
    ///
    /// So a published entry cannot quote text no member is ever checked against, and a model
    /// revision that rewrites one of those shapes fails here instead of silently leaving the
    /// entry behind.
    #[test]
    fn a_published_expression_is_one_the_model_declares() {
        let model = model();
        let shapes = model["shapes"]
            .as_object()
            .expect("a Smithy model declares shapes");
        let published = PUBLISHED_AS_DECLARED
            .iter()
            .chain(PUBLISHED_WITHOUT_THE_WRAPPING_GROUP.iter())
            .chain(PUBLISHED_UNANCHORED_AT_THE_CLOSE.iter());
        for published in published {
            let stated_by_a_row = STATED_SHAPES
                .iter()
                .any(|row| row_pattern(row.constraints) == Some(*published))
                || STATED_PATHS
                    .iter()
                    .any(|row| row_pattern(row.constraints) == Some(*published))
                || STATED_ELEMENTS
                    .iter()
                    .any(|row| row_pattern(row.constraints) == Some(*published));
            let declared = shapes
                .values()
                .any(|shape| shape["traits"]["smithy.api#pattern"].as_str() == Some(*published));
            assert!(
                stated_by_a_row || declared,
                "case {published:?}: no shape of the model declares this expression and no \
                 row states it"
            );
        }
    }

    /// RULE: inside the SCOPE a shape row holds for — every operation, or the ones it names
    /// — every member the lookup would recognise targets a shape the row is ABOUT.
    ///
    /// That is the whole soundness of the keying: a member is recognised by the constraints
    /// the model declares for it, narrowed by the member names and the operations a row
    /// states, and no other member in that scope carries those constraints. (The hybrid-node
    /// id this model spells at some of the same member names declares a band and an
    /// expression of its own, so it is recognised as the other shape it is; three shapes are
    /// bounded to exactly 36 characters and nothing else, and two page sizes share one range,
    /// so the rows about those name their members — and the page size also names its
    /// operation, whose own parameter the ceiling belongs to.)
    #[test]
    fn a_row_is_keyed_to_the_shapes_it_is_about() {
        let model = model();
        let shapes = model["shapes"]
            .as_object()
            .expect("a Smithy model declares shapes");

        /// The input shape of one operation of this service.
        fn input_of<'model>(
            model: &'model ::serde_json::Value,
            operation: &str,
        ) -> &'model ::serde_json::Value {
            let declared = &model["shapes"][format!("com.amazonaws.ssm#{operation}")];
            let input = declared["input"]["target"]
                .as_str()
                .unwrap_or_else(|| panic!("case {operation}: the model declares the operation"));
            &model["shapes"][input]
        }

        for row in STATED_SHAPES {
            for shape in row.shapes {
                assert!(
                    declares(&model, shape, row.declared),
                    "case {shape}: the row's signature is not what the model declares, which \
                     is {:?}",
                    declared_in(&model, shape)
                );
            }
            // The structures a request inside this row's scope carries values at: every
            // structure of the model, or the inputs of the operations the row names.
            let scanned: Vec<(String, &::serde_json::Value)> = if row.operations.is_empty() {
                shapes
                    .iter()
                    .filter(|(_, shape)| shape["type"] == "structure")
                    .map(|(id, shape)| (id.clone(), shape))
                    .collect()
            } else {
                row.operations
                    .iter()
                    .map(|operation| ((*operation).to_string(), input_of(&model, operation)))
                    .collect()
            };
            for (shape_id, structure) in scanned {
                let Some(members) = structure["members"].as_object() else {
                    continue;
                };
                for (member, declared) in members {
                    let path = path::member(member);
                    // Exactly what the lookup asks: the member's name where the row states
                    // names, and the constraints the model declares for it.
                    if !row.members.is_empty() && !row.members.contains(&path.as_str()) {
                        continue;
                    }
                    let target = declared["target"]
                        .as_str()
                        .expect("a member names the shape it targets");
                    if !declares(&model, target, row.declared) {
                        continue;
                    }
                    assert!(
                        row.shapes.contains(&target),
                        "case {shape_id}${member}: a member this row would be applied to \
                         targets {target}, which the row is not about"
                    );
                }
            }
        }
    }

    /// RULE: an element row keyed by a one-segment collection name is keyed by a name that
    /// names ONE list in this model, whose elements are the shape the row is about.
    #[test]
    fn an_element_rows_collection_names_one_element_shape() {
        let model = model();
        let shapes = model["shapes"]
            .as_object()
            .expect("a Smithy model declares shapes");
        for row in STATED_ELEMENTS {
            if !row.operations.is_empty() || row.collection.contains('.') {
                continue;
            }
            for (shape_id, shape) in shapes {
                // STRUCTURE members only: an enumerated type's values are members of a kind
                // no request carries a value at, so they name no member path.
                if shape["type"] != "structure" {
                    continue;
                }
                let Some(members) = shape["members"].as_object() else {
                    continue;
                };
                for (member, declared) in members {
                    if path::member(member) != row.collection {
                        continue;
                    }
                    let list = declared["target"]
                        .as_str()
                        .expect("a member names the shape it targets");
                    let element = model["shapes"][list]["member"]["target"].as_str();
                    assert_eq!(
                        element,
                        Some(row.shape),
                        "case {shape_id}${member}: a collection this row's name keys holds \
                         another shape, so the row needs the operations it holds for"
                    );
                }
            }
        }
    }

    /// RULE 1: the expression a clause quotes — the model's text without the whole-value
    /// pair it wraps the published expression in, and verbatim for the expressions this
    /// service publishes as declared.
    #[test]
    fn an_expression_is_quoted_as_the_service_publishes_it() {
        // (case, the model's text, the expression a clause quotes)
        let cases: &[(&str, &str, &str)] = &[
            (
                "a UUID member: the pair the model wrote is dropped",
                "^[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}$",
                "[a-f0-9]{8}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{4}-[a-f0-9]{12}",
            ),
            (
                "an ARN member",
                r"^arn:(aws[a-zA-Z-]*)?:ssm:[a-z0-9-\.]{0,63}:[a-z0-9-\.]{0,63}:opsmetadata\/([a-zA-Z0-9-_\.\/]*)$",
                r"arn:(aws[a-zA-Z-]*)?:ssm:[a-z0-9-\.]{0,63}:[a-z0-9-\.]{0,63}:opsmetadata\/([a-zA-Z0-9-_\.\/]*)",
            ),
            (
                "a node id, whose own branches keep their anchors",
                INSTANCE_ID_PATTERN,
                r"(^i-(\w{8}|\w{17})$)|(^mi-\w{17}$)",
            ),
            (
                "a document version, anchored inside its alternation",
                DOCUMENT_VERSION_PATTERN,
                r"([$]LATEST|[$]DEFAULT|^[1-9][0-9]*$)",
            ),
            (
                "an OpsItem id, which this service publishes as the model declares it",
                OPS_ITEM_ID_PATTERN,
                OPS_ITEM_ID_PATTERN,
            ),
            (
                "the command id the service itself requires",
                COMMAND_ID_PATTERN,
                COMMAND_ID_PATTERN,
            ),
            (
                "a Config connector ARN, published as the model declares it",
                CONFIG_CONNECTOR_ARN_PATTERN,
                CONFIG_CONNECTOR_ARN_PATTERN,
            ),
            (
                "the IAM role ARN of a cloud connector, published the same way",
                CLOUD_CONNECTOR_IAM_ROLE_ARN_PATTERN,
                CLOUD_CONNECTOR_IAM_ROLE_ARN_PATTERN,
            ),
            (
                "a name a caller chooses, which this service publishes as the model declares it",
                CHOSEN_NAME_PATTERN,
                CHOSEN_NAME_PATTERN,
            ),
            (
                "a parameter filter key, published as the bare alternation its group holds",
                PARAMETER_STRING_FILTER_KEY_PATTERN,
                "tag:.+|Name|Type|KeyId|Path|Label|Tier|DataType",
            ),
            (
                "a managed-node filter value, published as the model declares it",
                NODE_FILTER_VALUE_PATTERN,
                NODE_FILTER_VALUE_PATTERN,
            ),
            (
                "a rate control, published as the model declares it",
                MAX_CONCURRENCY_PATTERN,
                MAX_CONCURRENCY_PATTERN,
            ),
            (
                "an association version, published as the bare alternation its group holds",
                ASSOCIATION_VERSION_PATTERN,
                "([$]LATEST)|([1-9][0-9]*)",
            ),
            (
                "an expression with no pair to drop",
                r"[a-z]+",
                r"[a-z]+",
            ),
        ];
        for (case, declared, expected) in cases {
            let quoted = quoted_pattern(declared);
            assert_eq!(
                &quoted, expected,
                "case {case:?}: expected {expected:?}, got {quoted:?}"
            );
        }
    }

    /// RULE 2: the constraints a value breaks, over the classes a row carries and over
    /// values on either side of each bound.
    /// The input schema of one of this service's operations, which a member's shape is
    /// recognised by.
    fn input_schema<O: ::smithy_server_runtime::Operation>() -> &'static Schema {
        O::INPUT_SCHEMA
    }

    /// RULE 2: the constraints a value breaks, over the classes a row carries and over
    /// values on either side of each bound — driven through the operations' OWN generated
    /// input schemas, which is what the running service recognises a member's shape by.
    #[test]
    fn a_stated_set_reports_every_constraint_the_value_breaks() {
        let command =
            input_schema::<crate::ops::get_command_invocation::GetCommandInvocation<()>>();
        let inventory = input_schema::<crate::ops::list_inventory_entries::ListInventoryEntries<()>>();
        let preview =
            input_schema::<crate::ops::start_execution_preview::StartExecutionPreview<()>>();
        let parameter = input_schema::<crate::ops::put_parameter::PutParameter<()>>();

        // (case, the operation's input schema, the member path the request carried the value
        // at, the value, the requirements the clauses state)
        let cases: &[(&str, &'static Schema, &str, &str, &[&str])] = &[
            (
                "a command id that is neither a UUID nor long enough",
                command,
                "commandId",
                "not-a-command-id",
                &[
                    "Member must satisfy regular expression pattern: ^[A-Fa-f0-9]{8}-[A-Fa-f0-9]{4}-[A-Fa-f0-9]{4}-[A-Fa-f0-9]{4}-[A-Fa-f0-9]{12}$",
                    "Member must have length greater than or equal to 36",
                ],
            ),
            (
                "a command id of the modelled length that is not a UUID",
                command,
                "commandId",
                "not-a-command-id-but-36-characters!!",
                &[
                    "Member must satisfy regular expression pattern: ^[A-Fa-f0-9]{8}-[A-Fa-f0-9]{4}-[A-Fa-f0-9]{4}-[A-Fa-f0-9]{4}-[A-Fa-f0-9]{12}$",
                ],
            ),
            (
                "a command id this service mints",
                command,
                "commandId",
                "0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0",
                &[],
            ),
            (
                "a node id too short for the band and outside the expression",
                inventory,
                "instanceId",
                "i-zzz",
                &[
                    "Member must have length greater than or equal to 10",
                    r"Member must satisfy regular expression pattern: (^i-(\w{8}|\w{17})$)|(^mi-\w{17}$)",
                ],
            ),
            (
                "an EC2 node id of either width",
                inventory,
                "instanceId",
                "i-0abcdef0123456789",
                &[],
            ),
            (
                "the shorter EC2 node id, at the band's floor",
                inventory,
                "instanceId",
                "i-0abcdef0",
                &[],
            ),
            (
                "a hybrid node id, at the band's ceiling",
                inventory,
                "instanceId",
                "mi-0abcdef0123456789",
                &[],
            ),
            (
                "a document version that is neither a label nor a number",
                preview,
                "documentVersion",
                "not-a-version",
                &[
                    r"Member must satisfy regular expression pattern: ([$]LATEST|[$]DEFAULT|^[1-9][0-9]*$)",
                    "Member must have length less than or equal to 8",
                ],
            ),
            (
                "the default version label, at the length ceiling",
                preview,
                "documentVersion",
                "$DEFAULT",
                &[],
            ),
            (
                "a version number the length admits",
                preview,
                "documentVersion",
                "12345678",
                &[],
            ),
            (
                "a version number one digit past the length",
                preview,
                "documentVersion",
                "123456789",
                &["Member must have length less than or equal to 8"],
            ),
            (
                "a member whose shape no row is about",
                parameter,
                "name",
                "anything at all",
                &[],
            ),
        ];
        for (case, schema, path, value, expected) in cases {
            let leaves = vec![((*path).to_string(), (*value).to_string())];
            let restated =
                restating_the_stated_sets(Some("AnyOperation"), Vec::new(), &leaves, Some(schema));
            let stated: Vec<String> = restated
                .iter()
                .map(|violation| requirement(violation.kind.clone()))
                .collect();
            assert_eq!(
                stated, *expected,
                "case {case:?}: expected {expected:?}, got {stated:?}"
            );
            for violation in &restated {
                assert_eq!(
                    violation.value.as_deref(),
                    Some(*value),
                    "case {case:?}: a clause quotes the value the request carried"
                );
            }
        }

        // The same rule over a NESTED member, which is recognised by its path and by the
        // operations the row holds for rather than by a schema: the filter key of a parameter
        // read, at any position in the list, and for neither of the reads the row does not
        // name.
        // (case, the operation, the path the walk reports the key at, the value, the
        // requirements the clauses state)
        let nested: &[(&str, &str, &str, &str, &[&str])] = &[
            (
                "an empty filter key, read by path",
                "GetParametersByPath",
                "parameterFilters.1.member.key",
                "",
                &[
                    "Member must satisfy regular expression pattern: tag:.+|Name|Type|KeyId|Path|Label|Tier|DataType",
                    "Member must have length greater than or equal to 1",
                ],
            ),
            (
                "the same key in a later filter of the metadata listing",
                "DescribeParameters",
                "parameterFilters.7.member.key",
                "NotAFilterKey",
                &[
                    "Member must satisfy regular expression pattern: tag:.+|Name|Type|KeyId|Path|Label|Tier|DataType",
                ],
            ),
            (
                "a tag key the alternation admits, past the ceiling",
                "GetParametersByPath",
                "parameterFilters.1.member.key",
                "tag:0123456789",
                &[],
            ),
            (
                "the same path under an operation the row does not name",
                "GetParameters",
                "parameterFilters.1.member.key",
                "",
                &[],
            ),
        ];
        for (case, operation, path, value, expected) in nested {
            let leaves = vec![((*path).to_string(), (*value).to_string())];
            let restated =
                restating_the_stated_sets(Some(operation), Vec::new(), &leaves, None);
            let stated: Vec<String> = restated
                .iter()
                .map(|violation| requirement(violation.kind.clone()))
                .collect();
            assert_eq!(
                stated, *expected,
                "case {case:?}: expected {expected:?}, got {stated:?}"
            );
        }
    }

    /// RULE 2 at a position: the set replaces the clauses the walk reported about that
    /// member, and leaves every other clause where it was.
    #[test]
    fn a_stated_set_replaces_the_walks_clauses_about_that_member() {
        let reported = vec![
            Violation {
                path: "maxResults".to_string(),
                kind: ViolationKind::MaxValue("50".to_string()),
                value: Some("51".to_string()),
                sensitive: false,
            },
            Violation {
                path: "instanceId".to_string(),
                kind: ViolationKind::Pattern(INSTANCE_ID_PATTERN.to_string()),
                value: Some("i-zzz".to_string()),
                sensitive: false,
            },
        ];
        let leaves = vec![("instanceId".to_string(), "i-zzz".to_string())];
        let restated = restating_the_stated_sets(
            Some("ListInventoryEntries"),
            reported,
            &leaves,
            Some(input_schema::<
                crate::ops::list_inventory_entries::ListInventoryEntries<()>,
            >()),
        );
        let paths: Vec<&str> = restated
            .iter()
            .map(|violation| violation.path.as_str())
            .collect();
        assert_eq!(
            paths,
            vec!["maxResults", "instanceId", "instanceId"],
            "case a page size beside a node id: expected the page size, then the node id's \
             whole set, got {restated:?}"
        );
    }

    /// RULE 3: the set a clause nests at a collection member, for a row's collection and for
    /// one whose set is the model's.
    #[test]
    fn a_collections_elements_are_stated_at_the_member() {
        let instance_ids = element_requirement(Some("SendCommand"), "instanceIds", None)
            .expect("the node id list states a set of its own");
        assert_eq!(
            instance_ids,
            "Member must satisfy constraint: [Member must have length less than or equal to \
             20, Member must have length greater than or equal to 10, Member must satisfy \
             regular expression pattern: (^i-(\\w{8}|\\w{17})$)|(^mi-\\w{17}$), Member must \
             not be null]",
            "case instanceIds: got {instance_ids:?}"
        );

        let values = element_requirement(
            Some("ListOpsItemEvents"),
            "filters.1.member.values",
            None,
        )
        .expect("the OpsItem event filter values state a set of their own");
        assert_eq!(
            values,
            "Member must satisfy constraint: [Member must have length less than or equal to \
             15, Member must have length greater than or equal to 1, Member must satisfy \
             regular expression pattern: ^(oi)-[0-9a-f]{12}$]",
            "case filters.1.member.values: got {values:?}"
        );

        assert!(
            element_requirement(Some("DescribeOpsItems"), "filters.1.member.values", None)
                .is_none(),
            "case another operation's filter values: a row that names its operations holds \
             for no other"
        );

        // The managed-node filter values: ONE set for both describes and for either filter
        // member of each, read at the member path the clause is stated at and at any position
        // in the list.
        let node_filter_value = "Member must satisfy constraint: [Member must have length less \
                                 than or equal to 100000, Member must have length greater than \
                                 or equal to 1, Member must satisfy regular expression \
                                 pattern: ^.{1,100000}$]";
        // (case, the operation, the collection the clause is stated at)
        let node_filters: &[(&str, &str, &str)] = &[
            (
                "the legacy node filter's values",
                "DescribeInstanceInformation",
                "instanceInformationFilterList.1.member.valueSet",
            ),
            (
                "the same member at a later position",
                "DescribeInstanceInformation",
                "instanceInformationFilterList.4.member.valueSet",
            ),
            (
                "the string filter's values on the same read",
                "DescribeInstanceInformation",
                "filters.1.member.values",
            ),
            (
                "the property describe's own filter values",
                "DescribeInstanceProperties",
                "instancePropertyFilterList.1.member.valueSet",
            ),
            (
                "the property describe's filters with an operator",
                "DescribeInstanceProperties",
                "filtersWithOperator.2.member.values",
            ),
        ];
        for (case, operation, collection) in node_filters {
            let stated = element_requirement(Some(operation), collection, None)
                .unwrap_or_else(|| panic!("case {case:?}: the row states a set"));
            assert_eq!(
                stated, node_filter_value,
                "case {case:?}: got {stated:?}"
            );
        }
        assert!(
            element_requirement(
                Some("DescribeInstanceProperties"),
                "instanceInformationFilterList.1.member.valueSet",
                None
            )
            .is_none(),
            "case the legacy list under the other describe: a row that names its operations \
             holds for no other"
        );
        assert!(
            element_requirement(Some("SendCommand"), "notACollection", None).is_none(),
            "case a member no row is about: the framework's own clause stands"
        );
    }

    /// Every step into an element folds away, whatever position it names.
    #[test]
    fn a_member_path_folds_its_element_steps() {
        // (case, the path a walk spelled, the folded path)
        let cases: &[(&str, &str, &str)] = &[
            ("a top-level member", "instanceId", "instanceId"),
            ("a list element", "instanceIds.1.member", "instanceIds.member"),
            (
                "a later list element",
                "instanceIds.17.member",
                "instanceIds.member",
            ),
            (
                "a member of a structure element",
                "filters.3.member.values.2.member",
                "filters.member.values.member",
            ),
            (
                "a structure member that is not an element",
                "target.targetAddress",
                "target.targetAddress",
            ),
        ];
        for (case, path, expected) in cases {
            let folded = folded(path);
            assert_eq!(
                &folded, expected,
                "case {case:?}: expected {expected:?}, got {folded:?}"
            );
        }
    }
}
