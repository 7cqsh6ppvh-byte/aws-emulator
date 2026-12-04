// SPDX-License-Identifier: CC0-1.0

//! `AWS::Athena::WorkGroup`, `AWS::Athena::DataCatalog`, `AWS::Athena::NamedQuery`,
//! `AWS::Athena::PreparedStatement` and `AWS::Athena::CapacityReservation`: the
//! workgroup a stack declares queries run in, the data catalog they are routed through, the
//! query a stack saves in that workgroup, the statement it prepares for queries in that
//! workgroup, and the capacity it reserves for them to run on,
//! created in Amazon Athena itself.
//!
//! This is the per-type half of provisioning for two resource types, the half
//! [`super::super::provisioner`] holds for every other type this emulator creates; it lives in
//! its own module beside [`super::iot_authorizer`] for the reason that module records — the
//! catalogue file is far past the length a change to this repository may touch — and is reached
//! through the same seam ([`super::Owner`]).
//!
//! ## Why they are really created
//!
//! A workgroup and a data catalog are each NAMED in the owning service: `GetWorkGroup`,
//! `UpdateWorkGroup` and `DeleteWorkGroup` address one by its name, `StartQueryExecution` runs a
//! query IN one and honours the result location and the enforcement setting it holds, and
//! `GetDataCatalog` and every metadata read address a catalog by its name. So a stack that
//! reported either created while nothing created it publishes a name that resolves to nothing:
//! the very next read of the declared name is refused, and every query that depends on the
//! declared output location or on the declared catalog fails or writes nowhere. Creating each
//! resource where it belongs is what makes those answers the owning service's own — including
//! the refusal of a second declaration of a name that account already holds, which Athena is
//! the authority on.
//!
//! ## The properties
//!
//! `AWS::Athena::WorkGroup`'s properties are `CreateWorkGroup`'s own members under the same
//! names — `Description`, `Name` (the workgroup is created UNDER it, and it is this resource's
//! physical id and what its `Ref` resolves to) and `Tags` — plus three that are not members of
//! that call:
//!
//! * `WorkGroupConfiguration` IS the call's `Configuration` structure, member for member
//!   ([`CONFIGURATION_PROPERTIES`]), so the declared document travels as the template wrote it;
//! * `State` is applied by `UpdateWorkGroup`, the only call that takes a workgroup's state: a
//!   create leaves the workgroup [`WORK_GROUP_STATE_ENABLED`], so a declaration asking for
//!   another state is carried out by that call once the create has answered;
//! * `RecursiveDeleteOption` governs the DELETE — it is `DeleteWorkGroup`'s own member — so it
//!   is applied there rather than at creation.
//!
//! `AWS::Athena::DataCatalog`'s properties are `CreateDataCatalog`'s own members under the same
//! names: `Description`, `Name`, `Parameters`, `Tags` and the `Type` both the type and the call
//! declare required.
//!
//! `AWS::Athena::NamedQuery`'s properties are `CreateNamedQuery`'s own members under the same
//! names ([`NAMED_QUERY_PROPERTIES`]): `Database`, `Description`, `Name`, `QueryString` and the
//! `WorkGroup` the query is saved in. None of them is this resource's identity: Athena MINTS a
//! `NamedQueryId` for the saved query, which is what the create reports back as the resource's
//! physical id ([`create_named_query`]) and what every call on one takes — the `Name` a
//! declaration states is only what the query is called, and a workgroup may hold two queries
//! under one name. The type publishes no `Tags` property and `CreateNamedQuery` takes no tag
//! list, so CloudFormation propagates no tag to a saved query.
//!
//! `AWS::Athena::CapacityReservation`'s properties are `CreateCapacityReservation`'s own
//! members under the same names — the `Name` it is created under, `TargetDpus` and `Tags` —
//! plus the `CapacityAssignmentConfiguration` that maps workgroups
//! onto the reservation, which is `PutCapacityAssignmentConfiguration`'s own mapping and is
//! therefore applied by that call once the reservation exists
//! ([`CAPACITY_RESERVATION_PROPERTIES`]) — under that CALL's own member names, this type being
//! the one here whose published property for a value is spelled differently from the member
//! that applies it ([`capacity_assignments`]). Its identity is NOT that name: the type's primary
//! identifier is the reservation's ARN, which is what its `Ref` resolves to and therefore
//! this resource's physical id ([`capacity_reservation_arn`]) — every Athena call on one
//! still takes the name, which is the ARN's last segment ([`reservation_name`]). Its removal
//! takes the two steps Athena requires: "a
//! reservation must be cancelled before it can be deleted", and a cancellation is not complete
//! when the call that asked for it answers, so the delete asks for the cancellation and the
//! removal is reported finished only once the reservation has left the account
//! ([`removal`]).
//!
//! `AWS::Athena::PreparedStatement`'s properties are `CreatePreparedStatement`'s own members
//! under the same names ([`PREPARED_STATEMENT_PROPERTIES`]): `Description`, `QueryStatement`,
//! the `StatementName` the statement is prepared under and the `WorkGroup` it belongs to. Its
//! identity is neither of those names alone but the PAIR of them — `CreatePreparedStatement`,
//! `GetPreparedStatement`, `UpdatePreparedStatement` and `DeletePreparedStatement` each take
//! both to address one statement, and two workgroups may each hold a statement under one name
//! — which is this type's composite primary identifier
//! ([`crate::state::template::composite_identity_properties`]) and therefore this resource's
//! physical id ([`statement_address`] reads the pair back out of it). The type publishes no
//! `Tags` property and that call takes no tag list, so CloudFormation propagates no tag to a
//! prepared statement.
//!
//! A declared property this arm does not apply is REFUSED rather than dropped
//! ([`refuse_unapplied_properties`]), at the top level and inside the workgroup configuration
//! alike: a resource reported created with less than its declaration asked for is the shallow
//! success this arm exists to avoid.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use super::{
    applicable_tags, call_rest_json, denied_by_the_service_role, key_value_tag_list, percent_encoded,
    Created, Readiness, Refusal, Removal,
};
use crate::state::provisioner::tags_of;
use crate::state::StoredResource;

/// The resource types this module provisions.
pub(super) const ATHENA_WORK_GROUP: &str = "AWS::Athena::WorkGroup";
/// See [`ATHENA_WORK_GROUP`].
pub(super) const ATHENA_DATA_CATALOG: &str = "AWS::Athena::DataCatalog";
/// See [`ATHENA_WORK_GROUP`]. Visible to the rest of this service's state because more than one
/// module answers about this type: the identity in force is the `NamedQueryId` Athena minted
/// ([`crate::state::template::identity_is_service_assigned`]), and the properties a saved query
/// cannot take anew live beside it
/// ([`crate::state::template::replacement_properties`]).
pub(in crate::state) const ATHENA_NAMED_QUERY: &str = "AWS::Athena::NamedQuery";
/// See [`ATHENA_WORK_GROUP`]. The reservation is created UNDER the name its declaration
/// states, which is what every Athena call on one takes; the resource is IDENTIFIED by that
/// name's ARN ([`capacity_reservation_arn`]).
pub(in crate::state) const ATHENA_CAPACITY_RESERVATION: &str =
    "AWS::Athena::CapacityReservation";
/// See [`ATHENA_WORK_GROUP`]. A prepared statement is addressed by its own name TOGETHER with
/// the workgroup that holds it, which is this type's composite primary identifier and so this
/// resource's physical id ([`statement_address`]); visible to the rest of this service's state
/// because that identity rule lives beside the other per-type answers
/// ([`crate::state::template::composite_identity_properties`]).
pub(in crate::state) const ATHENA_PREPARED_STATEMENT: &str = "AWS::Athena::PreparedStatement";

/// Amazon Athena's signing name, which is what routes the in-process call to its own handlers
/// (that model's `sigv4Name: athena`, `smithy_query(query="service_info")`). It speaks
/// `restJson1`, so each operation is named by the method and URI its model binds it to
/// ([`athena_route`]) rather than by an `X-Amz-Target` header.
const ATHENA_SIGNING_NAME: &str = "athena";

/// Amazon Athena's ARN namespace, which that model carries as `awsService.arnNamespace`
/// (`athena`, `smithy_query(query="service_info")`) — the service segment of every ARN of
/// one of its resources.
const ATHENA_ARN_NAMESPACE: &str = "athena";

/// The RESOURCE-TYPE segment a capacity reservation's ARN carries, from the "Resource types
/// defined by Amazon Athena" table of the IAM Service Authorization Reference:
/// `arn:${Partition}:athena:${Region}:${Account}:capacity-reservation/${CapacityReservationName}`.
const CAPACITY_RESERVATION_SEGMENT: &str = "capacity-reservation";

/// How long [`release_capacity_reservation`] waits before it looks at the reservation's
/// status again, and how many looks it makes.
///
/// The walk waits for Athena's own transitions — an allocation completing, a cancellation
/// completing — so it waits for the STATUS rather than for a span, with a bound generous
/// enough that a loaded host cannot turn a slow transition into capacity reported released
/// while it is still held.
const RELEASE_CHECK_INTERVAL: ::std::time::Duration = ::std::time::Duration::from_millis(100);
/// See [`RELEASE_CHECK_INTERVAL`].
const RELEASE_CHECKS: usize = 600;

/// The ARN of the capacity reservation `name` in `region`, which is what identifies one
/// resource of `AWS::Athena::CapacityReservation`: the type's primary identifier, the value
/// its `Ref` and its `Arn` attribute resolve to
/// ([`crate::state::template::return_values`]), and the ARN Athena's own tagging calls
/// resolve that reservation by.
///
/// Built here rather than in the return-value catalogue so the ARN a stack publishes and the
/// name this module addresses the reservation by ([`reservation_name`]) are one form read
/// two ways: the account id is the one this emulator mints, and the last segment is the name
/// the reservation was created under.
pub(in crate::state) fn capacity_reservation_arn(region: &str, name: &str) -> String {
    ::emulator_server::emulator_arn(
        ATHENA_ARN_NAMESPACE,
        region,
        &format!("{CAPACITY_RESERVATION_SEGMENT}/{name}"),
    )
}

/// The NAME of the capacity reservation `physical_resource_id` identifies, which is what
/// every Athena call on one takes.
///
/// This resource's physical id is the reservation's ARN
/// ([`capacity_reservation_arn`]), whose last segment is that name — a
/// `CapacityReservationName` matches `^[a-zA-Z0-9._-]+$`, so it carries no separator of its
/// own and the split is unambiguous. An id that is a bare name — a record from before the
/// identity was the ARN — names the reservation as it stands.
fn reservation_name(physical_resource_id: &str) -> &str {
    physical_resource_id
        .rsplit('/')
        .next()
        .unwrap_or(physical_resource_id)
}

/// The code a refusal of this module's own carries for a declaration it cannot act on: the same
/// one the catalogue's arms use for a property this emulator does not apply.
const NOT_IMPLEMENTED: &str = "NotImplemented";

/// The code a refusal carries for a declaration that states none of a required property.
const MISSING_PROPERTY: &str = "InvalidRequest";

/// The code a refusal carries for a step this module could not complete at all — neither the
/// declaration's fault nor an operation nobody has written.
const INTERNAL_FAILURE: &str = "InternalFailure";

/// The state a created workgroup is in, which is one of the two values Athena's `WorkGroupState`
/// enum admits (`smithy_query(query="shape",shape="WorkGroupState")`): `CreateWorkGroup` takes no
/// state member at all, so this is the state a declaration stating none asks for.
const WORK_GROUP_STATE_ENABLED: &str = "ENABLED";

/// Which of these types one resource is.
///
/// Visible to the whole of this service's state module, because it travels with
/// [`super::Owner`]: the algorithm resolves a type's owner once and passes it back here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::state) enum Kind {
    /// `AWS::Athena::WorkGroup`.
    WorkGroup,
    /// `AWS::Athena::DataCatalog`.
    DataCatalog,
    /// `AWS::Athena::NamedQuery`.
    NamedQuery,
    /// `AWS::Athena::CapacityReservation`.
    CapacityReservation,
    /// `AWS::Athena::PreparedStatement`.
    PreparedStatement,
}

/// The kind `resource_type` names, or `None` for a type this module does not own.
pub(super) fn kind_of(resource_type: &str) -> Option<Kind> {
    match resource_type {
        ATHENA_WORK_GROUP => Some(Kind::WorkGroup),
        ATHENA_DATA_CATALOG => Some(Kind::DataCatalog),
        ATHENA_NAMED_QUERY => Some(Kind::NamedQuery),
        ATHENA_CAPACITY_RESERVATION => Some(Kind::CapacityReservation),
        ATHENA_PREPARED_STATEMENT => Some(Kind::PreparedStatement),
        _ => None,
    }
}

/// Every property `AWS::Athena::WorkGroup` publishes. A declared property this list does not
/// carry is one no call here applies, and is refused rather than dropped.
const WORK_GROUP_PROPERTIES: &[&str] = &[
    "Description",
    "Name",
    "RecursiveDeleteOption",
    "State",
    "Tags",
    "WorkGroupConfiguration",
];

/// Every member the type's `WorkGroupConfiguration` property publishes, which are the members of
/// `CreateWorkGroup`'s own `Configuration` structure under the same names.
///
/// Source: `WorkGroupConfiguration`'s member list
/// (`smithy_query(query="shape",shape="WorkGroupConfiguration")`), intersected with the members
/// the type's `WorkGroupConfiguration` property publishes.
const CONFIGURATION_PROPERTIES: &[&str] = &[
    "AdditionalConfiguration",
    "BytesScannedCutoffPerQuery",
    "CustomerContentEncryptionConfiguration",
    "EnforceWorkGroupConfiguration",
    "EngineVersion",
    "ExecutionRole",
    "PublishCloudWatchMetricsEnabled",
    "RequesterPaysEnabled",
    "ResultConfiguration",
];

/// Every member the configuration's `ResultConfiguration` publishes
/// (`smithy_query(query="shape",shape="ResultConfiguration")`).
const RESULT_CONFIGURATION_PROPERTIES: &[&str] = &[
    "AclConfiguration",
    "EncryptionConfiguration",
    "ExpectedBucketOwner",
    "OutputLocation",
];

/// The property carrying the workgroup's configuration, and the member of `CreateWorkGroup` that
/// takes it.
const WORK_GROUP_CONFIGURATION: &str = "WorkGroupConfiguration";
/// See [`WORK_GROUP_CONFIGURATION`].
const CONFIGURATION_MEMBER: &str = "Configuration";

/// The member of `UpdateWorkGroup` that carries a changed configuration, and the member of it
/// that carries a changed result configuration.
///
/// `WorkGroupConfigurationUpdates` is `WorkGroupConfiguration` member for member except for the
/// result configuration, which it takes as `ResultConfigurationUpdates`
/// (`smithy_query(query="shape",shape="WorkGroupConfigurationUpdates")`) — "the result
/// configuration information about the queries in this workgroup that will be updated" — so a
/// declared configuration reaches the update under those two names and travels as written
/// otherwise.
const CONFIGURATION_UPDATES_MEMBER: &str = "ConfigurationUpdates";
/// See [`CONFIGURATION_UPDATES_MEMBER`].
const RESULT_CONFIGURATION_UPDATES_MEMBER: &str = "ResultConfigurationUpdates";

/// The configuration members `WorkGroupConfigurationUpdates` publishes a `Remove…` flag for,
/// paired with that flag: the flag is what CLEARS the stored member, so a deployment that drops
/// one of these really takes it off the workgroup.
const CONFIGURATION_REMOVE_FLAGS: &[(&str, &str)] = &[
    (
        "BytesScannedCutoffPerQuery",
        "RemoveBytesScannedCutoffPerQuery",
    ),
    (
        "CustomerContentEncryptionConfiguration",
        "RemoveCustomerContentEncryptionConfiguration",
    ),
];

/// The same for the members of `ResultConfigurationUpdates`
/// (`smithy_query(query="shape",shape="ResultConfigurationUpdates")`), every one of which has a
/// flag of its own.
const RESULT_REMOVE_FLAGS: &[(&str, &str)] = &[
    ("AclConfiguration", "RemoveAclConfiguration"),
    ("EncryptionConfiguration", "RemoveEncryptionConfiguration"),
    ("ExpectedBucketOwner", "RemoveExpectedBucketOwner"),
    ("OutputLocation", "RemoveOutputLocation"),
];

/// The members of `CreateWorkGroup` a declaration states under the same names, beside the
/// configuration and the name the workgroup is created under.
const WORK_GROUP_CREATE_MEMBERS: &[&str] = &["Description"];

/// Every property `AWS::Athena::DataCatalog` publishes, which are `CreateDataCatalog`'s own
/// members under the same names
/// (`smithy_query(query="operation",operation="CreateDataCatalog")`).
const DATA_CATALOG_PROPERTIES: &[&str] =
    &["Description", "Name", "Parameters", "Tags", "Type"];

/// The members of `CreateDataCatalog` a declaration states beside the name and the required
/// type.
const DATA_CATALOG_CREATE_MEMBERS: &[&str] = &["Description", "Parameters"];

/// Every property `AWS::Athena::NamedQuery` publishes, which are `CreateNamedQuery`'s own
/// members under the same names
/// (`smithy_query(query="operation",operation="CreateNamedQuery")`, less the
/// `ClientRequestToken` that call mints an idempotency token under, which the TYPE does not
/// publish). A declared property this list does not carry is one no call here applies, and is
/// refused rather than dropped.
const NAMED_QUERY_PROPERTIES: &[&str] =
    &["Database", "Description", "Name", "QueryString", "WorkGroup"];

/// The members of `CreateNamedQuery` a declaration states under the same names, which for this
/// type is every property it publishes: the name is a member of the CALL rather than this
/// resource's identity, so none of them is held back for the identity the create answers with.
const NAMED_QUERY_CREATE_MEMBERS: &[&str] = NAMED_QUERY_PROPERTIES;

/// Every property `AWS::Athena::PreparedStatement` publishes, which are
/// `CreatePreparedStatement`'s own members under the same names
/// (`smithy_query(query="operation",operation="CreatePreparedStatement")`). A declared property
/// this list does not carry is one no call here applies, and is refused rather than dropped.
const PREPARED_STATEMENT_PROPERTIES: &[&str] =
    &["Description", "QueryStatement", "StatementName", "WorkGroup"];

/// The members `CreatePreparedStatement` and `UpdatePreparedStatement` take beside the pair that
/// identifies the statement: the SQL the statement is prepared from, which both calls declare
/// required, and the description it carries.
const PREPARED_STATEMENT_WRITE_MEMBERS: &[&str] = &["Description", "QueryStatement"];

/// The property, and member, carrying the SQL a prepared statement is prepared from.
const QUERY_STATEMENT: &str = "QueryStatement";

/// The member every Athena call on a prepared statement carries its own name in.
const STATEMENT_NAME_MEMBER: &str = "StatementName";

/// Every property `AWS::Athena::CapacityReservation` publishes: the `Name` the reservation is
/// created under (which its `Ref` resolves to the ARN of), the
/// `TargetDpus` `CreateCapacityReservation` requires, its `Tags`, and the
/// [`CAPACITY_ASSIGNMENT_CONFIGURATION`] the workgroups that run on the reservation are
/// assigned through. A declared property this list does not carry is one no call here
/// applies, and is refused rather than dropped.
const CAPACITY_RESERVATION_PROPERTIES: &[&str] = &[
    "CapacityAssignmentConfiguration",
    "Name",
    "Tags",
    "TargetDpus",
];

/// The members of `CreateCapacityReservation` a declaration states beside the name it is
/// created under: the number of data processing units it requests, which both the type and
/// the call declare required.
const CAPACITY_RESERVATION_CREATE_MEMBERS: &[&str] = &["TargetDpus"];

/// The property, and member, carrying how much capacity the reservation requests.
const TARGET_DPUS: &str = "TargetDpus";

/// The property carrying which workgroups run on the reservation, which is applied by the one
/// call that takes such a mapping: "a mapping between one or more workgroups and a capacity
/// reservation" (`CapacityAssignment`), put by `PutCapacityAssignmentConfiguration`.
const CAPACITY_ASSIGNMENT_CONFIGURATION: &str = "CapacityAssignmentConfiguration";

/// The one member `CAPACITY_ASSIGNMENT_CONFIGURATION` publishes, which is also the member
/// `PutCapacityAssignmentConfiguration` takes the mapping as.
const CAPACITY_ASSIGNMENTS_MEMBER: &str = "CapacityAssignments";

/// The one property a `CapacityAssignment` of this resource TYPE publishes: "the list of
/// workgroup names for the capacity assignment", which the type spells `WorkgroupNames`.
const WORK_GROUP_NAMES_PROPERTY: &str = "WorkgroupNames";

/// The member `PutCapacityAssignmentConfiguration` takes those same names as, which Athena's
/// own model spells with a capital G (`CapacityAssignment$WorkGroupNames`,
/// `smithy_query(query="shape",shape="CapacityAssignment")`).
///
/// The one member name these two surfaces spell differently, which is why the assignment list
/// is rewritten rather than passed through ([`capacity_assignments`]).
const WORK_GROUP_NAMES_MEMBER: &str = "WorkGroupNames";

/// Every property one `CapacityAssignment` of this type publishes. A declared member this list
/// does not carry is one no call here applies, and is refused rather than dropped.
const CAPACITY_ASSIGNMENT_PROPERTIES: &[&str] = &[WORK_GROUP_NAMES_PROPERTY];

/// The member `PutCapacityAssignmentConfiguration` addresses a reservation by.
const CAPACITY_RESERVATION_NAME_MEMBER: &str = "CapacityReservationName";

/// The member a read of the account's reservations carries them under, and the member of a
/// `CapacityReservation` reporting how far its allocation or its cancellation has got
/// (`smithy_query(query="shape",shape="CapacityReservation")`).
const CAPACITY_RESERVATIONS_MEMBER: &str = "CapacityReservations";

/// The `CapacityReservationStatus` a reservation whose requested capacity is allocated is in —
/// the status it is USABLE in — beside the one a cancelled reservation reaches, which is the
/// only status `DeleteCapacityReservation` takes one away from ("a reservation must be
/// cancelled before it can be deleted")
/// (`smithy_query(query="shape",shape="CapacityReservationStatus")`).
const CAPACITY_RESERVATION_ACTIVE: &str = "ACTIVE";
/// See [`CAPACITY_RESERVATION_ACTIVE`].
const CAPACITY_RESERVATION_CANCELLED: &str = "CANCELLED";
/// The status a reservation whose cancellation is still in progress is in; see
/// [`CAPACITY_RESERVATION_ACTIVE`].
const CAPACITY_RESERVATION_CANCELLING: &str = "CANCELLING";

/// The member `CreateNamedQuery` answers the saved query's minted id under, and the member
/// `GetNamedQuery` and `DeleteNamedQuery` address one by.
const NAMED_QUERY_ID_MEMBER: &str = "NamedQueryId";

/// The property, and member, naming what kind of catalog it is — required by the type and by
/// `CreateDataCatalog` and `UpdateDataCatalog` alike, so a declaration stating none describes no
/// catalog that could be created.
const CATALOG_TYPE: &str = "Type";

/// The member every per-resource Athena call addresses a workgroup by.
const WORK_GROUP_MEMBER: &str = "WorkGroup";
/// The member every per-resource Athena call addresses a data catalog by.
const NAME_MEMBER: &str = "Name";

/// The property asking for a workgroup's queries, named queries and prepared statements to be
/// removed with it, which is `DeleteWorkGroup`'s own `RecursiveDeleteOption` member.
const RECURSIVE_DELETE_OPTION: &str = "RecursiveDeleteOption";

/// The property carrying the workgroup's state, which is `UpdateWorkGroup`'s own `State` member.
const STATE_PROPERTY: &str = "State";

/// The property carrying a resource's own tags, which every create here takes as its `Tags`
/// list.
const TAGS_PROPERTY: &str = "Tags";

/// The member `GetDataCatalog`'s answer carries the catalog under, and the member of that
/// structure reporting how far its creation or deletion has got
/// (`smithy_query(query="shape",shape="DataCatalog")`).
const DATA_CATALOG_MEMBER: &str = "DataCatalog";
/// See [`DATA_CATALOG_MEMBER`]. The same member reports a capacity reservation's own status
/// (`smithy_query(query="shape",shape="CapacityReservation")`).
const STATUS_MEMBER: &str = "Status";

/// The member a paged listing of this service carries the cursor of the next page under, and
/// takes that cursor back as.
const NEXT_TOKEN_MEMBER: &str = "NextToken";

/// The status a created data catalog has reached when its creation is complete, and the marker
/// every status reporting a creation that could not be completed carries
/// (`smithy_query(query="shape",shape="DataCatalogStatus")`: `CREATE_COMPLETE` beside
/// `CREATE_FAILED` and the three `CREATE_FAILED_CLEANUP_…` it can move on to).
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
/// See [`CREATE_COMPLETE`].
const FAILED_MARKER: &str = "FAILED";

/// The members these types declare that Athena models as NUMBERS: the one data-usage limit the
/// configuration carries (`BytesScannedCutoffPerQuery`, a `long`), and the amount of capacity a
/// reservation requests (`TargetDpus`, an integer).
const NUMERIC_MEMBERS: &[&str] = &["BytesScannedCutoffPerQuery", "TargetDpus"];

/// The members they declare that Athena models as BOOLEANS: the three configuration switches and
/// the recursive-delete option, each a `BoxedBoolean`.
const BOOLEAN_MEMBERS: &[&str] = &[
    "EnforceWorkGroupConfiguration",
    "PublishCloudWatchMetricsEnabled",
    "RecursiveDeleteOption",
    "RequesterPaysEnabled",
];

/// Create the resource one of these types declares, in Amazon Athena itself — so a client that
/// deployed the stack can pass `!Ref <workgroup>` straight to `GetWorkGroup` or
/// `StartQueryExecution`, `!Ref <catalog>` to `GetDataCatalog` or a metadata read, and
/// `!GetAtt <query>.NamedQueryId` to `GetNamedQuery`.
///
/// `Err` is the owning service's own refusal of the create, which is what the resource fails
/// with: a name the account already holds, a catalog type it will not take, a parameter set a
/// catalog of that type does not admit, a workgroup no query can be saved in.
pub(super) async fn create(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    match kind {
        Kind::WorkGroup => create_work_group(ctx, region, resource, propagated).await,
        Kind::DataCatalog => create_data_catalog(ctx, region, resource, propagated).await,
        // A saved query is not taggable: the type publishes no `Tags` property and
        // `CreateNamedQuery` takes no tag list, so there is no call that could carry one of
        // the tags CloudFormation propagates to it.
        Kind::NamedQuery => create_named_query(ctx, region, resource).await,
        Kind::CapacityReservation => {
            create_capacity_reservation(ctx, region, resource, propagated).await
        }
        // A prepared statement is not taggable either: the type publishes no `Tags` property
        // and `CreatePreparedStatement` takes no tag list.
        Kind::PreparedStatement => create_prepared_statement(ctx, region, resource).await,
    }
}

/// Reserve the capacity an `AWS::Athena::CapacityReservation` declares, and assign the
/// workgroups that are to run on it.
///
/// A reservation is NAMED in Athena: `GetCapacityReservation`, `UpdateCapacityReservation`,
/// `CancelCapacityReservation` and `DeleteCapacityReservation` each address one by its name,
/// and a workgroup's queries run on the capacity assigned to it — so a stack that reported one
/// created while nothing reserved the capacity publishes a name that resolves to nothing, and
/// every workgroup the declaration meant to run on provisioned capacity runs on none.
///
/// The workgroup mapping is a call of its own: `CreateCapacityReservation` takes no
/// assignment, so a declaration carrying one is carried out by the single call that takes such
/// a mapping, against the reservation just created. An assignment Athena REFUSES — a workgroup
/// another live reservation already serves — fails the resource, and the capacity this call
/// reserved is released before that refusal propagates
/// ([`release_capacity_reservation`]): the stack records no physical id for a resource whose
/// create failed, so nothing else would ever take it back out of the account.
async fn create_capacity_reservation(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unapplied_properties(
        &resource.properties,
        &resource.resource_type,
        CAPACITY_RESERVATION_PROPERTIES,
    )?;
    let name = reservation_name(&resource.physical_resource_id).to_string();
    let mut request = declared_members(&resource.properties, CAPACITY_RESERVATION_CREATE_MEMBERS);
    if !request.contains_key(TARGET_DPUS) {
        return Err(Refusal {
            code: MISSING_PROPERTY.to_string(),
            message: format!("{} declares no {TARGET_DPUS}", resource.resource_type),
        });
    }
    request.insert(NAME_MEMBER.to_string(), Value::String(name.clone()));
    insert_tags(&mut request, &resource.properties, propagated);
    call_athena(
        ctx,
        region,
        "CreateCapacityReservation",
        &Value::Object(request),
    )
    .await?;
    if let Err(refusal) = put_capacity_assignments(
        ctx,
        region,
        &name,
        &resource.resource_type,
        &resource.properties,
    )
    .await
    {
        // The resource the template declares is the reservation AND the workgroups assigned
        // to it, so an assignment Athena refuses fails the resource. The stack records no
        // physical id for a resource whose create failed, so nothing would ever release the
        // capacity this call already reserved: it is released here, before the refusal
        // propagates, and what the stack reports is Athena's own refusal.
        if let Err(failure) = release_capacity_reservation(ctx, region, &name).await {
            return Err(Refusal {
                code: refusal.code,
                message: format!(
                    "{}; the capacity reservation it created was left behind: {failure}",
                    refusal.message,
                ),
            });
        }
        return Err(refusal);
    }
    // The reservation was created under the name CloudFormation decided, which is the one it
    // answers to; the identity the stack publishes for it is that name's ARN, which the
    // naming rules already computed ([`capacity_reservation_arn`]).
    Ok(Created::default())
}

/// Take the reservation `name` that this create reserved back out of the account, which is
/// what a create that cannot be completed leaves behind otherwise.
///
/// Athena's own two steps, which is why this is a walk rather than one call: "a reservation
/// must be cancelled before it can be deleted", only an ALLOCATED reservation can be
/// cancelled, and a cancellation is not complete when the call that asked for it answers. So
/// this looks at the status Athena reports and acts on it — cancelling the reservation once
/// it is allocated, deleting it once that cancellation is complete — until the account no
/// longer holds it. The CONDITION is what is waited on, not a span: each look asks that
/// service, and the bound is only there so a reservation that never settles cannot hold the
/// deployment open forever.
///
/// `Err` is Athena's refusal of one of those steps, which the caller reports beside its own:
/// the capacity really is still held, and a deployment that said otherwise would be reporting
/// a rollback it did not complete.
async fn release_capacity_reservation(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    name: &str,
) -> Result<(), Refusal> {
    for _ in 0..RELEASE_CHECKS {
        match capacity_reservation_status(ctx, region, name).await? {
            // The account no longer holds it, which is where this walk ends.
            None => return Ok(()),
            Some(status) if status == CAPACITY_RESERVATION_ACTIVE => {
                cancel_capacity_reservation(ctx, region, name).await?;
            }
            Some(status) if status == CAPACITY_RESERVATION_CANCELLED => {
                return delete_capacity_reservation(ctx, region, name).await;
            }
            // Still allocating, or still cancelling: the next step is not available yet.
            Some(_) => {}
        }
        ::tokio::time::sleep(RELEASE_CHECK_INTERVAL).await;
    }
    Err(Refusal {
        code: INTERNAL_FAILURE.to_string(),
        message: format!(
            "Amazon Athena did not release the capacity reservation {name} in time"
        ),
    })
}

/// Assign the workgroups a declaration's [`CAPACITY_ASSIGNMENT_CONFIGURATION`] maps onto the
/// reservation `name`, where it declares one. A declaration carrying none assigns nothing: the
/// reservation holds the capacity and no workgroup runs on it yet.
///
/// `resource_type` is the type whose declaration this is, which a refusal of a member no call
/// here applies names.
async fn put_capacity_assignments(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    name: &str,
    resource_type: &str,
    properties: &Value,
) -> Result<(), Refusal> {
    let Some(assignments) = declared(properties, CAPACITY_ASSIGNMENT_CONFIGURATION)
        .and_then(|configuration| declared(configuration, CAPACITY_ASSIGNMENTS_MEMBER))
    else {
        return Ok(());
    };
    let mut request = Map::new();
    request.insert(
        CAPACITY_RESERVATION_NAME_MEMBER.to_string(),
        Value::String(name.to_string()),
    );
    request.insert(
        CAPACITY_ASSIGNMENTS_MEMBER.to_string(),
        capacity_assignments(assignments, resource_type)?,
    );
    call_athena(
        ctx,
        region,
        "PutCapacityAssignmentConfiguration",
        &Value::Object(request),
    )
    .await
    .map(|_| ())
}

/// The `CapacityAssignments` list a declared configuration reaches
/// `PutCapacityAssignmentConfiguration` with: one assignment per declared assignment, each
/// carrying the workgroup names it states under the member that CALL takes them as.
///
/// This is the one member name the resource type and the owning API spell differently: the
/// type publishes the names of a `CapacityAssignment` as [`WORK_GROUP_NAMES_PROPERTY`] where
/// the call takes them as [`WORK_GROUP_NAMES_MEMBER`], so they are rewritten rather than
/// passed through under the type's own spelling — which the call would not recognise, leaving
/// the reservation serving no workgroup at all while the stack reported the declaration
/// applied.
///
/// A declared member of an assignment that the type publishes NO property for is refused
/// rather than dropped, for the reason [`refuse_unapplied_properties`] records; so is a
/// configuration whose assignments are not a list, which describes no mapping this call could
/// make.
fn capacity_assignments(assignments: &Value, resource_type: &str) -> Result<Value, Refusal> {
    let Some(declared_assignments) = assignments.as_array() else {
        return Err(Refusal {
            code: MISSING_PROPERTY.to_string(),
            message: format!(
                "the {CAPACITY_ASSIGNMENTS_MEMBER} of {resource_type} is a list of assignments"
            ),
        });
    };
    let mut carried = Vec::with_capacity(declared_assignments.len());
    for assignment in declared_assignments {
        refuse_unapplied_properties(assignment, resource_type, CAPACITY_ASSIGNMENT_PROPERTIES)?;
        let mut entry = Map::new();
        if let Some(names) = declared(assignment, WORK_GROUP_NAMES_PROPERTY) {
            entry.insert(
                WORK_GROUP_NAMES_MEMBER.to_string(),
                modelled(WORK_GROUP_NAMES_MEMBER, names),
            );
        }
        carried.push(Value::Object(entry));
    }
    Ok(Value::Array(carried))
}

/// Create the workgroup an `AWS::Athena::WorkGroup` declares, and put it in the state its
/// declaration asks for.
async fn create_work_group(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unapplied_properties(
        &resource.properties,
        &resource.resource_type,
        WORK_GROUP_PROPERTIES,
    )?;
    refuse_unapplied_configuration(&resource.properties, &resource.resource_type)?;
    let name = resource.physical_resource_id.clone();
    let mut request = declared_members(&resource.properties, WORK_GROUP_CREATE_MEMBERS);
    request.insert(NAME_MEMBER.to_string(), Value::String(name.clone()));
    if let Some(configuration) = declared(&resource.properties, WORK_GROUP_CONFIGURATION) {
        request.insert(
            CONFIGURATION_MEMBER.to_string(),
            modelled(CONFIGURATION_MEMBER, configuration),
        );
    }
    insert_tags(&mut request, &resource.properties, propagated);
    call_athena(ctx, region, "CreateWorkGroup", &Value::Object(request)).await?;
    // `CreateWorkGroup` takes no state, so a declaration asking for one other than the state a
    // create leaves is carried out by the one call that takes a workgroup's state.
    if let Some(state) = declared_text(&resource.properties, STATE_PROPERTY)
        .filter(|state| state != WORK_GROUP_STATE_ENABLED)
    {
        let mut update = Map::new();
        update.insert(WORK_GROUP_MEMBER.to_string(), Value::String(name));
        update.insert(STATE_PROPERTY.to_string(), Value::String(state));
        call_athena(ctx, region, "UpdateWorkGroup", &Value::Object(update)).await?;
    }
    // The workgroup was created under the name CloudFormation decided, which is the one it
    // answers to, and the type publishes no `Fn::GetAtt` attribute this arm reports.
    Ok(Created::default())
}

/// Register the data catalog an `AWS::Athena::DataCatalog` declares.
async fn create_data_catalog(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unapplied_properties(
        &resource.properties,
        &resource.resource_type,
        DATA_CATALOG_PROPERTIES,
    )?;
    let mut request = declared_members(&resource.properties, DATA_CATALOG_CREATE_MEMBERS);
    request.insert(
        NAME_MEMBER.to_string(),
        Value::String(resource.physical_resource_id.clone()),
    );
    request.insert(
        CATALOG_TYPE.to_string(),
        Value::String(required_catalog_type(resource, &resource.properties)?),
    );
    insert_tags(&mut request, &resource.properties, propagated);
    call_athena(ctx, region, "CreateDataCatalog", &Value::Object(request)).await?;
    Ok(Created::default())
}

/// Save the query an `AWS::Athena::NamedQuery` declares, and report the `NamedQueryId` Athena
/// minted for it as this resource's identity.
///
/// That id is what `Ref` resolves to and what the type's `NamedQueryId` attribute carries, and
/// no naming rule could compute it: Athena mints it, a workgroup may hold two queries under one
/// name, and `GetNamedQuery`, `UpdateNamedQuery` and `DeleteNamedQuery` each address a query by
/// that id and by nothing else. A create that answered no id would leave the stack publishing a
/// handle that resolves to nothing, so it is refused rather than reported as a resource created.
async fn create_named_query(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Created, Refusal> {
    refuse_unapplied_properties(
        &resource.properties,
        &resource.resource_type,
        NAMED_QUERY_PROPERTIES,
    )?;
    let request = declared_members(&resource.properties, NAMED_QUERY_CREATE_MEMBERS);
    let answered = call_athena(ctx, region, "CreateNamedQuery", &Value::Object(request)).await?;
    let named_query_id = answered
        .get(NAMED_QUERY_ID_MEMBER)
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .ok_or_else(|| Refusal {
            code: MISSING_PROPERTY.to_string(),
            message: format!(
                "Amazon Athena reported no {NAMED_QUERY_ID_MEMBER} for the named query it saved, \
                 which is what a reference to this resource resolves to"
            ),
        })?
        .to_string();
    Ok(Created {
        physical_resource_id: Some(named_query_id),
        // The `Id`/`NamedQueryId` attributes this type publishes are read off the identity
        // above, which the deployment re-points through the one place that step is written
        // ([`crate::state::template::adopt_identity`]), so none is reported a second time
        // here.
        attributes: BTreeMap::new(),
    })
}

/// Prepare the statement an `AWS::Athena::PreparedStatement` declares, in the workgroup its
/// declaration names.
///
/// A prepared statement is NAMED in Athena, inside that workgroup: `GetPreparedStatement`,
/// `UpdatePreparedStatement` and `DeletePreparedStatement` each address one by the pair, and a
/// query submitted with `EXECUTE <name>` runs the statement that workgroup holds under it. So a
/// stack that reported one prepared while nothing prepared it publishes a handle that resolves
/// to nothing and every query that executes the declared name fails.
///
/// `Err` is Athena's own refusal of the create — a workgroup this account does not hold, a name
/// that workgroup already holds a statement under, a workgroup already holding as many
/// statements as it can — which is what the resource fails with.
async fn create_prepared_statement(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Created, Refusal> {
    refuse_unapplied_properties(
        &resource.properties,
        &resource.resource_type,
        PREPARED_STATEMENT_PROPERTIES,
    )?;
    let mut request = declared_members(&resource.properties, PREPARED_STATEMENT_WRITE_MEMBERS);
    let (statement_name, work_group) = statement_address(resource)?;
    request.insert(
        STATEMENT_NAME_MEMBER.to_string(),
        Value::String(statement_name),
    );
    request.insert(WORK_GROUP_MEMBER.to_string(), Value::String(work_group));
    call_athena(
        ctx,
        region,
        "CreatePreparedStatement",
        &Value::Object(request),
    )
    .await?;
    // The statement was prepared under the pair that identifies it, which this resource's
    // physical id already carries, and the type publishes no `Fn::GetAtt` attribute.
    Ok(Created::default())
}

/// The statement's own name and the workgroup that holds it — the pair every Athena call on a
/// prepared statement takes.
///
/// It is this resource's physical id, which its type's composite primary identifier composes
/// from the declaration in that schema's own order (the statement's name first,
/// [`crate::state::template::composite_identity_properties`]), joined with the one separator
/// CloudFormation composes such an identifier with — so the split is the crate's own reading of
/// that identity ([`crate::state::template::composite_identity_pair_parts`]) rather than a
/// second one. Neither half can carry that separator: a `StatementName` matches
/// `^[a-zA-Z_][a-zA-Z0-9_@:]{1,256}$` and a `WorkGroupName` `^[a-zA-Z0-9._-]{1,128}$`.
///
/// An identifier that is NOT such a pair is a declaration that states neither half — whose own
/// model validation is what refuses it — so the properties are read for them, and a declaration
/// stating neither names no statement at all.
fn statement_address(resource: &StoredResource) -> Result<(String, String), Refusal> {
    if let Some((name, work_group)) =
        crate::state::template::composite_identity_pair_parts(&resource.physical_resource_id)
            .filter(|(name, work_group)| !name.is_empty() && !work_group.is_empty())
    {
        return Ok((name.to_string(), work_group.to_string()));
    }
    match (
        declared_text(&resource.properties, STATEMENT_NAME_MEMBER),
        declared_text(&resource.properties, WORK_GROUP_MEMBER),
    ) {
        (Some(name), Some(work_group)) => Ok((name, work_group)),
        (name, _) => Err(Refusal {
            code: MISSING_PROPERTY.to_string(),
            message: format!(
                "{} declares no {}",
                resource.resource_type,
                if name.is_none() {
                    STATEMENT_NAME_MEMBER
                } else {
                    WORK_GROUP_MEMBER
                }
            ),
        }),
    }
}

/// Whether the owning service reports the created resource ready.
///
/// A WORKGROUP is nothing is asked about: it exists from the moment `CreateWorkGroup` answers —
/// `GetWorkGroup` resolves it and a query can be submitted to it — and the state it is in is the
/// one its declaration asked for rather than a transient state it settles out of. A NAMED QUERY
/// is in that same position: `CreateNamedQuery` answers with the id `GetNamedQuery` already
/// resolves, and the modelled `NamedQuery` shape publishes no status at all, so there is nothing
/// a read could wait for. A PREPARED STATEMENT is too: `CreatePreparedStatement` answers once
/// the statement is in its workgroup, and the modelled `PreparedStatement` shape publishes no
/// status either.
///
/// A DATA CATALOG publishes a `Status` of its own, and Athena creates one of them
/// asynchronously: "the `LAMBDA`, `GLUE`, and `HIVE` data catalog types are created
/// synchronously … the `FEDERATED` data catalog type is created asynchronously", which is why
/// this asks rather than assumes. A status reporting a creation that could not be completed is
/// a failure nothing is going to bring up, so the resource fails with it rather than waiting the
/// window out.
pub(super) async fn readiness(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    physical_resource_id: &str,
) -> Result<Readiness, Refusal> {
    // A CAPACITY RESERVATION comes up over a span of its own: "when a reservation is
    // initially created, it has no DPUs. Athena allocates DPUs until the allocated amount
    // equals the requested amount" (`CapacityReservation`), and a workgroup's queries run on
    // the capacity only once it is allocated — so that arm asks until Athena reports the
    // reservation ACTIVE. A reservation that has left that path (one being cancelled, or
    // cancelled) is not going to come up, and one the account no longer holds is a creation
    // nothing can report ready.
    if kind == Kind::CapacityReservation {
        // Addressed by the reservation's NAME, which is what every Athena call on one takes
        // and which this resource's identity carries ([`reservation_name`]).
        let name = reservation_name(physical_resource_id);
        return Ok(
            match capacity_reservation_status(ctx, region, name).await? {
                None => Readiness::Failed(format!(
                    "Amazon Athena holds no capacity reservation named {name}"
                )),
                Some(status) if status == CAPACITY_RESERVATION_ACTIVE => Readiness::Ready,
                Some(status)
                    if status == CAPACITY_RESERVATION_CANCELLING
                        || status == CAPACITY_RESERVATION_CANCELLED =>
                {
                    Readiness::Failed(status)
                }
                Some(status) => Readiness::Pending(status),
            },
        );
    }
    if kind != Kind::DataCatalog {
        return Ok(Readiness::Ready);
    }
    let mut request = Map::new();
    request.insert(
        NAME_MEMBER.to_string(),
        Value::String(physical_resource_id.to_string()),
    );
    let answered = call_athena(ctx, region, "GetDataCatalog", &Value::Object(request)).await?;
    let Some(status) = answered
        .get(DATA_CATALOG_MEMBER)
        .and_then(|catalog| catalog.get(STATUS_MEMBER))
        .and_then(Value::as_str)
    else {
        // A catalog type Athena creates synchronously reports no status at all, and the create
        // already answered for it.
        return Ok(Readiness::Ready);
    };
    Ok(if status == CREATE_COMPLETE {
        Readiness::Ready
    } else if status.contains(FAILED_MARKER) {
        Readiness::Failed(status.to_string())
    } else {
        Readiness::Pending(status.to_string())
    })
}

/// Whether the owning service has finished removing a deleted resource.
///
/// Nothing is asked for four of the five: `DeleteWorkGroup`, `DeleteDataCatalog`,
/// `DeleteNamedQuery` and `DeletePreparedStatement` each take the resource away as they answer —
/// the catalog's delete
/// answers with the record the registry no longer holds — so Athena reports no state a removed
/// one is still being deleted in.
///
/// A CAPACITY RESERVATION is removed in two steps, because Athena's own rule is two steps: "a
/// reservation must be cancelled before it can be deleted"
/// (`DeleteCapacityReservation`), and a cancellation is not complete when the call that asked
/// for it answers. So the delete asks for the cancellation ([`delete`]) and this reports the
/// removal still pending until Athena reports the reservation CANCELLED, at which point the
/// delete that takes it out of the account is made — the call that finishes the removal the
/// stack asked for, and the one thing that makes a later `GetCapacityReservation` of that name
/// miss.
pub(super) async fn removal(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    physical_resource_id: &str,
) -> Result<Removal, Refusal> {
    if kind != Kind::CapacityReservation {
        return Ok(Removal::Gone);
    }
    // Addressed by the reservation's NAME, as every Athena call on one is.
    let name = reservation_name(physical_resource_id);
    match capacity_reservation_status(ctx, region, name).await? {
        // The account no longer holds it, which is what the delete below leaves behind.
        None => Ok(Removal::Gone),
        Some(status) if status == CAPACITY_RESERVATION_CANCELLED => {
            delete_capacity_reservation(ctx, region, name).await?;
            Ok(Removal::Gone)
        }
        // A reservation that reached ACTIVE after the delete was asked for — one whose
        // allocation was still in flight then — is cancelled here, which is the step its
        // removal is waiting on.
        Some(status) if status == CAPACITY_RESERVATION_ACTIVE => {
            cancel_capacity_reservation(ctx, region, name).await?;
            Ok(Removal::Pending(status))
        }
        Some(status) => Ok(Removal::Pending(status)),
    }
}

/// Ask for the cancellation of the reservation `name`, which "releases the capacity" it holds
/// and is the step `DeleteCapacityReservation` requires before it will take one away.
async fn cancel_capacity_reservation(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    name: &str,
) -> Result<(), Refusal> {
    let mut request = Map::new();
    request.insert(NAME_MEMBER.to_string(), Value::String(name.to_string()));
    call_athena(
        ctx,
        region,
        "CancelCapacityReservation",
        &Value::Object(request),
    )
    .await
    .map(|_| ())
}

/// The status Amazon Athena reports the reservation `name` in, or `None` where the account
/// holds no reservation under that name.
///
/// Read off the account's own listing rather than a read by name: `ListCapacityReservations`
/// "lists the capacity reservations for the current account" and reports nothing for a name
/// the account does not hold, so the ABSENCE of a reservation is an answer this read carries
/// rather than a refusal that would have to be told apart from every other bad request (Athena
/// models one client error for all of them).
async fn capacity_reservation_status(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    name: &str,
) -> Result<Option<String>, Refusal> {
    let mut request = Map::new();
    for _ in 0..MAX_RESERVATION_PAGES {
        let answered = call_athena(
            ctx,
            region,
            "ListCapacityReservations",
            &Value::Object(request.clone()),
        )
        .await?;
        let page = answered
            .get(CAPACITY_RESERVATIONS_MEMBER)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for reservation in &page {
            if reservation.get(NAME_MEMBER).and_then(Value::as_str) == Some(name) {
                return Ok(reservation
                    .get(STATUS_MEMBER)
                    .and_then(Value::as_str)
                    .map(ToString::to_string));
            }
        }
        // Every page of the listing is walked: the reservation this stack created is not
        // necessarily on the first one.
        let Some(next) = answered
            .get(NEXT_TOKEN_MEMBER)
            .and_then(Value::as_str)
            .filter(|token| !token.is_empty())
        else {
            return Ok(None);
        };
        request.insert(
            NEXT_TOKEN_MEMBER.to_string(),
            Value::String(next.to_string()),
        );
    }
    Ok(None)
}

/// How many pages of the account's capacity reservations one read of a reservation's status
/// walks.
///
/// The walk follows the owning service's own cursors, so its length is that service's rather
/// than this one's: the bound is here so a cursor that did not advance cannot spin this call
/// forever. Far above the pages an account's reservations fill (`MaxCapacityReservationsCount`
/// bounds one page at 50), so no reservation a stack created is out of its reach.
const MAX_RESERVATION_PAGES: usize = 1_000;

/// Take the cancelled reservation `name` out of the account: "a deleted reservation is
/// immediately removed from your account and can no longer be referenced"
/// (`DeleteCapacityReservation`).
async fn delete_capacity_reservation(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    name: &str,
) -> Result<(), Refusal> {
    let mut request = Map::new();
    request.insert(NAME_MEMBER.to_string(), Value::String(name.to_string()));
    call_athena(
        ctx,
        region,
        "DeleteCapacityReservation",
        &Value::Object(request),
    )
    .await
    .map(|_| ())
}

/// Apply a CHANGED declaration to the resource the stack already has, through the owning
/// service's own update — the call that takes the resource's NAME, so it keeps its identity and
/// nothing is replaced.
///
/// `Ok(None)` is a change neither call can make: a declaration that DROPS a value the resource
/// was created with, where the update publishes no member that clears it. Athena's updates take
/// what to SET; the only clearing members either of them has are the `Remove…` flags of a
/// workgroup's configuration ([`CONFIGURATION_REMOVE_FLAGS`], [`RESULT_REMOVE_FLAGS`]), which
/// are sent for exactly the members they govern. Reporting the rest as not applied is what keeps
/// a deployment from being called a success that left the old value in place.
pub(super) async fn update(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    resource: &StoredResource,
    declared_properties: &Value,
) -> Result<Option<Created>, Refusal> {
    // The DECLARED document, not the record's: by the time this is reached the resource carries
    // the properties it was CREATED with, so a property the new declaration introduces is only
    // in `declared_properties`.
    match kind {
        Kind::WorkGroup => update_work_group(ctx, region, resource, declared_properties).await,
        Kind::DataCatalog => update_data_catalog(ctx, region, resource, declared_properties).await,
        // A saved query takes no changed declaration at all: every property of the type is
        // fixed when the query is saved, so a declaration stating one of them differently asks
        // for a DIFFERENT query and is carried out by REPLACING the resource
        // ([`crate::state::template::replacement_properties`] carries the four beside its
        // name). Reporting a change that reached here as not applied is what keeps such a
        // deployment from being called a success that left the old query in place.
        Kind::NamedQuery => Ok(None),
        Kind::CapacityReservation => {
            update_capacity_reservation(ctx, region, resource, declared_properties).await
        }
        Kind::PreparedStatement => {
            update_prepared_statement(ctx, region, resource, declared_properties).await
        }
    }
}

/// Apply a changed declaration to the prepared statement the stack already has.
///
/// `UpdatePreparedStatement` "updates a prepared statement" and takes the SQL and the
/// description with the pair that identifies it, so a declaration stating either differently is
/// carried out by it and the statement keeps its identity. A declaration that DROPS the
/// description is a change that call cannot make — it publishes no member that clears one, and a
/// request leaving it out leaves the stored description as it was — so it is reported as not
/// applied rather than as a success that left the old description on the statement.
async fn update_prepared_statement(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared_properties: &Value,
) -> Result<Option<Created>, Refusal> {
    refuse_unapplied_properties(
        declared_properties,
        &resource.resource_type,
        PREPARED_STATEMENT_PROPERTIES,
    )?;
    if dropped(&resource.properties, declared_properties, "Description") {
        return Ok(None);
    }
    let mut request = declared_members(declared_properties, PREPARED_STATEMENT_WRITE_MEMBERS);
    if !request.contains_key(QUERY_STATEMENT) {
        // The SQL is required by the type and by the call alike, so a declaration stating none
        // describes no statement this call could leave in place.
        return Err(Refusal {
            code: MISSING_PROPERTY.to_string(),
            message: format!("{} declares no {QUERY_STATEMENT}", resource.resource_type),
        });
    }
    let (statement_name, work_group) = statement_address(resource)?;
    request.insert(
        STATEMENT_NAME_MEMBER.to_string(),
        Value::String(statement_name),
    );
    request.insert(WORK_GROUP_MEMBER.to_string(), Value::String(work_group));
    call_athena(
        ctx,
        region,
        "UpdatePreparedStatement",
        &Value::Object(request),
    )
    .await?;
    Ok(Some(Created::default()))
}

/// Apply a changed declaration to the capacity reservation the stack already has.
///
/// `UpdateCapacityReservation` "updates the number of requested data processing units for the
/// capacity reservation" and takes that amount with the reservation's name, so a declaration
/// asking for another amount is carried out by it; the workgroups that run on the reservation
/// are re-assigned by the one call that takes such a mapping, which REPLACES the configuration
/// it holds. A declaration that DROPS the assignment configuration is a change neither call
/// makes — `PutCapacityAssignmentConfiguration` requires at least the mapping it is given, and
/// Athena publishes no call that takes a reservation's assignments off — so it is reported as
/// not applied rather than as a success that left the old workgroups running on it.
async fn update_capacity_reservation(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared_properties: &Value,
) -> Result<Option<Created>, Refusal> {
    refuse_unapplied_properties(
        declared_properties,
        &resource.resource_type,
        CAPACITY_RESERVATION_PROPERTIES,
    )?;
    if dropped(
        &resource.properties,
        declared_properties,
        CAPACITY_ASSIGNMENT_CONFIGURATION,
    ) {
        return Ok(None);
    }
    let mut request = declared_members(declared_properties, CAPACITY_RESERVATION_CREATE_MEMBERS);
    if !request.contains_key(TARGET_DPUS) {
        // The amount is required by the type and by the call alike, so a declaration stating
        // none describes no reservation this call could leave in place.
        return Err(Refusal {
            code: MISSING_PROPERTY.to_string(),
            message: format!("{} declares no {TARGET_DPUS}", resource.resource_type),
        });
    }
    // Both calls address the reservation by its NAME, which this resource's identity carries.
    let name = reservation_name(&resource.physical_resource_id).to_string();
    request.insert(NAME_MEMBER.to_string(), Value::String(name.clone()));
    call_athena(
        ctx,
        region,
        "UpdateCapacityReservation",
        &Value::Object(request),
    )
    .await?;
    put_capacity_assignments(
        ctx,
        region,
        &name,
        &resource.resource_type,
        declared_properties,
    )
    .await?;
    Ok(Some(Created::default()))
}

/// Apply a changed declaration to the workgroup the stack already has.
async fn update_work_group(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared_properties: &Value,
) -> Result<Option<Created>, Refusal> {
    refuse_unapplied_properties(
        declared_properties,
        &resource.resource_type,
        WORK_GROUP_PROPERTIES,
    )?;
    refuse_unapplied_configuration(declared_properties, &resource.resource_type)?;
    // A description the declaration drops cannot be taken off the workgroup: `UpdateWorkGroup`
    // publishes no member that clears one.
    if dropped(&resource.properties, declared_properties, "Description") {
        return Ok(None);
    }
    let Some(configuration_updates) = configuration_updates(
        declared(&resource.properties, WORK_GROUP_CONFIGURATION),
        declared(declared_properties, WORK_GROUP_CONFIGURATION),
    ) else {
        return Ok(None);
    };
    let mut request = declared_members(declared_properties, WORK_GROUP_CREATE_MEMBERS);
    request.insert(
        WORK_GROUP_MEMBER.to_string(),
        Value::String(resource.physical_resource_id.clone()),
    );
    // A declaration stating no state asks for the state a create leaves, which is the one value
    // `UpdateWorkGroup` has to be told to go back to.
    request.insert(
        STATE_PROPERTY.to_string(),
        Value::String(
            declared_text(declared_properties, STATE_PROPERTY)
                .unwrap_or_else(|| WORK_GROUP_STATE_ENABLED.to_string()),
        ),
    );
    if !configuration_updates.is_empty() {
        request.insert(
            CONFIGURATION_UPDATES_MEMBER.to_string(),
            Value::Object(configuration_updates),
        );
    }
    call_athena(ctx, region, "UpdateWorkGroup", &Value::Object(request)).await?;
    Ok(Some(Created::default()))
}

/// Apply a changed declaration to the data catalog the stack already has.
async fn update_data_catalog(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared_properties: &Value,
) -> Result<Option<Created>, Refusal> {
    refuse_unapplied_properties(
        declared_properties,
        &resource.resource_type,
        DATA_CATALOG_PROPERTIES,
    )?;
    // `UpdateDataCatalog` publishes no member that clears a description or a parameter set, so a
    // declaration that drops either reports the change as not applied.
    for property in DATA_CATALOG_CREATE_MEMBERS {
        if dropped(&resource.properties, declared_properties, property) {
            return Ok(None);
        }
    }
    let mut request = declared_members(declared_properties, DATA_CATALOG_CREATE_MEMBERS);
    request.insert(
        NAME_MEMBER.to_string(),
        Value::String(resource.physical_resource_id.clone()),
    );
    request.insert(
        CATALOG_TYPE.to_string(),
        Value::String(required_catalog_type(resource, declared_properties)?),
    );
    call_athena(ctx, region, "UpdateDataCatalog", &Value::Object(request)).await?;
    Ok(Some(Created::default()))
}

/// Delete the resource a stack created, addressed by the identifier it is known by: the name a
/// workgroup, a data catalog and a capacity reservation were created under, the id Athena
/// minted for a saved query, and the pair that identifies a prepared statement.
///
/// A workgroup's delete carries the `RecursiveDeleteOption` its declaration asked for, which is
/// what releases the named queries and prepared statements the workgroup holds with it.
///
/// A CAPACITY RESERVATION is not deleted here at all: Athena's rule is that "a reservation must
/// be cancelled before it can be deleted", and a cancellation is not complete when the call
/// that asked for it answers — so this asks for the cancellation and [`removal`] makes the
/// delete once Athena reports the reservation cancelled. A reservation the account no longer
/// holds, and one whose cancellation is already under way, need no call: asking again would
/// restart nothing.
pub(super) async fn delete(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Kind,
    resource: &StoredResource,
) -> Result<(), Refusal> {
    let mut request = Map::new();
    let (operation, member) = match kind {
        Kind::WorkGroup => {
            if let Some(recursive) = declared(&resource.properties, RECURSIVE_DELETE_OPTION) {
                request.insert(
                    RECURSIVE_DELETE_OPTION.to_string(),
                    modelled(RECURSIVE_DELETE_OPTION, recursive),
                );
            }
            ("DeleteWorkGroup", WORK_GROUP_MEMBER)
        }
        Kind::DataCatalog => ("DeleteDataCatalog", NAME_MEMBER),
        // A saved query is addressed by the id Athena minted for it, which is this resource's
        // physical id ([`create_named_query`]).
        Kind::NamedQuery => ("DeleteNamedQuery", NAMED_QUERY_ID_MEMBER),
        Kind::CapacityReservation => {
            // Addressed by the reservation's NAME, which this resource's identity — its ARN —
            // carries ([`reservation_name`]).
            let name = reservation_name(&resource.physical_resource_id);
            // Only an ACTIVE reservation has a cancellation to ask for: one still allocating
            // is not cancellable yet, one already cancelling or cancelled has nothing left to
            // cancel, and one the account no longer holds is gone. [`removal`] asks for the
            // cancellation of a reservation that reaches ACTIVE after this call, so the
            // removal makes progress whichever status the delete found it in.
            let held = capacity_reservation_status(ctx, region, name).await?;
            if held.as_deref() != Some(CAPACITY_RESERVATION_ACTIVE) {
                return Ok(());
            }
            return cancel_capacity_reservation(ctx, region, name).await;
        }
        Kind::PreparedStatement => {
            // Addressed by the PAIR that identifies it, which this resource's identity carries
            // ([`statement_address`]): `DeletePreparedStatement` takes the statement's own name
            // and the workgroup that holds it.
            let (statement_name, work_group) = statement_address(resource)?;
            request.insert(
                STATEMENT_NAME_MEMBER.to_string(),
                Value::String(statement_name),
            );
            request.insert(WORK_GROUP_MEMBER.to_string(), Value::String(work_group));
            return call_athena(
                ctx,
                region,
                "DeletePreparedStatement",
                &Value::Object(request),
            )
            .await
            .map(|_| ());
        }
    };
    request.insert(
        member.to_string(),
        Value::String(resource.physical_resource_id.clone()),
    );
    call_athena(ctx, region, operation, &Value::Object(request))
        .await
        .map(|_| ())
}

/// The `ConfigurationUpdates` a changed declaration reaches `UpdateWorkGroup` with, or `None`
/// where it drops a configuration member the call publishes no way to clear.
///
/// `before` is the configuration the resource was created with and `now` the one the deployment
/// declares. Each member `now` states travels under the update's own name for it; each member
/// `before` stated that `now` does not is cleared through the flag that governs it, and reports
/// the change as not applied where there is no such flag.
fn configuration_updates(
    before: Option<&Value>,
    now: Option<&Value>,
) -> Option<Map<String, Value>> {
    let mut updates = Map::new();
    for property in CONFIGURATION_PROPERTIES {
        let stated = now.and_then(|configuration| declared(configuration, property));
        if *property == "ResultConfiguration" {
            let result = result_configuration_updates(
                before.and_then(|configuration| declared(configuration, property)),
                stated,
            )?;
            if !result.is_empty() {
                updates.insert(
                    RESULT_CONFIGURATION_UPDATES_MEMBER.to_string(),
                    Value::Object(result),
                );
            }
            continue;
        }
        match stated {
            Some(value) => {
                updates.insert((*property).to_string(), modelled(property, value));
            }
            None => {
                if before
                    .and_then(|configuration| declared(configuration, property))
                    .is_some()
                {
                    let flag = remove_flag(CONFIGURATION_REMOVE_FLAGS, property)?;
                    updates.insert(flag.to_string(), Value::Bool(true));
                }
            }
        }
    }
    Some(updates)
}

/// [`configuration_updates`] for the result configuration, whose every member has a `Remove…`
/// flag of its own.
fn result_configuration_updates(
    before: Option<&Value>,
    now: Option<&Value>,
) -> Option<Map<String, Value>> {
    let mut updates = Map::new();
    for property in RESULT_CONFIGURATION_PROPERTIES {
        match now.and_then(|result| declared(result, property)) {
            Some(value) => {
                updates.insert((*property).to_string(), modelled(property, value));
            }
            None => {
                if before
                    .and_then(|result| declared(result, property))
                    .is_some()
                {
                    let flag = remove_flag(RESULT_REMOVE_FLAGS, property)?;
                    updates.insert(flag.to_string(), Value::Bool(true));
                }
            }
        }
    }
    Some(updates)
}

/// The `Remove…` flag that clears `property`, or `None` where the update publishes none.
fn remove_flag(flags: &'static [(&'static str, &'static str)], property: &str) -> Option<&'static str> {
    flags
        .iter()
        .find(|(member, _)| *member == property)
        .map(|(_, flag)| *flag)
}

/// Whether a changed declaration DROPS a property the resource was created with.
fn dropped(before: &Value, now: &Value, property: &str) -> bool {
    declared(before, property).is_some() && declared(now, property).is_none()
}

/// The `Type` a data catalog's declaration states — required by the type and by the calls that
/// create and update one — or the refusal for a declaration stating none, which describes no
/// catalog that could be created.
fn required_catalog_type(
    resource: &StoredResource,
    properties: &Value,
) -> Result<String, Refusal> {
    declared_text(properties, CATALOG_TYPE).ok_or_else(|| Refusal {
        code: MISSING_PROPERTY.to_string(),
        message: format!("{} declares no {CATALOG_TYPE}", resource.resource_type),
    })
}

/// Put the tags the resource carries on the request, as the `Tags` list Athena's own `Tag`
/// spells them with — less the keys in AWS's reserved namespace, which this service documents as
/// its own ("the `aws:` namespace holds the tags Amazon Web Services generates itself") and
/// refuses on every public call that takes a tag list.
fn insert_tags(
    request: &mut Map<String, Value>,
    properties: &Value,
    propagated: &[(String, String)],
) {
    let tags = applicable_tags(&tags_of(properties, propagated));
    if !tags.is_empty() {
        request.insert(TAGS_PROPERTY.to_string(), key_value_tag_list(&tags));
    }
}

/// One declared property, or `None` where the declaration states none or states it null.
fn declared<'a>(properties: &'a Value, property: &str) -> Option<&'a Value> {
    properties.get(property).filter(|value| !value.is_null())
}

/// One declared property as the TEXT it carries, or `None` where the declaration states none or
/// states it empty — an empty value names nothing.
fn declared_text(properties: &Value, property: &str) -> Option<String> {
    declared(properties, property)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
        .map(ToString::to_string)
}

/// The members of `members` a declaration states, as the request carries them: the type and the
/// API spell each one identically, so every value goes through as the template wrote it — read
/// as the TYPE the owning API models it as ([`modelled`]).
fn declared_members(properties: &Value, members: &[&str]) -> Map<String, Value> {
    let mut request = Map::new();
    for member in members {
        if let Some(value) = declared(properties, member) {
            request.insert((*member).to_string(), modelled(member, value));
        }
    }
    request
}

/// One declared value as the TYPE Athena models that member as, through the one walk every
/// provisioning arm in this position shares ([`super::modelled_declaration`]): the members these
/// types declare as NUMBERS are [`NUMERIC_MEMBERS`] and the ones they declare as BOOLEANS are
/// [`BOOLEAN_MEMBERS`], and every other member travels as the template wrote it.
fn modelled(member: &str, value: &Value) -> Value {
    super::modelled_declaration(member, value, &|member| {
        if NUMERIC_MEMBERS.contains(&member) {
            super::ModelledScalar::Number
        } else if BOOLEAN_MEMBERS.contains(&member) {
            super::ModelledScalar::Boolean
        } else {
            super::ModelledScalar::AsWritten
        }
    })
}

/// The refusal for a declared property this module does not apply, naming which property it was:
/// refusing is what keeps a resource from being reported as created — or as updated — with less
/// than its declaration asked for.
fn refuse_unapplied_properties(
    properties: &Value,
    resource_type: &str,
    published: &[&str],
) -> Result<(), Refusal> {
    let Value::Object(properties) = properties else {
        return Ok(());
    };
    for property in properties.keys() {
        if published.contains(&property.as_str()) {
            continue;
        }
        return Err(Refusal {
            code: NOT_IMPLEMENTED.to_string(),
            message: format!(
                "this emulator does not apply the {property} property of {resource_type}"
            ),
        });
    }
    Ok(())
}

/// [`refuse_unapplied_properties`] one level in, for the members of a workgroup's declared
/// configuration and of the result configuration inside it: a configuration member no call here
/// carries would leave the workgroup configured with less than the declaration asked for, which
/// is the setting a query in it then does not honour.
fn refuse_unapplied_configuration(
    properties: &Value,
    resource_type: &str,
) -> Result<(), Refusal> {
    let Some(configuration) = declared(properties, WORK_GROUP_CONFIGURATION) else {
        return Ok(());
    };
    refuse_unapplied_properties(configuration, resource_type, CONFIGURATION_PROPERTIES)?;
    if let Some(result) = declared(configuration, "ResultConfiguration") {
        refuse_unapplied_properties(result, resource_type, RESULT_CONFIGURATION_PROPERTIES)?;
    }
    Ok(())
}

/// The errors Amazon Athena's own prepared-statement calls declare, which is what an answer of
/// THAT service's names: the bad request, the resource it does not hold and the platform issue
/// (`smithy_query(query="operation",operation="CreatePreparedStatement")` and the same for
/// `UpdatePreparedStatement` and `DeletePreparedStatement`).
///
/// A refusal carrying one of these codes came back from the call
/// ([`call_athena`]); a refusal carrying any OTHER code is one this provider raised ITSELF
/// before it called that service at all — its own model validation
/// ([`super::model_validation`]), a declared property no call here applies
/// ([`refuse_unapplied_properties`]), a declaration that names no statement
/// ([`statement_address`]) — and keeps its own sentence and its own class, which is the
/// diagnostic those refusals exist to carry.
const PREPARED_STATEMENT_SERVICE_ERRORS: &[&str] = &[
    "InternalServerException",
    "InvalidRequestException",
    "ResourceNotFoundException",
];

/// Whether `code` is one Amazon Athena itself answered a prepared-statement call with
/// ([`PREPARED_STATEMENT_SERVICE_ERRORS`]).
fn refused_by_athena(code: &str) -> bool {
    PREPARED_STATEMENT_SERVICE_ERRORS.contains(&code)
}

/// What the `AWS::Athena::PreparedStatement` provider reports for a call Amazon Athena refused:
/// the plugin's GENERAL-SERVICE exception, whose message names the operation that provider was
/// performing — the type it manages — and carries no part of the service's own sentence.
///
/// That provider maps NONE of Athena's own exceptions, so the resource-provider plugin it is
/// written against re-raises whatever that service answered as this one exception, under the
/// class a service that failed is reported in ([`handler_error_class`]). Recorded: the
/// `ResourceStatusReason` of an `AWS::Athena::PreparedStatement` declared against a workgroup
/// the account does not hold (in the behavioral corpus `simparity-behavioral-aws-v1`, check
/// `athena__cloudformation.deploy-prepared-statement-cloudformation-missing-workgroup-rejected`,
/// whose reason reads `Resource handler returned message: "Error occurred during operation
/// 'AWS::Athena::PreparedStatement'." (RequestToken: …, HandlerErrorCode:
/// GeneralServiceException)`).
///
/// It is the answer for a refusal that CAME from that service and for no other
/// ([`refused_by_athena`]): a refusal the provider raised before it called anything is its own
/// report of the declaration, and reporting it as a service that failed would throw away the
/// member it names.
///
/// Athena's OTHER providers here report that service's own sentence as it came, which the
/// recorded reason of a capacity reservation whose workgroups another live reservation already
/// serves carries — so the wording is stated per TYPE, as every provider's own wording is.
pub(super) fn handler_message(kind: Kind, code: &str, message: &str) -> String {
    if kind == Kind::PreparedStatement && refused_by_athena(code) {
        return format!("Error occurred during operation '{ATHENA_PREPARED_STATEMENT}'.");
    }
    message.to_string()
}

/// Which `HandlerErrorCode` class one of these providers puts a refusal in: the class a
/// SERVICE that failed is reported under for a prepared statement whose refusal AMAZON ATHENA
/// answered, that provider mapping none of its exceptions ([`handler_message`]), and the class
/// the error code itself falls in for every other refusal and every other type here — a refusal
/// this provider raised itself included, since no call of that service answered it.
pub(super) fn handler_error_class(
    kind: Kind,
    code: &str,
    classified: &'static str,
) -> &'static str {
    if kind == Kind::PreparedStatement && refused_by_athena(code) {
        return super::HANDLER_ERROR_SERVICE_FAILED;
    }
    classified
}

/// Where one Amazon Athena operation's input members go on that service's `restJson1` wire:
/// the HTTP method it is bound to, the URI template with one `{Member}` placeholder per
/// `@httpLabel` member, and the members it binds to the query string.
///
/// Athena's model binds every operation to a method and a URI rather than to an `X-Amz-Target`
/// header, so the arms above — which name an operation and the members its input carries — need
/// that binding to reach it. The query-parameter name of each member listed here IS its member
/// name in that model.
struct AthenaRoute {
    /// The HTTP method the model binds the operation to.
    method: &'static str,
    /// The URI template the model binds the operation to.
    uri: &'static str,
    /// The members the model binds to the query string.
    query: &'static [&'static str],
}

/// The route Amazon Athena's model binds `operation` to, for the operations the arms above
/// call, or `None` for an operation this module does not call.
///
/// Read from that service's own operation contract, which is rendered from its model
/// (`services/service-com-amazonaws-athena-amazonathena/OPERATIONS.md`: each operation's
/// `Route:` line, and its `Input:` line for which members are `@httpLabel` or `@httpQuery`).
fn athena_route(operation: &str) -> Option<AthenaRoute> {
    let route = |method, uri, query: &'static [&'static str]| {
        Some(AthenaRoute {
            method,
            uri,
            query,
        })
    };
    match operation {
        "CreateWorkGroup" => route("POST", "/workgroups", &[]),
        "UpdateWorkGroup" => route("PATCH", "/workgroups/{WorkGroup}", &[]),
        "DeleteWorkGroup" => {
            route("DELETE", "/workgroups/{WorkGroup}", &["RecursiveDeleteOption"])
        }
        "CreateDataCatalog" => route("POST", "/data-catalogs", &[]),
        "UpdateDataCatalog" => route("PATCH", "/data-catalogs/{Name}", &[]),
        "DeleteDataCatalog" => route("DELETE", "/data-catalogs/{Name}", &["DeleteCatalogOnly"]),
        "GetDataCatalog" => route("GET", "/data-catalogs/{Name}", &["WorkGroup"]),
        "CreateNamedQuery" => route("POST", "/named-queries", &[]),
        "DeleteNamedQuery" => route("DELETE", "/named-queries/{NamedQueryId}", &[]),
        "CreateCapacityReservation" => route("POST", "/capacity-reservations", &[]),
        "UpdateCapacityReservation" => route("PATCH", "/capacity-reservations/{Name}", &[]),
        "CancelCapacityReservation" => {
            route("POST", "/capacity-reservations/{Name}/cancel", &[])
        }
        "DeleteCapacityReservation" => route("DELETE", "/capacity-reservations/{Name}", &[]),
        "ListCapacityReservations" => {
            route("GET", "/capacity-reservations", &["NextToken", "MaxResults"])
        }
        "PutCapacityAssignmentConfiguration" => route(
            "PUT",
            "/capacity-reservations/{CapacityReservationName}/assignment-configuration",
            &[],
        ),
        "CreatePreparedStatement" => {
            route("POST", "/workgroups/{WorkGroup}/prepared-statements", &[])
        }
        "UpdatePreparedStatement" => route(
            "PATCH",
            "/workgroups/{WorkGroup}/prepared-statements/{StatementName}",
            &[],
        ),
        "DeletePreparedStatement" => route(
            "DELETE",
            "/workgroups/{WorkGroup}/prepared-statements/{StatementName}",
            &[],
        ),
        _ => None,
    }
}

/// One input member's value as a URI carries it: a string as itself, every other scalar as the
/// JSON text of it (a number, `true`, `false`), which is what that wire carries for a numeric
/// or boolean member.
fn athena_uri_value(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// Call one Amazon Athena operation on the `restJson1` wire its model declares.
///
/// The arms above name an operation and the members its input carries, exactly as that model
/// names them; this writes those members where the binding puts them — a `@httpLabel` member
/// into its path segment, a `@httpQuery` member into the query string, and the rest into the
/// JSON body, with no body at all for an operation whose whole input is in the URI.
async fn call_athena(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    operation: &str,
    request: &Value,
) -> Result<Value, Refusal> {
    // The call is made under the stack's service role, so what that role is DENIED is not made
    // at all — the same rule every other wire's caller applies, keyed on the operation this
    // caller names ([`super::service_role::refusal`]).
    if let Some(denied) = denied_by_the_service_role(ATHENA_SIGNING_NAME, Some(operation)) {
        return Err(denied);
    }
    let Some(route) = athena_route(operation) else {
        return Err(Refusal {
            code: INTERNAL_FAILURE.to_string(),
            message: format!("No route is known for the Amazon Athena operation {operation}."),
        });
    };

    let mut members = match request {
        Value::Object(map) => map.clone(),
        _ => Map::new(),
    };
    let mut path = String::new();
    for segment in route.uri.split('/').skip(1) {
        path.push('/');
        match segment
            .strip_prefix('{')
            .and_then(|rest| rest.strip_suffix('}'))
        {
            None => path.push_str(segment),
            Some(member) => {
                let value = members
                    .remove(member)
                    .as_ref()
                    .map(athena_uri_value)
                    .unwrap_or_default();
                path.push_str(&percent_encoded(&value));
            }
        }
    }
    let mut parameters: Vec<String> = Vec::new();
    for member in route.query {
        if let Some(value) = members.remove(*member) {
            parameters.push(format!(
                "{member}={}",
                percent_encoded(&athena_uri_value(&value))
            ));
        }
    }
    let uri = if parameters.is_empty() {
        path
    } else {
        format!("{path}?{}", parameters.join("&"))
    };
    let body = (!members.is_empty()).then(|| Value::Object(members));

    call_rest_json(
        ctx,
        ATHENA_SIGNING_NAME,
        region,
        route.method,
        &uri,
        body.as_ref(),
    )
    .await
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;

    /// A resource record of one of these types, as the naming rules leave one.
    fn record(resource_type: &str, name: &str, properties: Value) -> StoredResource {
        StoredResource {
            logical_id: "Declared".to_string(),
            resource_type: resource_type.to_string(),
            physical_resource_id: name.to_string(),
            attributes: BTreeMap::new(),
            metadata: None,
            properties,
            materialised: false,
            deletion_policy: None,
            update_replace_policy: None,
        }
    }

    /// RULE: every member these arms send is a published property of the type they send it for,
    /// so a declaration is carried out in the owning service's own vocabulary and nothing is
    /// invented for it.
    #[test]
    fn every_sent_member_is_a_published_property() {
        let rows: &[(&str, &[&str], &[&str])] = &[
            (
                ATHENA_WORK_GROUP,
                WORK_GROUP_CREATE_MEMBERS,
                WORK_GROUP_PROPERTIES,
            ),
            (
                ATHENA_DATA_CATALOG,
                DATA_CATALOG_CREATE_MEMBERS,
                DATA_CATALOG_PROPERTIES,
            ),
            (
                ATHENA_NAMED_QUERY,
                NAMED_QUERY_CREATE_MEMBERS,
                NAMED_QUERY_PROPERTIES,
            ),
            (
                ATHENA_CAPACITY_RESERVATION,
                CAPACITY_RESERVATION_CREATE_MEMBERS,
                CAPACITY_RESERVATION_PROPERTIES,
            ),
            (
                ATHENA_PREPARED_STATEMENT,
                PREPARED_STATEMENT_WRITE_MEMBERS,
                PREPARED_STATEMENT_PROPERTIES,
            ),
        ];
        for (resource_type, sent, published) in rows {
            for member in *sent {
                assert!(
                    published.contains(member),
                    "case {resource_type:?}: expected the sent member {member:?} to be a \
                     published property, got {published:?}"
                );
            }
        }
        for (member, _) in CONFIGURATION_REMOVE_FLAGS {
            assert!(
                CONFIGURATION_PROPERTIES.contains(member),
                "case \"a configuration remove flag\": expected {member:?} to be a published \
                 configuration member, got {CONFIGURATION_PROPERTIES:?}"
            );
        }
        for (member, _) in RESULT_REMOVE_FLAGS {
            assert!(
                RESULT_CONFIGURATION_PROPERTIES.contains(member),
                "case \"a result-configuration remove flag\": expected {member:?} to be a \
                 published member, got {RESULT_CONFIGURATION_PROPERTIES:?}"
            );
        }
    }

    /// The five types this module owns are the five it answers for, and nothing else is.
    #[test]
    fn the_kind_is_resolved_from_the_type_name() {
        let rows: &[(&str, Option<Kind>)] = &[
            (ATHENA_WORK_GROUP, Some(Kind::WorkGroup)),
            (ATHENA_DATA_CATALOG, Some(Kind::DataCatalog)),
            (ATHENA_NAMED_QUERY, Some(Kind::NamedQuery)),
            (
                ATHENA_CAPACITY_RESERVATION,
                Some(Kind::CapacityReservation),
            ),
            (ATHENA_PREPARED_STATEMENT, Some(Kind::PreparedStatement)),
            ("AWS::Athena::CapacityReservationSomethingElse", None),
            ("AWS::Athena::NamedQuerySomethingElse", None),
            ("AWS::Athena::PreparedStatementSomethingElse", None),
            ("AWS::Athena::WorkGroupSomethingElse", None),
        ];
        for (resource_type, expected) in rows {
            let actual = kind_of(resource_type);
            assert_eq!(
                actual, *expected,
                "case {resource_type:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }

    /// The declared properties reach `CreateWorkGroup` under that call's own member names, with
    /// a quoted flag carried as the boolean Athena models and a quoted limit as the number — and
    /// the configuration travels as the `Configuration` structure, member for member.
    #[test]
    fn the_workgroup_declaration_is_carried_under_the_api_member_names() {
        let declared = serde_json::json!({
            "Name": "declared-name",
            "Description": "the analytics workgroup",
            "State": "DISABLED",
            "RecursiveDeleteOption": true,
            "WorkGroupConfiguration": {
                "EnforceWorkGroupConfiguration": "true",
                "PublishCloudWatchMetricsEnabled": false,
                "BytesScannedCutoffPerQuery": "10000000",
                "ResultConfiguration": {"OutputLocation": "s3://results/out/"},
            },
        });
        let mut request = declared_members(&declared, WORK_GROUP_CREATE_MEMBERS);
        request.insert(NAME_MEMBER.to_string(), Value::String("wg-1".to_string()));
        request.insert(
            CONFIGURATION_MEMBER.to_string(),
            modelled(
                CONFIGURATION_MEMBER,
                declared.get(WORK_GROUP_CONFIGURATION).expect("declared"),
            ),
        );
        let actual = Value::Object(request);
        let expected = serde_json::json!({
            "Name": "wg-1",
            "Description": "the analytics workgroup",
            "Configuration": {
                "EnforceWorkGroupConfiguration": true,
                "PublishCloudWatchMetricsEnabled": false,
                "BytesScannedCutoffPerQuery": 10_000_000,
                "ResultConfiguration": {"OutputLocation": "s3://results/out/"},
            },
        });
        assert_eq!(
            actual, expected,
            "case \"a full workgroup declaration\": expected {expected}, got {actual}"
        );
    }

    /// A changed configuration reaches `UpdateWorkGroup` as `ConfigurationUpdates`, with the
    /// result configuration under that call's own `ResultConfigurationUpdates` name and a
    /// `Remove…` flag for each member the declaration dropped that publishes one.
    #[test]
    fn a_changed_configuration_is_carried_as_the_updates_the_call_takes() {
        let before = serde_json::json!({
            "EnforceWorkGroupConfiguration": true,
            "BytesScannedCutoffPerQuery": 20_000_000,
            "ResultConfiguration": {
                "OutputLocation": "s3://results/old/",
                "ExpectedBucketOwner": "000000000000",
            },
        });
        let now = serde_json::json!({
            "EnforceWorkGroupConfiguration": false,
            "ResultConfiguration": {"OutputLocation": "s3://results/new/"},
        });
        let actual = Value::Object(
            configuration_updates(Some(&before), Some(&now))
                .expect("every dropped member publishes a remove flag"),
        );
        let expected = serde_json::json!({
            "EnforceWorkGroupConfiguration": false,
            "RemoveBytesScannedCutoffPerQuery": true,
            "ResultConfigurationUpdates": {
                "OutputLocation": "s3://results/new/",
                "RemoveExpectedBucketOwner": true,
            },
        });
        assert_eq!(
            actual, expected,
            "case \"a configuration with a dropped limit and a dropped bucket owner\": expected \
             {expected}, got {actual}"
        );
    }

    /// A dropped configuration member the update publishes no clearing member for is a change
    /// with no in-place path, which is reported rather than applied as a success that left the
    /// old value in force.
    #[test]
    fn a_dropped_member_with_no_remove_flag_has_no_in_place_path() {
        let before = serde_json::json!({"EnforceWorkGroupConfiguration": true});
        let now = serde_json::json!({});
        assert!(
            configuration_updates(Some(&before), Some(&now)).is_none(),
            "case \"a dropped enforcement switch\": expected no in-place update, got one"
        );
    }

    /// A property no call here applies is refused, naming it, at the top level and inside the
    /// declared configuration alike; every property the type publishes is accepted.
    #[test]
    fn an_unapplied_property_is_refused() {
        let full = serde_json::json!({
            "Name": "wg",
            "Description": "d",
            "State": "ENABLED",
            "RecursiveDeleteOption": false,
            "Tags": [],
            "WorkGroupConfiguration": {
                "AdditionalConfiguration": "{}",
                "BytesScannedCutoffPerQuery": 10_000_000,
                "CustomerContentEncryptionConfiguration": {},
                "EnforceWorkGroupConfiguration": true,
                "EngineVersion": {"SelectedEngineVersion": "AUTO"},
                "ExecutionRole": "arn:aws:iam::000000000000:role/spark",
                "PublishCloudWatchMetricsEnabled": true,
                "RequesterPaysEnabled": false,
                "ResultConfiguration": {
                    "AclConfiguration": {},
                    "EncryptionConfiguration": {},
                    "ExpectedBucketOwner": "000000000000",
                    "OutputLocation": "s3://results/out/",
                },
            },
        });
        assert!(
            refuse_unapplied_properties(&full, ATHENA_WORK_GROUP, WORK_GROUP_PROPERTIES).is_ok()
                && refuse_unapplied_configuration(&full, ATHENA_WORK_GROUP).is_ok(),
            "case \"every published property\": expected it to be applied, got a refusal"
        );
        let rows: &[(&str, Value, &str)] = &[
            (
                "a property no call carries",
                serde_json::json!({"Name": "wg", "Unheard": 1}),
                "Unheard",
            ),
            (
                "a configuration member no call carries",
                serde_json::json!({"WorkGroupConfiguration": {"Unheard": 1}}),
                "Unheard",
            ),
            (
                "a result-configuration member no call carries",
                serde_json::json!({
                    "WorkGroupConfiguration": {"ResultConfiguration": {"Unheard": 1}}
                }),
                "Unheard",
            ),
        ];
        for (case, properties, named) in rows {
            let refusal = refuse_unapplied_properties(
                properties,
                ATHENA_WORK_GROUP,
                WORK_GROUP_PROPERTIES,
            )
            .and_then(|()| refuse_unapplied_configuration(properties, ATHENA_WORK_GROUP))
            .expect_err(&format!("case {case:?}: expected a refusal"));
            assert!(
                refusal.message.contains(named),
                "case {case:?}: expected the refusal to name {named:?}, got {:?}",
                refusal.message
            );
        }
    }

    /// A data catalog declaring no `Type` describes no catalog that could be created, and is
    /// refused here naming that property rather than sent as a request the owning service would
    /// reject.
    #[test]
    fn a_catalog_declaring_no_type_is_refused() {
        let silent = record(ATHENA_DATA_CATALOG, "catalog", serde_json::json!({}));
        let refusal = required_catalog_type(&silent, &silent.properties)
            .expect_err("case \"a catalog declaring no Type\": expected a refusal");
        assert!(
            refusal.message.contains(CATALOG_TYPE),
            "case \"a catalog declaring no Type\": expected the refusal to name it, got {:?}",
            refusal.message
        );
        let stated = record(
            ATHENA_DATA_CATALOG,
            "catalog",
            serde_json::json!({"Type": "GLUE"}),
        );
        assert_eq!(
            required_catalog_type(&stated, &stated.properties).ok(),
            Some("GLUE".to_string()),
            "case \"a catalog declaring GLUE\": expected that type to be carried"
        );
    }

    /// The tag list carries the declaration's own tags and the ones CloudFormation propagates,
    /// and never a key in the reserved namespace, which no public Athena call writes.
    #[test]
    fn the_tag_list_leaves_the_reserved_namespace_alone() {
        let declared = serde_json::json!({"Tags": [{"Key": "Owner", "Value": "analytics"}]});
        let propagated = vec![
            ("Stack".to_string(), "athena-suite".to_string()),
            (
                "aws:cloudformation:logical-id".to_string(),
                "WorkGroup".to_string(),
            ),
        ];
        let mut request = Map::new();
        insert_tags(&mut request, &declared, &propagated);
        let expected = serde_json::json!([
            {"Key": "Owner", "Value": "analytics"},
            {"Key": "Stack", "Value": "athena-suite"},
        ]);
        assert_eq!(
            request.get(TAGS_PROPERTY),
            Some(&expected),
            "case \"a declaration beside the propagated tags\": expected {expected}, got \
             {request:?}"
        );
    }

    /// A named query's declaration reaches `CreateNamedQuery` under that call's own member
    /// names, every published property included and nothing else added: the id the query is
    /// known by is the one Athena answers with, so the request carries no identifier at all.
    /// A property the type does not publish is refused rather than dropped.
    #[test]
    fn the_named_query_declaration_is_carried_under_the_api_member_names() {
        let rows: &[(&str, Value, Value)] = &[
            (
                "every published property",
                serde_json::json!({
                    "Name": "answer",
                    "Database": "default",
                    "Description": "the one row",
                    "QueryString": "SELECT 1 AS answer",
                    "WorkGroup": "analytics",
                }),
                serde_json::json!({
                    "Name": "answer",
                    "Database": "default",
                    "Description": "the one row",
                    "QueryString": "SELECT 1 AS answer",
                    "WorkGroup": "analytics",
                }),
            ),
            (
                "only the properties a minimal declaration states",
                serde_json::json!({"Name": "answer", "Database": "db", "QueryString": "SELECT 2"}),
                serde_json::json!({"Name": "answer", "Database": "db", "QueryString": "SELECT 2"}),
            ),
        ];
        for (case, declared, expected) in rows {
            let actual = Value::Object(declared_members(declared, NAMED_QUERY_CREATE_MEMBERS));
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected {expected}, got {actual}"
            );
        }
        let unapplied = serde_json::json!({"Name": "answer", "Retention": "forever"});
        let refusal =
            refuse_unapplied_properties(&unapplied, ATHENA_NAMED_QUERY, NAMED_QUERY_PROPERTIES)
                .expect_err("case \"a property the type does not publish\": expected a refusal");
        assert!(
            refusal.message.contains("Retention"),
            "case \"a property the type does not publish\": expected the refusal to name it, \
             got {:?}",
            refusal.message
        );
    }

    /// One row of [`a_prepared_statement_is_addressed_by_its_pair`]: the case, the identity the
    /// record carries, the properties it was declared with, and the pair the address is read as
    /// — `None` where the record names no statement at all.
    type AddressRow = (
        &'static str,
        &'static str,
        Value,
        Option<(&'static str, &'static str)>,
    );

    /// A prepared statement is addressed by the PAIR its composite identity carries, whichever
    /// half of it a name happens to look like; a record whose identity is not a pair falls back
    /// to the declaration, and one that states neither half names no statement and is refused
    /// naming the half that is missing.
    #[test]
    fn a_prepared_statement_is_addressed_by_its_pair() {
        let rows: Vec<AddressRow> = vec![
            (
                "the identity the composition left",
                "daily_rollup|analytics",
                serde_json::json!({
                    "StatementName": "daily_rollup",
                    "WorkGroup": "analytics",
                    "QueryStatement": "SELECT * FROM orders WHERE day = ?",
                }),
                Some(("daily_rollup", "analytics")),
            ),
            (
                "a name carrying the characters its own rule admits",
                "a_b@c:d|wg.1-2_3",
                serde_json::json!({}),
                Some(("a_b@c:d", "wg.1-2_3")),
            ),
            (
                "an identity that is no pair, read off the declaration",
                "statement",
                serde_json::json!({"StatementName": "statement", "WorkGroup": "primary"}),
                Some(("statement", "primary")),
            ),
            (
                "a declaration stating no workgroup",
                "statement",
                serde_json::json!({"StatementName": "statement"}),
                None,
            ),
            (
                "a declaration stating no statement name",
                "generated-id",
                serde_json::json!({"WorkGroup": "primary"}),
                None,
            ),
        ];
        for (case, physical_resource_id, properties, expected) in &rows {
            let resource = record(
                ATHENA_PREPARED_STATEMENT,
                physical_resource_id,
                properties.clone(),
            );
            match (statement_address(&resource), expected) {
                (Ok((name, work_group)), Some((wanted_name, wanted_work_group))) => {
                    assert_eq!(
                        (name.as_str(), work_group.as_str()),
                        (*wanted_name, *wanted_work_group),
                        "case {case:?}: expected the pair ({wanted_name:?}, \
                         {wanted_work_group:?}), got ({name:?}, {work_group:?})"
                    );
                }
                (Err(refusal), None) => {
                    let missing = if properties.get(STATEMENT_NAME_MEMBER).is_none() {
                        STATEMENT_NAME_MEMBER
                    } else {
                        WORK_GROUP_MEMBER
                    };
                    assert!(
                        refusal.message.contains(missing),
                        "case {case:?}: expected the refusal to name {missing:?}, got {:?}",
                        refusal.message
                    );
                }
                (actual, wanted) => panic!(
                    "case {case:?}: expected {wanted:?}, got {actual:?}"
                ),
            }
        }
    }

    /// A prepared statement's declaration reaches `CreatePreparedStatement` under that call's own
    /// member names, the pair that identifies it included and nothing else added. A property the
    /// type does not publish is refused rather than dropped.
    #[test]
    fn the_prepared_statement_declaration_is_carried_under_the_api_member_names() {
        let rows: &[(&str, &str, Value, Value)] = &[
            (
                "every published property",
                "daily_rollup|analytics",
                serde_json::json!({
                    "StatementName": "daily_rollup",
                    "WorkGroup": "analytics",
                    "Description": "the day's rollup",
                    "QueryStatement": "SELECT * FROM orders WHERE day = ?",
                }),
                serde_json::json!({
                    "StatementName": "daily_rollup",
                    "WorkGroup": "analytics",
                    "Description": "the day's rollup",
                    "QueryStatement": "SELECT * FROM orders WHERE day = ?",
                }),
            ),
            (
                "only the properties a minimal declaration states",
                "answer|primary",
                serde_json::json!({
                    "StatementName": "answer",
                    "WorkGroup": "primary",
                    "QueryStatement": "SELECT ?",
                }),
                serde_json::json!({
                    "StatementName": "answer",
                    "WorkGroup": "primary",
                    "QueryStatement": "SELECT ?",
                }),
            ),
        ];
        for (case, physical_resource_id, declared, expected) in rows {
            let resource = record(
                ATHENA_PREPARED_STATEMENT,
                physical_resource_id,
                declared.clone(),
            );
            let mut request = declared_members(declared, PREPARED_STATEMENT_WRITE_MEMBERS);
            let (statement_name, work_group) =
                statement_address(&resource).expect("the identity is the pair");
            request.insert(
                STATEMENT_NAME_MEMBER.to_string(),
                Value::String(statement_name),
            );
            request.insert(WORK_GROUP_MEMBER.to_string(), Value::String(work_group));
            let actual = Value::Object(request);
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected {expected}, got {actual}"
            );
        }
        let unapplied = serde_json::json!({"StatementName": "s", "Parameters": []});
        let refusal = refuse_unapplied_properties(
            &unapplied,
            ATHENA_PREPARED_STATEMENT,
            PREPARED_STATEMENT_PROPERTIES,
        )
        .expect_err("case \"a property the type does not publish\": expected a refusal");
        assert!(
            refusal.message.contains("Parameters"),
            "case \"a property the type does not publish\": expected the refusal to name it, \
             got {:?}",
            refusal.message
        );
    }

    /// RULE: the prepared-statement provider's general-service wording and class are the answer
    /// for a refusal AMAZON ATHENA answered and for no other — a refusal this provider raised
    /// itself keeps its own sentence and its own class, and no other type here is re-worded at
    /// all.
    #[test]
    fn only_a_refusal_athena_answered_is_reported_as_a_general_service_exception() {
        let general = format!("Error occurred during operation '{ATHENA_PREPARED_STATEMENT}'.");
        // (the case, the kind, the code, the sentence the refusal carries, whether the provider
        // re-words it)
        let rows: &[(&str, Kind, &str, &str, bool)] = &[
            (
                "a workgroup Athena does not hold",
                Kind::PreparedStatement,
                "InvalidRequestException",
                "WorkGroup is not found.",
                true,
            ),
            (
                "a statement Athena does not hold",
                Kind::PreparedStatement,
                "ResourceNotFoundException",
                "PreparedStatement s was not found in WorkGroup wg",
                true,
            ),
            (
                "Athena's own platform failure",
                Kind::PreparedStatement,
                "InternalServerException",
                "Athena state is not reachable on this engine",
                true,
            ),
            (
                "this provider's own model validation",
                Kind::PreparedStatement,
                MISSING_PROPERTY,
                "Model validation failed (#: required key [QueryStatement] not found)",
                false,
            ),
            (
                "a declared property no call here applies",
                Kind::PreparedStatement,
                NOT_IMPLEMENTED,
                "this emulator does not apply the Parameters property of \
                 AWS::Athena::PreparedStatement",
                false,
            ),
            (
                "a refusal of another type Athena answered",
                Kind::CapacityReservation,
                "InvalidRequestException",
                "WorkGroups assigned to another reservation",
                false,
            ),
        ];
        for (case, kind, code, message, reworded) in rows {
            let actual = handler_message(*kind, code, message);
            let expected = if *reworded {
                general.clone()
            } else {
                (*message).to_string()
            };
            assert_eq!(
                actual, expected,
                "case {case:?}: expected the reported message {expected:?}, got {actual:?}"
            );
            let class = handler_error_class(
                *kind,
                code,
                crate::state::provisioning::HANDLER_ERROR_INVALID_REQUEST,
            );
            let expected_class = if *reworded {
                crate::state::provisioning::HANDLER_ERROR_SERVICE_FAILED
            } else {
                crate::state::provisioning::HANDLER_ERROR_INVALID_REQUEST
            };
            assert_eq!(
                class, expected_class,
                "case {case:?}: expected the class {expected_class:?}, got {class:?}"
            );
        }
    }
}
