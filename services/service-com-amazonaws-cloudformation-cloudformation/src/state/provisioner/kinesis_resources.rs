// SPDX-License-Identifier: CC0-1.0

//! The Amazon Kinesis Data Streams resources a stack declares BESIDE its data streams: the
//! delivery CHANNEL an `AWS::Kinesis::Channel` declares, the enhanced-fan-out CONSUMER an
//! `AWS::Kinesis::StreamConsumer` registers and the resource-based POLICY an
//! `AWS::Kinesis::ResourcePolicy` attaches. One file of [`super`]'s per-type arms, dispatched
//! to by its `Provisioner`; the data stream itself lives in [`super::data_and_storage`], whose
//! Kinesis wire ([`call_kinesis`]) these arms ride on.
//!
//! ## What each type is, and what identifies it
//!
//! * A CHANNEL is created by `CreateChannel` under the `ChannelName` the declaration states,
//!   and every later call on one — `DescribeChannel`, `DeleteChannel` — takes the `ChannelARN`
//!   that service minted, whose resource path is `channel/` plus that name. So the ARN is the
//!   handle the resource is addressed by and what this type's `Ref` returns, read off the
//!   create's own answer ([`super::template::identity_is_service_assigned`] names the type).
//!   The create leaves the channel `CREATING` — "Upon receiving the request, Amazon Kinesis
//!   Data Streams returns immediately with the channel in the CREATING state" — so the
//!   resource's creation is held open until that service reports it `ACTIVE`.
//! * A CONSUMER is registered by `RegisterStreamConsumer` with the stream its `StreamARN`
//!   names, under the `ConsumerName` the declaration states, and "Kinesis Data Streams
//!   generates an ARN for it. You need this ARN to be able to call SubscribeToShard" — an ARN
//!   carrying the instant of the registration (`ConsumerARN`'s pattern ends `…/consumer/…:
//!   [0-9]+$`), which no naming rule can compute. That ARN is this type's identity too. A
//!   registered consumer "can't read data while in the CREATING or DELETING states", so its
//!   creation is held open until that service reports it `ACTIVE`.
//! * A RESOURCE POLICY is not a named resource of that service at all: `PutResourcePolicy`
//!   takes the ARN of the stream or consumer the policy is ON and the document itself, and
//!   `GetResourcePolicy` reports it back. The resource IS the attachment, so the ARN it is on
//!   is this type's identity ([`super::template::declared_name_property`] reads it out of the
//!   declaration), the put is its create and its update alike, and `DeleteResourcePolicy`
//!   removes it.
//!
//! (`smithy_query(query="operation",
//! operation="CreateChannel,DescribeChannel,DeleteChannel,RegisterStreamConsumer,\
//! DescribeStreamConsumer,DeregisterStreamConsumer,PutResourcePolicy,GetResourcePolicy,\
//! DeleteResourcePolicy",
//! model_path="services/service-com-amazonaws-kinesis-kinesis-20131202/smithy-model/\
//! com-amazonaws-kinesis-kinesis-20131202.json")`.)

use super::*;

/// The Kinesis operations these arms call, as that service's own model names them.
const CREATE_CHANNEL: &str = "CreateChannel";
const DESCRIBE_CHANNEL: &str = "DescribeChannel";
const DELETE_CHANNEL: &str = "DeleteChannel";
const REGISTER_STREAM_CONSUMER: &str = "RegisterStreamConsumer";
const DESCRIBE_STREAM_CONSUMER: &str = "DescribeStreamConsumer";
const DEREGISTER_STREAM_CONSUMER: &str = "DeregisterStreamConsumer";
const PUT_RESOURCE_POLICY: &str = "PutResourcePolicy";
const GET_RESOURCE_POLICY: &str = "GetResourcePolicy";
const DELETE_RESOURCE_POLICY: &str = "DeleteResourcePolicy";

/// The members those calls carry, each spelled as that service's model spells it.
const CHANNEL_NAME_MEMBER: &str = "ChannelName";
const CHANNEL_ARN_MEMBER: &str = "ChannelARN";
const CHANNEL_DESCRIPTION_MEMBER: &str = "ChannelDescription";
const CHANNEL_STATUS_MEMBER: &str = "ChannelStatus";
const CHANNEL_STATUS_REASON_MEMBER: &str = "ChannelStatusReason";
const CONSUMER_MEMBER: &str = "Consumer";
const CONSUMER_DESCRIPTION_MEMBER: &str = "ConsumerDescription";
const CONSUMER_NAME_MEMBER: &str = "ConsumerName";
const CONSUMER_ARN_MEMBER: &str = "ConsumerARN";
const CONSUMER_STATUS_MEMBER: &str = "ConsumerStatus";
const STREAM_ARN_MEMBER: &str = "StreamARN";
const RESOURCE_ARN_MEMBER: &str = "ResourceARN";
const POLICY_MEMBER: &str = "Policy";

/// The `ChannelStatus` and `ConsumerStatus` a resource is USABLE in: "ACTIVE - The channel is
/// ready to deliver records" (`ChannelDescription$ChannelStatus`), and the status outside
/// `CREATING`/`DELETING` a consumer can read data in (`Consumer$ConsumerStatus`).
const KINESIS_ACTIVE: &str = "ACTIVE";

/// The statuses either resource is still SETTLING in: a create starts in `CREATING` and an
/// accepted reconfiguration runs in `UPDATING`, and in neither has the change the resource waits
/// on landed. `DELETING` is not one — nothing brings a resource being torn down up.
const KINESIS_SETTLING: &[&str] = &["CREATING", "UPDATING"];

/// The `ChannelStatus` of a channel that service could not bring up: "FAILED - See
/// ChannelStatusReason for the failure cause".
const KINESIS_FAILED: &str = "FAILED";

/// The members of `ChannelDescription` this arm reports as the resource's attributes, as
/// `(attribute, member)` pairs — each spelled identically on both sides, the type carrying that
/// service's own member names.
///
/// Only the ARN among them is a value the naming rules can also compute, so it is the one this
/// type PUBLISHES ([`super::template::KINESIS_CHANNEL_ATTRIBUTES`]); the id that service drew,
/// the status it reports and the instant it recorded the channel at are reported off its own
/// answer alone, as a knowledge base's status is.
const CHANNEL_REPORTED_ATTRIBUTES: &[(&str, &str)] = &[
    (CHANNEL_ARN_MEMBER, CHANNEL_ARN_MEMBER),
    ("ChannelCreationTimestamp", "ChannelCreationTimestamp"),
    ("ChannelId", "ChannelId"),
    (CHANNEL_STATUS_MEMBER, CHANNEL_STATUS_MEMBER),
];

/// The same for a registered consumer, off `Consumer`/`ConsumerDescription`.
const CONSUMER_REPORTED_ATTRIBUTES: &[(&str, &str)] = &[
    (CONSUMER_ARN_MEMBER, CONSUMER_ARN_MEMBER),
    ("ConsumerCreationTimestamp", "ConsumerCreationTimestamp"),
    (CONSUMER_NAME_MEMBER, CONSUMER_NAME_MEMBER),
    (CONSUMER_STATUS_MEMBER, CONSUMER_STATUS_MEMBER),
];

/// Every property of `AWS::Kinesis::Channel` this arm carries onto `CreateChannel`, so a
/// declaration stating one outside the set is REFUSED rather than reported as a channel
/// configured differently from its declaration ([`refuse_unmapped_properties`]).
///
/// The channel's NAME is the one value CloudFormation decides, and the property a declaration
/// states it in is whichever of the two the naming convention of this crate reads
/// ([`super::template::name_property_candidates`]), so both spellings are carried — as the
/// channel name, not as a member of their own.
const KINESIS_CHANNEL_PROPERTIES: &[&str] = &[
    "EncryptionConfiguration",
    "LoggingConfiguration",
    "Name",
    CHANNEL_NAME_MEMBER,
    "S3DestinationConfiguration",
    "S3TablesDestinationConfiguration",
    "ServiceExecutionRoleARN",
    "StreamConfigurationList",
    "Tags",
];

/// The `AWS::Kinesis::Channel` properties `CreateChannel` takes under the SAME member name, as
/// `(property, member)` pairs: the role the channel delivers as, the source streams and their
/// record configuration, either destination, the key the delivery is encrypted with and where
/// the channel logs. `Tags` is not here because that call takes a tag MAP while the type
/// publishes a tag LIST, and neither name property is because the name is what CloudFormation
/// decides.
const KINESIS_CHANNEL_CREATE_MEMBERS: &[(&str, &str)] = &[
    ("EncryptionConfiguration", "EncryptionConfiguration"),
    ("LoggingConfiguration", "LoggingConfiguration"),
    ("S3DestinationConfiguration", "S3DestinationConfiguration"),
    (
        "S3TablesDestinationConfiguration",
        "S3TablesDestinationConfiguration",
    ),
    ("ServiceExecutionRoleARN", "ServiceExecutionRoleARN"),
    ("StreamConfigurationList", "StreamConfigurationList"),
];

/// Every property of `AWS::Kinesis::StreamConsumer` this arm carries onto
/// `RegisterStreamConsumer`: the stream the consumer reads, its own name — in either spelling
/// the naming convention reads — and its tags.
const KINESIS_STREAM_CONSUMER_PROPERTIES: &[&str] = &[
    CONSUMER_NAME_MEMBER,
    "Name",
    STREAM_ARN_MEMBER,
    "Tags",
];

/// Every property of `AWS::Kinesis::ResourcePolicy`: the resource the policy is attached to and
/// the document itself, in the spellings that type publishes.
const KINESIS_RESOURCE_POLICY_PROPERTIES: &[&str] = &[RESOURCE_POLICY_ARN, RESOURCE_POLICY_DOCUMENT];

/// The property that names the resource an `AWS::Kinesis::ResourcePolicy` is attached to, which
/// is also this resource's own identity, and the property that carries the document.
pub(in crate::state) const RESOURCE_POLICY_ARN: &str = "ResourceArn";
const RESOURCE_POLICY_DOCUMENT: &str = "ResourcePolicy";

/// The ARN segment a channel's and a consumer's name sits after, in the ARN that is each
/// resource's physical id: a channel's is `…:channel/<name>` and a consumer's
/// `…:stream/<stream>/consumer/<name>:<instant>`.
const CHANNEL_ARN_SEGMENT: &str = ":channel/";
const CONSUMER_ARN_SEGMENT: &str = "/consumer/";

/// The channel NAME inside `physical_resource_id`, which is the ARN that service keys the
/// channel by: that ARN's last segment, and the id itself where it carries no such segment.
///
/// `CreateChannel` takes the NAME while every later call takes the ARN, and the ARN is this
/// resource's identity ("Ref returns the channel ARN"), so the name the create is made under is
/// read back out of it rather than remembered a second time.
fn channel_name_of(physical_resource_id: &str) -> &str {
    physical_resource_id
        .rsplit_once(CHANNEL_ARN_SEGMENT)
        .map_or(physical_resource_id, |(_, name)| name)
}

/// The consumer NAME inside `physical_resource_id` for the same reason: the segment after that
/// ARN's `/consumer/`, without the instant of the registration that closes it.
fn consumer_name_of(physical_resource_id: &str) -> &str {
    let named = physical_resource_id
        .rsplit_once(CONSUMER_ARN_SEGMENT)
        .map_or(physical_resource_id, |(_, named)| named);
    named.rsplit_once(':').map_or(named, |(name, _)| name)
}

/// Create the delivery channel an `AWS::Kinesis::Channel` declares, so a client that deployed
/// the stack reaches it through that service's own `DescribeChannel` and `ListChannels` rather
/// than a `ResourceNotFoundException` for a channel nothing created.
///
/// The declaration IS the request, under the channel name this resource's physical id carries,
/// with the declared tags beside the ones CloudFormation gives the resource ([`tags_of`]) as the
/// tag MAP that call takes. What comes back is the `ChannelDescription` that service wrote: its
/// ARN is this resource's identity, and the values only it can produce are published as the
/// type's attributes.
pub(super) async fn create_kinesis_channel(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, KINESIS_CHANNEL_PROPERTIES)?;
    let declared = resource
        .properties
        .as_object()
        .cloned()
        .unwrap_or_else(Map::new);
    let mut request = Map::new();
    request.insert(
        CHANNEL_NAME_MEMBER.to_string(),
        Value::String(channel_name_of(&resource.physical_resource_id).to_string()),
    );
    copy_members(&declared, KINESIS_CHANNEL_CREATE_MEMBERS, &mut request);
    let tags = tags_as_map(&tags_of(&resource.properties, propagated));
    if !tags.is_empty() {
        request.insert("Tags".to_string(), Value::Object(tags));
    }
    let answered = call_kinesis(ctx, region, CREATE_CHANNEL, &Value::Object(request)).await?;
    let description = reported_member(&answered, CHANNEL_DESCRIPTION_MEMBER);
    let Some(channel_arn) = reported_text(&description, CHANNEL_ARN_MEMBER) else {
        // Nothing addresses a channel by an identity nothing minted, so this is a failed
        // create rather than a resource holding a handle the owning service does not know.
        return Err(Refusal {
            code: UNIDENTIFIED_FAILURE.to_string(),
            message: format!("{CREATE_CHANNEL} answered no {CHANNEL_ARN_MEMBER}"),
        });
    };
    Ok(Created {
        physical_resource_id: Some(channel_arn),
        attributes: reported_attributes(&description, CHANNEL_REPORTED_ATTRIBUTES),
    })
}

/// Whether that service has finished bringing up the channel a stack created.
pub(super) async fn kinesis_channel_readiness(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    channel_arn: &str,
) -> Result<Readiness, Refusal> {
    let Some(description) = read_kinesis_channel(ctx, region, channel_arn).await? else {
        return Ok(Readiness::Failed(format!(
            "Amazon Kinesis Data Streams holds no channel {channel_arn}"
        )));
    };
    settled(
        &description,
        CHANNEL_STATUS_MEMBER,
        reported_text(&description, CHANNEL_STATUS_REASON_MEMBER),
        &format!("channel {channel_arn}"),
    )
}

/// The channel's attributes once that service reports it up: its `ChannelStatus` is not the one
/// the create answered with any more, so a stack output reading it publishes the status in force
/// rather than the transient one the create reported.
pub(super) async fn kinesis_channel_ready_attributes(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    channel_arn: &str,
) -> Result<BTreeMap<String, String>, Refusal> {
    Ok(read_kinesis_channel(ctx, region, channel_arn)
        .await?
        .map(|description| reported_attributes(&description, CHANNEL_REPORTED_ATTRIBUTES))
        .unwrap_or_default())
}

/// Delete the channel a stack created, by the ARN it is addressed by — this resource's physical
/// id. A channel that service no longer holds is already in the state the delete asks for.
pub(super) async fn delete_kinesis_channel(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    channel_arn: &str,
) -> Result<(), Refusal> {
    let request = serde_json::json!({ CHANNEL_ARN_MEMBER: channel_arn });
    match call_kinesis(ctx, region, DELETE_CHANNEL, &request).await {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == KINESIS_RESOURCE_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The channel's configuration as that service reports it, for drift detection; `None` for one
/// it no longer holds.
pub(super) async fn describe_kinesis_channel(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    channel_arn: &str,
) -> Result<Option<Value>, Refusal> {
    read_kinesis_channel(ctx, region, channel_arn).await
}

/// That service's own `ChannelDescription` for `channel_arn`, or `None` for a channel it does
/// not hold (its modelled `ResourceNotFoundException`, judged on the CODE).
async fn read_kinesis_channel(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    channel_arn: &str,
) -> Result<Option<Value>, Refusal> {
    let request = serde_json::json!({ CHANNEL_ARN_MEMBER: channel_arn });
    match call_kinesis(ctx, region, DESCRIBE_CHANNEL, &request).await {
        Ok(answered) => Ok(Some(reported_member(&answered, CHANNEL_DESCRIPTION_MEMBER))),
        Err(refusal) if refusal.code == KINESIS_RESOURCE_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// Register the consumer an `AWS::Kinesis::StreamConsumer` declares with the stream its
/// `StreamARN` names, so a client that deployed the stack finds it in that service's own
/// `ListStreamConsumers` and can `SubscribeToShard` with the ARN the stack publishes.
///
/// The ARN that service generated is this resource's identity and the value this type's `Ref`
/// returns, so it replaces the stand-in the naming rules computed; the members only that service
/// fills in are published as the type's attributes.
pub(super) async fn register_kinesis_stream_consumer(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, KINESIS_STREAM_CONSUMER_PROPERTIES)?;
    let mut request = Map::new();
    request.insert(
        CONSUMER_NAME_MEMBER.to_string(),
        Value::String(consumer_name_of(&resource.physical_resource_id).to_string()),
    );
    if let Some(stream_arn) = reported_text(&resource.properties, STREAM_ARN_MEMBER) {
        request.insert(STREAM_ARN_MEMBER.to_string(), Value::String(stream_arn));
    }
    let tags = tags_as_map(&tags_of(&resource.properties, propagated));
    if !tags.is_empty() {
        request.insert("Tags".to_string(), Value::Object(tags));
    }
    let answered =
        call_kinesis(ctx, region, REGISTER_STREAM_CONSUMER, &Value::Object(request)).await?;
    let consumer = reported_member(&answered, CONSUMER_MEMBER);
    let Some(consumer_arn) = reported_text(&consumer, CONSUMER_ARN_MEMBER) else {
        return Err(Refusal {
            code: UNIDENTIFIED_FAILURE.to_string(),
            message: format!("{REGISTER_STREAM_CONSUMER} answered no {CONSUMER_ARN_MEMBER}"),
        });
    };
    Ok(Created {
        physical_resource_id: Some(consumer_arn),
        attributes: reported_attributes(&consumer, CONSUMER_REPORTED_ATTRIBUTES),
    })
}

/// Whether that service has finished registering the consumer a stack created: one in `CREATING`
/// "can't read data", so the resource's creation is finished once it reports it `ACTIVE`.
pub(super) async fn kinesis_stream_consumer_readiness(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    consumer_arn: &str,
) -> Result<Readiness, Refusal> {
    let Some(description) = read_kinesis_stream_consumer(ctx, region, consumer_arn).await? else {
        return Ok(Readiness::Failed(format!(
            "Amazon Kinesis Data Streams holds no consumer {consumer_arn}"
        )));
    };
    settled(
        &description,
        CONSUMER_STATUS_MEMBER,
        None,
        &format!("consumer {consumer_arn}"),
    )
}

/// The consumer's attributes once that service reports it `ACTIVE`: the status the registration
/// answered was `CREATING`, so a stack output reading `ConsumerStatus` publishes the status in
/// force rather than the transient one.
pub(super) async fn kinesis_stream_consumer_ready_attributes(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    consumer_arn: &str,
) -> Result<BTreeMap<String, String>, Refusal> {
    Ok(read_kinesis_stream_consumer(ctx, region, consumer_arn)
        .await?
        .map(|description| reported_attributes(&description, CONSUMER_REPORTED_ATTRIBUTES))
        .unwrap_or_default())
}

/// Deregister the consumer a stack registered, by the ARN that service generated for it — this
/// resource's physical id. One it no longer holds is already in the state the delete asks for.
pub(super) async fn deregister_kinesis_stream_consumer(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    consumer_arn: &str,
) -> Result<(), Refusal> {
    let request = serde_json::json!({ CONSUMER_ARN_MEMBER: consumer_arn });
    match call_kinesis(ctx, region, DEREGISTER_STREAM_CONSUMER, &request).await {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == KINESIS_RESOURCE_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The consumer's configuration as that service reports it, for drift detection: the members the
/// type declares as properties, under their own property names. `None` for one it no longer
/// holds.
pub(super) async fn describe_kinesis_stream_consumer(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    consumer_arn: &str,
) -> Result<Option<Value>, Refusal> {
    let Some(description) = read_kinesis_stream_consumer(ctx, region, consumer_arn).await? else {
        return Ok(None);
    };
    let mut reported = Map::new();
    for member in [CONSUMER_NAME_MEMBER, STREAM_ARN_MEMBER] {
        if let Some(value) = reported_text(&description, member) {
            reported.insert(member.to_string(), Value::String(value));
        }
    }
    Ok(Some(Value::Object(reported)))
}

/// That service's own `ConsumerDescription` for `consumer_arn`, or `None` for a consumer it does
/// not hold.
async fn read_kinesis_stream_consumer(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    consumer_arn: &str,
) -> Result<Option<Value>, Refusal> {
    let request = serde_json::json!({ CONSUMER_ARN_MEMBER: consumer_arn });
    match call_kinesis(ctx, region, DESCRIBE_STREAM_CONSUMER, &request).await {
        Ok(answered) => Ok(Some(reported_member(&answered, CONSUMER_DESCRIPTION_MEMBER))),
        Err(refusal) if refusal.code == KINESIS_RESOURCE_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// Attach the policy an `AWS::Kinesis::ResourcePolicy` declares to the stream or consumer its
/// `ResourceArn` names, so a client that deployed the stack reads it back through that service's
/// own `GetResourcePolicy`.
///
/// The resource IS the attachment, so its identity is the ARN it is on — the physical id the
/// naming rules already read out of the declaration — and the type publishes no attribute of its
/// own. A document that service refuses is the resource's own failure, which rolls the stack
/// back rather than reporting a policy nothing holds.
pub(super) async fn put_kinesis_resource_policy(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, KINESIS_RESOURCE_POLICY_PROPERTIES)?;
    let resource_arn = reported_text(declared, RESOURCE_POLICY_ARN)
        .filter(|arn| !arn.is_empty())
        .unwrap_or_else(|| resource.physical_resource_id.clone());
    let mut request = Map::new();
    request.insert(
        RESOURCE_ARN_MEMBER.to_string(),
        Value::String(resource_arn.clone()),
    );
    if let Some(policy) = declared
        .get(RESOURCE_POLICY_DOCUMENT)
        .filter(|policy| !policy.is_null())
    {
        // The type states the policy as a DOCUMENT and the API takes it as TEXT, so it is
        // rendered with the one JSON-to-text rule this catalogue has.
        request.insert(
            POLICY_MEMBER.to_string(),
            document_text(policy)
                .map(Value::String)
                .unwrap_or_else(|| policy.clone()),
        );
    }
    call_kinesis(ctx, region, PUT_RESOURCE_POLICY, &Value::Object(request)).await?;
    Ok(Created {
        physical_resource_id: Some(resource_arn),
        attributes: BTreeMap::new(),
    })
}

/// Remove the policy a stack attached, from the resource its physical id names. A resource that
/// service no longer holds, and one carrying no policy, are each already in the state the delete
/// asks for.
pub(super) async fn delete_kinesis_resource_policy(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_arn: &str,
) -> Result<(), Refusal> {
    let request = serde_json::json!({ RESOURCE_ARN_MEMBER: resource_arn });
    match call_kinesis(ctx, region, DELETE_RESOURCE_POLICY, &request).await {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == KINESIS_RESOURCE_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The attachment as that service reports it, for drift detection: the resource the policy is on
/// and the document it carries, under the type's own property names. A resource that service no
/// longer holds, or one carrying no policy, has no attachment left — which is what `None`
/// reports.
///
/// A resource that service holds and NO policy is attached to is reported by its own read as the
/// resource governed by a document that is not a policy at all (`GetResourcePolicy`'s `Policy`
/// member is `@required`, so a resource carrying none is answered the empty document). What this
/// resource IS is the attachment, so such an answer is no attachment: judged through the ONE
/// reading of a resource-policy document this tree holds
/// ([`::service_common::iam_policy::resource_policy_defect`]), which is what says whether a text
/// is a policy a client attached.
pub(super) async fn read_kinesis_resource_policy(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource_arn: &str,
) -> Result<Option<Value>, Refusal> {
    let request = serde_json::json!({ RESOURCE_ARN_MEMBER: resource_arn });
    let answered = match call_kinesis(ctx, region, GET_RESOURCE_POLICY, &request).await {
        Ok(answered) => answered,
        Err(refusal) if refusal.code == KINESIS_RESOURCE_NOT_FOUND => return Ok(None),
        Err(refusal) => return Err(refusal),
    };
    let Some(policy) = reported_text(&answered, POLICY_MEMBER)
        .filter(|policy| ::service_common::iam_policy::resource_policy_defect(policy).is_none())
    else {
        return Ok(None);
    };
    let mut reported = Map::new();
    reported.insert(
        RESOURCE_POLICY_ARN.to_string(),
        Value::String(resource_arn.to_string()),
    );
    reported.insert(
        RESOURCE_POLICY_DOCUMENT.to_string(),
        Value::String(policy),
    );
    Ok(Some(Value::Object(reported)))
}

/// Which readiness a reported record is in, from the status member it carries: `ACTIVE` is
/// finished, [`KINESIS_SETTLING`] is still running, `FAILED` is a resource nothing is going to
/// bring up — carrying that service's own reason for it where the record states one — and every
/// other status is in the same position, nothing being left to bring the resource up.
fn settled(
    record: &Value,
    status_member: &str,
    status_reason: Option<String>,
    noun: &str,
) -> Result<Readiness, Refusal> {
    let status = reported_text(record, status_member).unwrap_or_default();
    if status == KINESIS_ACTIVE {
        return Ok(Readiness::Ready);
    }
    if KINESIS_SETTLING.contains(&status.as_str()) {
        return Ok(Readiness::Pending(status));
    }
    let reported = match status_reason.filter(|_| status == KINESIS_FAILED) {
        Some(reason) => format!("Amazon Kinesis Data Streams reports {noun} as {status}: {reason}"),
        None => format!("Amazon Kinesis Data Streams reports {noun} as {status}"),
    };
    Ok(Readiness::Failed(reported))
}

/// The attributes `pairs` names out of one reported record, each left out where that service
/// reported none: a value the owning service does not carry is no attribute, and an output
/// reading one resolves to nothing rather than to a value this module invented.
fn reported_attributes(record: &Value, pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    let mut attributes = BTreeMap::new();
    for (attribute, member) in pairs {
        if let Some(value) = reported_scalar(record, member) {
            attributes.insert((*attribute).to_string(), value);
        }
    }
    attributes
}

/// One reported member as the text an attribute carries: the string it is, or the decimal a
/// NUMBER is written as — the instant either record states its creation timestamp in is an epoch
/// number on the awsJson wire, and an attribute is text.
fn reported_scalar(record: &Value, member: &str) -> Option<String> {
    match record.get(member) {
        Some(Value::String(text)) if !text.is_empty() => Some(text.clone()),
        Some(Value::Number(number)) => Some(number.to_string()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::std::collections::BTreeMap;

    /// One declared resource of `resource_type` carrying `properties`.
    fn declared(resource_type: &str, properties: Value) -> StoredResource {
        StoredResource {
            logical_id: "R".to_string(),
            resource_type: resource_type.to_string(),
            physical_resource_id: "R-physical".to_string(),
            attributes: BTreeMap::new(),
            metadata: None,
            properties,
            materialised: false,
            deletion_policy: None,
            update_replace_policy: None,
        }
    }

    /// RULE: every property each of the three types publishes is one its arm carries onto the
    /// owning API, so a declaration stating it is deployed rather than refused as unmapped.
    #[test]
    fn every_published_property_of_each_type_is_carried() {
        let rows: &[(&str, &[&str], Value)] = &[
            (
                crate::state::template::KINESIS_RESOURCE_POLICY,
                KINESIS_RESOURCE_POLICY_PROPERTIES,
                serde_json::json!({
                    RESOURCE_POLICY_ARN: "arn:aws:kinesis:us-east-1:000000000000:stream/orders",
                    RESOURCE_POLICY_DOCUMENT: {"Version": "2012-10-17"},
                }),
            ),
            (
                crate::state::template::KINESIS_STREAM_CONSUMER,
                KINESIS_STREAM_CONSUMER_PROPERTIES,
                serde_json::json!({
                    CONSUMER_NAME_MEMBER: "readers",
                    STREAM_ARN_MEMBER: "arn:aws:kinesis:us-east-1:000000000000:stream/orders",
                }),
            ),
            (
                crate::state::template::KINESIS_CHANNEL,
                KINESIS_CHANNEL_PROPERTIES,
                serde_json::json!({
                    CHANNEL_NAME_MEMBER: "deliveries",
                    "ServiceExecutionRoleARN": "arn:aws:iam::000000000000:role/Delivery",
                    "StreamConfigurationList": [],
                }),
            ),
        ];
        for (resource_type, mapped, properties) in rows {
            let resource = declared(resource_type, properties.clone());
            let refused = refuse_unmapped_properties(&resource, mapped);
            assert!(
                refused.is_ok(),
                "case {resource_type:?}: expected every published property to be carried, got \
                 {refused:?} against {mapped:?}"
            );
        }
    }
}
