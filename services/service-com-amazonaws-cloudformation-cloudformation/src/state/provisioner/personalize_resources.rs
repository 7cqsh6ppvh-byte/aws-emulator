// SPDX-License-Identifier: CC0-1.0

//! The per-type provisioning arms of Amazon Personalize's control plane: the DATASET GROUP an
//! `AWS::Personalize::DatasetGroup` declares, the SCHEMA an `AWS::Personalize::Schema`
//! declares, the DATASET of a group an `AWS::Personalize::Dataset` declares and the EVENT
//! TRACKER an `AWS::Personalize::EventTracker` declares. One file of [`super`]'s per-type
//! arms, dispatched to by its `Provisioner`.
//!
//! ## The rule this file carries
//!
//! A stack reports a resource created only where the service that OWNS the type really holds
//! it, and the identifiers it publishes for the resource are the ones that service answered.
//! So a stack that reached `CREATE_COMPLETE` with these resources declared is one whose client
//! finds the group in `ListDatasetGroups`, the schema in `ListSchemas`, the dataset in
//! `ListDatasets` and the tracker in `ListEventTrackers`, resolves each through that service's
//! own `Describe…` by the identifier the stack published, and can go on to create the datasets,
//! the import jobs and the solutions that reference them. A stack that removed them is one
//! whose resources Amazon Personalize no longer holds.
//!
//! Everything a declaration states is therefore judged by Amazon Personalize exactly as it is
//! for a client's own call: a `DatasetType` outside the set it keys a dataset by, an Avro
//! document that is not a dataset schema, a `Domain` it does not publish and a dataset group it
//! holds no record of are all that service's refusals, which fail the RESOURCE and roll the
//! stack back rather than publishing an identifier for something nothing holds.
//!
//! ## What identifies each of them
//!
//! Amazon Personalize addresses every one of these resources by its ARN and by nothing else —
//! `DescribeDatasetGroup`, `DeleteDatasetGroup` and each of their siblings take the matching
//! `…Arn` as their one required member — and each type's `Ref` returns that ARN. The ARN is
//! MINTED by the create, around a path the resource's own place in that service decides (a
//! dataset's is its GROUP's name and its TYPE, neither of them the dataset's own name), so the
//! identifier the naming rules compute for the record is only the stand-in a declaration is
//! resolved against until the create answers:
//! [`identity_is_service_assigned`](super::super::template::identity_is_service_assigned)
//! names all four types, and the ARN each create answered is
//! what the resource publishes and what every later call here addresses it by.
//!
//! The NAME a declaration states — or the `<stack>-<logical id>-<unique id>` name
//! CloudFormation generates for one that states none — is only what the resource is CREATED
//! under, which is why it stays each type's name property ([`declared_name`]).
//!
//! ## What each lifecycle is held open on
//!
//! Nothing beyond the create itself: each of these creates does its resource's own work before
//! it answers, so the FIRST read after it reports the resource in its terminal status, and
//! there is no readiness arm for any of the four. A dataset declared beside the group it
//! belongs to is created after it all the same, because the dataset's declaration names the
//! group through its `DatasetGroupArn` and a deployment creates a resource after the ones it
//! references.
//!
//! There is no UPDATE arm either: that service publishes no call that changes a dataset group,
//! a schema or an event tracker that exists, and the only member of a dataset its own
//! `UpdateDataset` takes is the schema — so a declaration restating a property replaces the
//! resource instead.

use super::*;

/// Amazon Personalize's signing name and `X-Amz-Target` prefix, from its own model
/// (`sigv4Name: personalize`, service shape `AmazonPersonalize`, protocol `awsJson1_1`) — the
/// wire these calls are written on, as that service's own suites drive it.
const PERSONALIZE_SIGNING_NAME: &str = "personalize";
const PERSONALIZE_TARGET_PREFIX: &str = "AmazonPersonalize";

/// The four resource types these arms provision. Visible to the rest of this service's state
/// because the catalogue of declarable types, the naming rules and the identity catalogue each
/// key an entry by one of them.
pub(in crate::state) const PERSONALIZE_DATASET_GROUP: &str = "AWS::Personalize::DatasetGroup";
pub(in crate::state) const PERSONALIZE_SCHEMA: &str = "AWS::Personalize::Schema";
pub(in crate::state) const PERSONALIZE_DATASET: &str = "AWS::Personalize::Dataset";
pub(in crate::state) const PERSONALIZE_EVENT_TRACKER: &str = "AWS::Personalize::EventTracker";

/// WHICH of the four resources an arm is acting on, carried by the dispatch variant so one set
/// of arms serves every `AWS::Personalize::*` type this emulator provisions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::state) enum Entity {
    /// `AWS::Personalize::DatasetGroup`: the container every other Personalize resource of a
    /// stack belongs to.
    DatasetGroup,
    /// `AWS::Personalize::Schema`: the Avro schema a dataset's records are read against.
    Schema,
    /// `AWS::Personalize::Dataset`: one typed dataset of such a group, read against such a
    /// schema.
    Dataset,
    /// `AWS::Personalize::EventTracker`: the tracker a client puts incremental events to such
    /// a group through.
    EventTracker,
}

/// The entity an `AWS::Personalize::*` type declares, or `None` for a type of that namespace
/// this emulator leaves declared-only.
pub(in crate::state) fn personalize_provisioner_for(resource_type: &str) -> Option<Entity> {
    match resource_type {
        PERSONALIZE_DATASET_GROUP => Some(Entity::DatasetGroup),
        PERSONALIZE_SCHEMA => Some(Entity::Schema),
        PERSONALIZE_DATASET => Some(Entity::Dataset),
        PERSONALIZE_EVENT_TRACKER => Some(Entity::EventTracker),
        _ => None,
    }
}

/// The member every one of these creates takes the resource's name as, spelled identically on
/// all four.
const NAME_MEMBER: &str = "name";

/// The member each create and each taggable call takes a tag SET as, and the two members one
/// `Tag` of that service's own model carries (`Tag$tagKey`, `Tag$tagValue`) — neither the
/// upper-cased nor the lower-cased spelling the majority of services use.
const TAGS_MEMBER: &str = "tags";
const PERSONALIZE_TAG: (&str, &str) = ("tagKey", "tagValue");

/// The property each of these types publishes its tag set as, where it publishes one.
const TAGS_PROPERTY: &str = "Tags";

/// The error code Amazon Personalize answers for a resource it does not hold
/// (`ResourceNotFoundException`, the modelled 404 of every read and every delete here).
/// Judged on the CODE and never on a message, which carries the request's own ARN.
const PERSONALIZE_RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// The attribute an EVENT TRACKER publishes the tracking id that service minted for it under:
/// "the response includes a tracking ID, which you pass as a parameter when you use the
/// PutEvents operation", and no naming rule could compute it.
const TRACKING_ID_ATTRIBUTE: &str = "TrackingId";
/// The member `CreateEventTracker` answers that id in.
const TRACKING_ID_MEMBER: &str = "trackingId";

impl Entity {
    /// The resource type this entity is declared as, which is what the ARN attributes a
    /// created resource publishes are keyed by ([`template::arn_attributes`]).
    fn resource_type(self) -> &'static str {
        match self {
            Self::DatasetGroup => PERSONALIZE_DATASET_GROUP,
            Self::Schema => PERSONALIZE_SCHEMA,
            Self::Dataset => PERSONALIZE_DATASET,
            Self::EventTracker => PERSONALIZE_EVENT_TRACKER,
        }
    }

    /// The operation that CREATES this entity, as Amazon Personalize's own model names it.
    fn create_operation(self) -> &'static str {
        match self {
            Self::DatasetGroup => "CreateDatasetGroup",
            Self::Schema => "CreateSchema",
            Self::Dataset => "CreateDataset",
            Self::EventTracker => "CreateEventTracker",
        }
    }

    /// The operation that READS one of these entities back, which is what drift detection
    /// compares a declaration against and what a delete's own refusal is read beside.
    fn describe_operation(self) -> &'static str {
        match self {
            Self::DatasetGroup => "DescribeDatasetGroup",
            Self::Schema => "DescribeSchema",
            Self::Dataset => "DescribeDataset",
            Self::EventTracker => "DescribeEventTracker",
        }
    }

    /// The operation that REMOVES this entity.
    fn delete_operation(self) -> &'static str {
        match self {
            Self::DatasetGroup => "DeleteDatasetGroup",
            Self::Schema => "DeleteSchema",
            Self::Dataset => "DeleteDataset",
            Self::EventTracker => "DeleteEventTracker",
        }
    }

    /// The member every call ADDRESSING this entity takes its ARN as, which is also the member
    /// its create answers that ARN in — the one handle Amazon Personalize publishes for it.
    fn arn_member(self) -> &'static str {
        match self {
            Self::DatasetGroup => "datasetGroupArn",
            Self::Schema => "schemaArn",
            Self::Dataset => "datasetArn",
            Self::EventTracker => "eventTrackerArn",
        }
    }

    /// The member a read of this entity reports the entity itself under.
    fn reported_member(self) -> &'static str {
        match self {
            Self::DatasetGroup => "datasetGroup",
            Self::Schema => "schema",
            Self::Dataset => "dataset",
            Self::EventTracker => "eventTracker",
        }
    }

    /// Every property the type publishes, which is what a declaration may state: a property no
    /// arm here maps onto that service's own request is refused rather than dropped silently,
    /// so a resource the stack reports created is never one configured with less than its
    /// declaration asked for ([`refuse_unmapped_properties`]).
    ///
    /// Source: the AWS CloudFormation resource reference for each type against
    /// `smithy_query(query="operation",operation="CreateDatasetGroup,CreateSchema,\
    /// CreateDataset,CreateEventTracker",
    /// model_path="services/service-com-amazonaws-personalize-amazonpersonalize/smithy-model/\
    /// com-amazonaws-personalize-amazonpersonalize.json")` — each type's properties are that
    /// create's own members with their initials upper-cased.
    ///
    /// A dataset's own `DatasetImportJob` is NOT among them: that property asks for a SECOND
    /// resource of that service — the import job its own `CreateDatasetImportJob` runs — which
    /// this arm does not make, so a declaration stating it is refused rather than dropped,
    /// leaving the stack `CREATE_FAILED` instead of reporting a dataset the import never
    /// reached.
    fn properties(self) -> &'static [&'static str] {
        match self {
            Self::DatasetGroup => &["Name", "Domain", "KmsKeyArn", "RoleArn", TAGS_PROPERTY],
            Self::Schema => &["Name", "Schema", "Domain"],
            Self::Dataset => &[
                "Name",
                "DatasetType",
                "DatasetGroupArn",
                "SchemaArn",
                TAGS_PROPERTY,
            ],
            Self::EventTracker => &["Name", "DatasetGroupArn", TAGS_PROPERTY],
        }
    }

    /// Those of the type's properties that are members of its own create under the SAME name
    /// with a lower-cased initial, as `(property, member)` pairs. The NAME is not among them
    /// (it is the one value CloudFormation decides, [`declared_name`]), nor are the `Tags`
    /// (which travel beside the ones CloudFormation propagates) or a dataset's declared import
    /// (which is a call of its own).
    fn create_members(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::DatasetGroup => &[
                ("Domain", "domain"),
                ("KmsKeyArn", "kmsKeyArn"),
                ("RoleArn", "roleArn"),
            ],
            Self::Schema => &[("Schema", "schema"), ("Domain", "domain")],
            Self::Dataset => &[
                ("DatasetType", "datasetType"),
                ("DatasetGroupArn", "datasetGroupArn"),
                ("SchemaArn", "schemaArn"),
            ],
            Self::EventTracker => &[("DatasetGroupArn", "datasetGroupArn")],
        }
    }

    /// Whether this type's own create takes a tag set, so the tags CloudFormation gives the
    /// resource reach Amazon Personalize on the create itself. `CreateSchema` takes none — a
    /// schema is not a taggable resource of that service — so nothing is sent for one.
    fn takes_tags(self) -> bool {
        !matches!(self, Self::Schema)
    }

    /// The members Amazon Personalize reports this entity's configuration in, under the
    /// property names the type declares, for drift detection — so a declared property is
    /// compared against the member of the same name that service answers with.
    ///
    /// The instants, the status and the account id are not among them: they are values that
    /// service keeps rather than members of the declaration, and a property the read reports
    /// nothing for is not evidence of anything ([`drift`]). `Tags` are left out for the reason
    /// every other arm here leaves them out: the tags a resource carries change independently
    /// of its declaration.
    fn reported_properties(self) -> &'static [(&'static str, &'static str)] {
        match self {
            Self::DatasetGroup => &[
                ("Name", "name"),
                ("Domain", "domain"),
                ("KmsKeyArn", "kmsKeyArn"),
                ("RoleArn", "roleArn"),
            ],
            Self::Schema => &[("Name", "name"), ("Schema", "schema"), ("Domain", "domain")],
            Self::Dataset => &[
                ("Name", "name"),
                ("DatasetType", "datasetType"),
                ("DatasetGroupArn", "datasetGroupArn"),
                ("SchemaArn", "schemaArn"),
            ],
            Self::EventTracker => &[("Name", "name"), ("DatasetGroupArn", "datasetGroupArn")],
        }
    }
}

/// Create the dataset group, schema, dataset or event tracker the declaration states, in
/// Amazon Personalize itself — so a client that deployed the stack reads the resource back
/// through that service's own `List…` and `Describe…` under the identifier the stack
/// published, rather than holding an ARN nothing resolves.
///
/// The declaration IS the request ([`Entity::create_members`]): each property is the member
/// that create takes it as, with the NAME the one value CloudFormation decides and the tags
/// CloudFormation gives the resource travelling beside the declaration's own as the `[{tagKey,
/// tagValue}]` list that service's `Tag` shape spells.
///
/// What the resource publishes is the ARN that service MINTED: it is built around the
/// resource's place in Amazon Personalize rather than around the name alone, it is the one
/// handle every later call takes and what this type's `Ref` returns, so it replaces the
/// stand-in the naming rules computed. An event tracker publishes the tracking id that create
/// answered beside it, which nothing else could compute.
pub(super) async fn create_personalize_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Entity,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, kind.properties())?;
    let mut request = Map::new();
    request.insert(
        NAME_MEMBER.to_string(),
        Value::String(declared_name(resource)),
    );
    if let Some(declared) = resource.properties.as_object() {
        copy_members(declared, kind.create_members(), &mut request);
    }
    if kind.takes_tags() {
        let tags = tags_of(&resource.properties, propagated);
        if !tags.is_empty() {
            request.insert(
                TAGS_MEMBER.to_string(),
                tags_as_list(&tags, PERSONALIZE_TAG),
            );
        }
    }
    let answered = call_personalize(
        ctx,
        region,
        kind.create_operation(),
        &Value::Object(request),
    )
    .await?;
    let Some(arn) = reported_text(&answered, kind.arn_member()) else {
        // The create answered 2xx without the ARN its output models. Nothing addresses one of
        // these resources by an identity nothing minted, so this is reported as a failure
        // rather than recorded as a resource with an identifier this module invented.
        return Err(Refusal {
            code: UNIDENTIFIED_FAILURE.to_string(),
            message: format!(
                "{} answered no {}",
                kind.create_operation(),
                kind.arn_member()
            ),
        });
    };
    let mut attributes: BTreeMap<String, String> =
        template::arn_attributes(kind.resource_type(), &arn)
            .into_iter()
            .collect();
    if let Some(tracking_id) = reported_text(&answered, TRACKING_ID_MEMBER) {
        attributes.insert(TRACKING_ID_ATTRIBUTE.to_string(), tracking_id);
    }
    Ok(Created {
        physical_resource_id: Some(arn),
        attributes,
    })
}

/// Delete the resource a stack created, addressed by the ARN Amazon Personalize minted for it
/// — the one handle each `Delete…` takes, which is this resource's physical id.
///
/// A resource that service no longer holds (`ResourceNotFoundException`, judged on the CODE)
/// is already in the state the delete asks for, and so is a record carrying NO identity at all:
/// such a resource's create never answered one, and sending the NAME instead would address
/// nothing, every one of these calls taking an ARN alone.
pub(super) async fn delete_personalize_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Entity,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    if physical_resource_id.is_empty() {
        return Ok(());
    }
    let mut request = Map::new();
    request.insert(
        kind.arn_member().to_string(),
        Value::String(physical_resource_id.to_string()),
    );
    match call_personalize(
        ctx,
        region,
        kind.delete_operation(),
        &Value::Object(request),
    )
    .await
    {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == PERSONALIZE_RESOURCE_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The resource's configuration as Amazon Personalize reports it, for drift detection, under
/// the property names the type declares ([`Entity::reported_properties`]).
///
/// A resource that read no longer holds (`ResourceNotFoundException`) was deleted, which is
/// what `None` reports — the `DELETED` drift status. A record carrying no identity addresses
/// nothing, so it reports the same.
pub(super) async fn describe_personalize_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: Entity,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    if physical_resource_id.is_empty() {
        return Ok(None);
    }
    let mut request = Map::new();
    request.insert(
        kind.arn_member().to_string(),
        Value::String(physical_resource_id.to_string()),
    );
    let answered = match call_personalize(
        ctx,
        region,
        kind.describe_operation(),
        &Value::Object(request),
    )
    .await
    {
        Ok(answered) => answered,
        Err(refusal) if refusal.code == PERSONALIZE_RESOURCE_NOT_FOUND => return Ok(None),
        Err(refusal) => return Err(refusal),
    };
    let Some(reported) = answered.get(kind.reported_member()) else {
        return Ok(None);
    };
    Ok(Some(reported_as_properties(
        reported,
        kind.reported_properties(),
    )))
}

/// Call one Amazon Personalize operation in process, on the awsJson wire that service
/// publishes.
async fn call_personalize(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    operation: &str,
    request: &Value,
) -> Result<Value, Refusal> {
    call_json_rpc(
        ctx,
        PERSONALIZE_SIGNING_NAME,
        region,
        AWS_JSON_1_1,
        &format!("{PERSONALIZE_TARGET_PREFIX}.{operation}"),
        request,
    )
    .await
}
