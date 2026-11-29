// SPDX-License-Identifier: CC0-1.0

//! The per-type provisioning arms of the Amazon IVS real-time (stages) control plane: the
//! five `AWS::IVS::*` real-time resources a template declares. One file of [`super`]'s
//! per-type arms and of its catalogue, dispatched to by its `Provisioner::IvsRealTimeResource`
//! variant, which carries which of the five the declaration is ([`Resource`]).
//!
//! Each of them is created by that service's own create call — `CreateEncoderConfiguration`,
//! `ImportPublicKey`, `CreateStage`, `CreateIngestConfiguration`,
//! `CreateStorageConfiguration` — read back by its own `Get…` and removed by its own
//! `Delete…`, over the in-process transport a `restJson1` service is reached on
//! ([`call_rest_json_named`] on the URI each operation's own `@http` binding declares). So a
//! resource a stack creates is the same resource a client's own call would have created, and
//! that service's own read reports it.
//!
//! None of the five identities is a value a naming rule could compute: every one of those
//! creates takes no identifier at all and answers the ARN that service minted — an
//! `EncoderConfigurationArn`, a `PublicKeyArn`, a `StageArn`, an `IngestConfigurationArn`, a
//! `StorageConfigurationArn`, each carrying a resource path and twelve id characters its own
//! pattern fixes — which is why
//! [`super::super::template::identity_is_service_assigned`] names all five: the values the
//! naming rules computed for one are stand-ins until its create has answered. That ARN
//! becomes the resource's physical id, the value the type's `Ref` returns, the `Arn`
//! attribute it publishes and the handle every later call on the resource takes.
//!
//! The read-only values the owning service decides travel the same way, read off its own
//! report of the resource the create just made rather than composed here: a public key's
//! `Fingerprint`, a stage's `ActiveSessionId`, and an ingest configuration's `ParticipantId`,
//! `State` and `StreamKey`.
//!
//! A declared property IS the member of the same name with its initial lower-cased
//! ([`camel_cased`], which does the same to the members nested inside a structured property),
//! and a declared property no arm maps onto the request is REFUSED rather than dropped, so a
//! stack never reports a resource configured with less than its declaration asked for.
//!
//! The tags CloudFormation gives a resource travel beside the declaration's own on the create
//! itself, as the tag MAP every one of those calls takes — which is what makes a stack's tags
//! visible through that service's `ListTagsForResource`.

use super::*;

/// Which of the five real-time resources a declaration is, carried by the one `Provisioner`
/// variant these arms are reached through so the five share one set of arms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Resource {
    /// `AWS::IVS::EncoderConfiguration`.
    EncoderConfiguration,
    /// `AWS::IVS::PublicKey`.
    PublicKey,
    /// `AWS::IVS::Stage`.
    Stage,
    /// `AWS::IVS::IngestConfiguration`.
    IngestConfiguration,
    /// `AWS::IVS::StorageConfiguration`.
    StorageConfiguration,
}

/// The resource-type names of the five, which the registry of recognised types, the
/// return-value catalogue and the primary-identifier table each key an entry by
/// ([`super::super::template`] re-exports them), re-exported here so an arm names the type it
/// serves by the same const.
pub(in crate::state) use super::super::template::{
    IVS_ENCODER_CONFIGURATION, IVS_INGEST_CONFIGURATION, IVS_PUBLIC_KEY, IVS_STAGE,
    IVS_STORAGE_CONFIGURATION,
};

/// That service's signing name, from its model (`sigv4Name: ivs`) — a name it SHARES with the
/// low-latency IVS surface, which is why every call here NAMES the operation it makes: the
/// operation is what tells the claimants of that name apart in the diagnostic a refusal is
/// reported with. The request itself reaches the right claimant through the URI each
/// operation's own `@http` binding declares, which is the real-time model's own path space.
pub(in crate::state) const IVS_SIGNING_NAME: &str = "ivs";

/// The error code that service answers for a resource it does not hold
/// (`ResourceNotFoundException`, the modelled 404 of every read and delete it publishes).
const IVS_RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";

/// The member every read, update and delete of one of these resources addresses it by, which
/// is the ARN that service minted — this resource's physical id.
const ARN_MEMBER: &str = "arn";

/// The `Fn::GetAtt` attribute every one of the five publishes its ARN as.
const ARN_ATTRIBUTE: &str = "Arn";

/// The tag MAP every one of those creates takes its tags as (`Tags`, a `map` of key to
/// value).
const TAGS_MEMBER: &str = "tags";

/// The `Tags` property every one of the five publishes, which is carried onto the call as
/// [`TAGS_MEMBER`] rather than re-cased with the rest.
const TAGS_PROPERTY: &str = "Tags";

/// Every property of each type these arms carry onto the owning API, so a declaration stating
/// one outside the set is REFUSED rather than reported as created without it
/// ([`refuse_unmapped_properties`]).
///
/// Source: each type's own entry in the "AWS resource and property types reference", checked
/// against the create it is passed to (`smithy_query(query="operation",
/// operation="CreateStage")` and the four beside it): every property is the member of the same
/// name with a lower-cased initial, which is what [`camel_cased`] produces, so this is the
/// mapping as well as the admitted set.
fn mapped_properties(resource_kind: Resource) -> &'static [&'static str] {
    match resource_kind {
        Resource::EncoderConfiguration => &["Name", "Video", TAGS_PROPERTY],
        Resource::PublicKey => &["Name", "PublicKeyMaterial", TAGS_PROPERTY],
        Resource::Stage => &[
            "Name",
            "AutoParticipantRecordingConfiguration",
            TAGS_PROPERTY,
        ],
        Resource::IngestConfiguration => &[
            "Name",
            "StageArn",
            "UserId",
            "IngestProtocol",
            "InsecureIngest",
            TAGS_PROPERTY,
        ],
        Resource::StorageConfiguration => &["Name", "S3", TAGS_PROPERTY],
    }
}

/// The read-only values the OWNING service decides for a resource of one kind, as
/// `(attribute, member)` pairs: the attribute the type publishes and the member that
/// service's own report of the resource carries it in.
///
/// Each is that service's own and is never composed here — a stage's active session, a public
/// key's fingerprint and an ingest configuration's participant, state and stream key are all
/// drawn by it — so each reaches the resource off its report of the resource the create just
/// made, EMPTY where that report carries no value for it yet: a stage with no session running
/// has no `activeSessionId`, and what the type publishes for it is what that service answers,
/// which is nothing rather than a value invented here.
fn reported_attributes(resource_kind: Resource) -> &'static [(&'static str, &'static str)] {
    match resource_kind {
        Resource::EncoderConfiguration | Resource::StorageConfiguration => &[],
        Resource::PublicKey => &[("Fingerprint", "fingerprint")],
        Resource::Stage => &[("ActiveSessionId", "activeSessionId")],
        Resource::IngestConfiguration => &[
            ("ParticipantId", "participantId"),
            ("State", "state"),
            ("StreamKey", "streamKey"),
        ],
    }
}

/// The members one read reports under the names the type declares them as, which is what a
/// drift read compares the declaration against. Every one of them is the member of the same
/// name with a lower-cased initial, exactly as the create's are.
fn drift_members(resource_kind: Resource) -> &'static [(&'static str, &'static str)] {
    match resource_kind {
        Resource::EncoderConfiguration => &[("Name", "name")],
        Resource::PublicKey => &[("Name", "name"), ("PublicKeyMaterial", "publicKeyMaterial")],
        Resource::Stage => &[("Name", "name")],
        Resource::IngestConfiguration => &[
            ("Name", "name"),
            ("StageArn", "stageArn"),
            ("UserId", "userId"),
            ("IngestProtocol", "ingestProtocol"),
        ],
        Resource::StorageConfiguration => &[("Name", "name")],
    }
}

/// Create the real-time resource a declaration of one of the five types asks for, so a client
/// that read the stack's outputs finds it in that service's own `Get…` and
/// `ListTagsForResource`.
///
/// Everything the declaration states is resolved by that service exactly as it is for a
/// client's own call: a video bitrate above the maximum its `Video$bitrate` admits, a
/// resolution it does not accept, a public key whose material is not a key, a stage ARN no
/// stage of the account resolves — each is that service's refusal, which fails the resource
/// and rolls the stack back rather than publishing an ARN for a resource nothing holds.
///
/// The identity in force is that service's: the ARN its create minted becomes this resource's
/// physical id — the value the type's `Ref` returns and the handle every later call on the
/// resource takes — and it is published as the `Arn` attribute beside the read-only values
/// that service decided for the resource.
pub(super) async fn create_ivs_realtime_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_kind: Resource,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, mapped_properties(resource_kind))?;
    let properties = resource
        .properties
        .as_object()
        .cloned()
        .unwrap_or_else(Map::new);
    let mut request = Map::new();
    for property in mapped_properties(resource_kind) {
        if *property == TAGS_PROPERTY {
            continue;
        }
        if let Some(value) = properties.get(*property) {
            // The property IS the member with a lower-cased initial, and so is every member
            // nested inside a structured one, which is the one re-casing this file does.
            request.insert(lower_initial(property), camel_cased(value, 0)?);
        }
    }
    // Every create of that service takes a tag MAP of its own, so a resource a stack creates
    // carries the tags CloudFormation gives it beside the ones its declaration asks for — the
    // set a client then reads back with `ListTagsForResource`.
    let tags = tags_as_map(&tags_of(&resource.properties, propagated));
    if !tags.is_empty() {
        request.insert(TAGS_MEMBER.to_string(), Value::Object(tags));
    }

    let create = create_operation(resource_kind);
    let answered = call_ivs_realtime(ctx, region, create, Some(&Value::Object(request))).await?;
    let record = record_member(resource_kind);
    let created = answered.get(record).ok_or_else(|| Refusal {
        // There would be nothing for the stack to publish and no handle a client could call
        // that service with, so this is a failed create rather than a created resource.
        code: "InternalFailure".to_string(),
        message: format!(
            "the Amazon IVS real-time control plane answered {create} without a {record}"
        ),
    })?;
    let arn = reported_text(created, ARN_MEMBER)
        .filter(|arn| !arn.is_empty())
        .ok_or_else(|| Refusal {
            code: "InternalFailure".to_string(),
            message: format!(
                "the Amazon IVS real-time control plane answered a created {record} without an \
                 {ARN_MEMBER}"
            ),
        })?;

    // The values the stack publishes are the ones that service reports for the resource it
    // just created: reading them back is also what establishes that the ARN the stack is about
    // to publish is one that service resolves. A resource it does not report right after it
    // answered the create is a FAILED create rather than a created one — the resource would
    // otherwise keep the ARN the naming rules computed as a stand-in, and the stack would
    // publish an ARN the owning service resolves nothing for.
    let read = read_operation(resource_kind);
    let reported = reported_resource(ctx, region, resource_kind, &arn)
        .await?
        .ok_or_else(|| Refusal {
            code: "InternalFailure".to_string(),
            message: format!(
                "the Amazon IVS real-time control plane answered a created resource that its own \
                 {read} does not report"
            ),
        })?;
    Ok(Created {
        physical_resource_id: Some(arn.clone()),
        attributes: attributes_of(resource_kind, &reported, &arn),
    })
}

/// Apply a changed declaration to the real-time resource the stack created, through the one
/// call of that service that changes a resource of that kind, or `Ok(None)` for a kind it
/// publishes no update for.
///
/// `UpdateStage` takes a stage's `arn` with a new `name` and a new
/// `autoParticipantRecordingConfiguration`, and `UpdateIngestConfiguration` takes a
/// configuration's `arn` with the `stageArn` it is attached to ("only the stage ARN attached
/// to the IngestConfiguration can be updated") — so a declaration restating one of those is
/// applied to the resource rather than replacing it. Every other property of either type, and
/// every property of the other three kinds, is fixed when the resource is made
/// ([`super::super::template::replacement_properties`]).
pub(super) async fn update_ivs_realtime_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_kind: Resource,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Option<Created>, Refusal> {
    let Some((operation, members)) = update_members(resource_kind) else {
        return Ok(None);
    };
    let arn = resource.physical_resource_id.clone();
    let mut request = Map::new();
    request.insert(ARN_MEMBER.to_string(), Value::String(arn.clone()));
    for property in members {
        if let Some(value) = declared.get(*property) {
            request.insert(lower_initial(property), camel_cased(value, 0)?);
        }
    }
    call_ivs_realtime(ctx, region, operation, Some(&Value::Object(request))).await?;
    // What the resource now reports is read off that service's own report of it, so the
    // attributes the stack publishes after a change are the ones a client's own read answers.
    let reported = reported_resource(ctx, region, resource_kind, &arn)
        .await?
        .unwrap_or(Value::Null);
    Ok(Some(Created::attributes(attributes_of(
        resource_kind,
        &reported,
        &arn,
    ))))
}

/// Delete the real-time resource a stack created, by the ARN it was created under — this
/// resource's physical id.
///
/// One that service no longer holds (`ResourceNotFoundException`, judged on the CODE and never
/// on a message that carries the request's own values) is already in the state the delete asks
/// for.
pub(super) async fn delete_ivs_realtime_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_kind: Resource,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    let mut request = Map::new();
    request.insert(
        ARN_MEMBER.to_string(),
        Value::String(physical_resource_id.to_string()),
    );
    match call_ivs_realtime(
        ctx,
        region,
        delete_operation(resource_kind),
        Some(&Value::Object(request)),
    )
    .await
    {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == IVS_RESOURCE_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The resource's configuration as that service reports it, for drift detection: its own read
/// of the resource this physical id names, under the properties the type declares those
/// members as. One that service no longer holds was deleted, which is what `None` reports.
///
/// A property the read does not report is not evidence of anything ([`super::drift`]), which
/// is why only the members each read really answers are mapped.
pub(super) async fn describe_ivs_realtime_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_kind: Resource,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    Ok(
        reported_resource(ctx, region, resource_kind, physical_resource_id)
            .await?
            .map(|reported| reported_as_properties(&reported, drift_members(resource_kind))),
    )
}

/// Which of the five a resource type is, or `None` for a type that is none of them — which is
/// what leaves every other type to the answer [`super::provisioner_for`] already gave it.
pub(super) fn ivs_realtime_provisioner_for(resource_type: &str) -> Option<Resource> {
    match resource_type {
        IVS_ENCODER_CONFIGURATION => Some(Resource::EncoderConfiguration),
        IVS_PUBLIC_KEY => Some(Resource::PublicKey),
        IVS_STAGE => Some(Resource::Stage),
        IVS_INGEST_CONFIGURATION => Some(Resource::IngestConfiguration),
        IVS_STORAGE_CONFIGURATION => Some(Resource::StorageConfiguration),
        _ => None,
    }
}

/// The attributes one reported resource gives the stack: the ARN that service minted, plus the
/// read-only values it decided for the resource ([`reported_attributes`]).
///
/// A read-only value that service reports as nothing — or does not report at all, which is the
/// same statement about a value it has not drawn — is published EMPTY rather than left to the
/// stand-in the naming rules computed: what the type publishes is what that service answers
/// for the resource.
fn attributes_of(
    resource_kind: Resource,
    reported: &Value,
    arn: &str,
) -> BTreeMap<String, String> {
    let mut attributes = BTreeMap::new();
    attributes.insert(ARN_ATTRIBUTE.to_string(), arn.to_string());
    for (attribute, member) in reported_attributes(resource_kind) {
        let value = reported
            .get(member)
            .and_then(scalar_text)
            .unwrap_or_default();
        attributes.insert((*attribute).to_string(), value);
    }
    attributes
}

/// That service's own report of ONE resource, by the ARN it minted for it, or `None` where it
/// no longer holds one under that ARN — judged on its own not-found CODE.
async fn reported_resource(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_kind: Resource,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    let mut request = Map::new();
    request.insert(
        ARN_MEMBER.to_string(),
        Value::String(physical_resource_id.to_string()),
    );
    match call_ivs_realtime(
        ctx,
        region,
        read_operation(resource_kind),
        Some(&Value::Object(request)),
    )
    .await
    {
        Ok(answered) => Ok(answered.get(record_member(resource_kind)).cloned()),
        Err(refusal) if refusal.code == IVS_RESOURCE_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// Call one operation of that service on the `restJson1` wire its model declares, on the URI
/// that operation's own `@http` binding states (`POST /<Operation>` for every one of them) and
/// naming the operation so a refusal is reported the way that service's own SDK raises it —
/// which is also what identifies the real-time plane among the surfaces sharing the `ivs`
/// signing name.
async fn call_ivs_realtime(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    operation: &str,
    request: Option<&Value>,
) -> Result<Value, Refusal> {
    call_rest_json_named(
        ctx,
        IVS_SIGNING_NAME,
        region,
        operation,
        "POST",
        &format!("/{operation}"),
        request,
    )
    .await
}

/// The call that creates a resource of one kind. A public key is IMPORTED rather than created
/// — that service mints no key material, it records the material the declaration supplies —
/// which is why this is per kind rather than the type's noun with `Create` in front of it.
fn create_operation(resource_kind: Resource) -> &'static str {
    match resource_kind {
        Resource::EncoderConfiguration => "CreateEncoderConfiguration",
        Resource::PublicKey => "ImportPublicKey",
        Resource::Stage => "CreateStage",
        Resource::IngestConfiguration => "CreateIngestConfiguration",
        Resource::StorageConfiguration => "CreateStorageConfiguration",
    }
}

/// The call that reads ONE resource of one kind, which is where the ARN and the read-only
/// values the stack publishes are read from.
fn read_operation(resource_kind: Resource) -> &'static str {
    match resource_kind {
        Resource::EncoderConfiguration => "GetEncoderConfiguration",
        Resource::PublicKey => "GetPublicKey",
        Resource::Stage => "GetStage",
        Resource::IngestConfiguration => "GetIngestConfiguration",
        Resource::StorageConfiguration => "GetStorageConfiguration",
    }
}

/// The call that removes a resource of one kind.
fn delete_operation(resource_kind: Resource) -> &'static str {
    match resource_kind {
        Resource::EncoderConfiguration => "DeleteEncoderConfiguration",
        Resource::PublicKey => "DeletePublicKey",
        Resource::Stage => "DeleteStage",
        Resource::IngestConfiguration => "DeleteIngestConfiguration",
        Resource::StorageConfiguration => "DeleteStorageConfiguration",
    }
}

/// The member every create and every read of one kind answers the resource itself in, which is
/// where the ARN and the read-only values are read off.
fn record_member(resource_kind: Resource) -> &'static str {
    match resource_kind {
        Resource::EncoderConfiguration => "encoderConfiguration",
        Resource::PublicKey => "publicKey",
        Resource::Stage => "stage",
        Resource::IngestConfiguration => "ingestConfiguration",
        Resource::StorageConfiguration => "storageConfiguration",
    }
}

/// The call that changes a resource of one kind and the properties it takes, or `None` for a
/// kind that service publishes no update of at all.
fn update_members(resource_kind: Resource) -> Option<(&'static str, &'static [&'static str])> {
    match resource_kind {
        Resource::Stage => Some((
            "UpdateStage",
            &["Name", "AutoParticipantRecordingConfiguration"],
        )),
        Resource::IngestConfiguration => Some(("UpdateIngestConfiguration", &["StageArn"])),
        Resource::EncoderConfiguration
        | Resource::PublicKey
        | Resource::StorageConfiguration => None,
    }
}
