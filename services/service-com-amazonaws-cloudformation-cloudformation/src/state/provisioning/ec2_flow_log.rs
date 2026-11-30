// SPDX-License-Identifier: CC0-1.0

//! `AWS::EC2::FlowLog`: the VPC flow log a stack declares, turned on in Amazon EC2 itself.
//!
//! This is the per-type half of provisioning for one resource type, the half
//! [`super::super::provisioner`] holds for every other type this emulator creates; it lives in
//! its own module beside [`super::ec2_vpc_network`] for the reason that module records — the
//! catalogue file is far past the length a change to this repository may touch — and is reached
//! through the same seam ([`super::Owner`]).
//!
//! ## Why the flow log is really created
//!
//! A declared resource of a type whose owning service this emulator serves is created by that
//! service's own create call, so the identifier the call answers with is what the stack
//! publishes and the call's REFUSAL is the resource's failure. A flow log is created by
//! `CreateFlowLogs`, which answers the `fl-…` id Amazon EC2 minted for it
//! (`CreateFlowLogsResult$FlowLogIds`) — "Ref returns the Flow Log ID" — and that id is the
//! handle every later call about the flow log takes: `DescribeFlowLogs` and `DeleteFlowLogs`
//! are each addressed by it, and a describe filtered by the monitored resource is how a client
//! finds the flow log of a VPC at all.
//!
//! A resource only RECORDED would publish an id `DescribeFlowLogs` reports nothing for: the
//! stack would report a monitored VPC whose monitoring that service holds no record of, the
//! destination the declaration names would receive nothing, and the teardown would have
//! nothing to delete. The DELIVERY that makes the flow log readable is the owning service's own
//! ([`crate::state::provisioning::logs_resources`] creates the CloudWatch Logs group a
//! declaration names as its destination, and Amazon EC2 publishes the records into it), so
//! turning the flow log on there is what connects the two halves a flow-log stack declares.
//!
//! ## The properties
//!
//! Source: AWS's CloudFormation resource reference for the type, read against
//! `CreateFlowLogs`'s own member list
//! (`smithy_query(query="operation",operation="CreateFlowLogs")`). Every published property is
//! that call's own member under the same name — the monitored resource travelling as the first
//! entry of its `ResourceIds` list ([`RESOURCE_ID_PARAMETER`], the member's `xmlName` numbered
//! from one, which is how `ec2Query` spells a list) and the destination options as the members
//! of that call's `DestinationOptionsRequest` ([`DESTINATION_OPTIONS_MEMBERS`]) — beside the
//! `Tags` Amazon EC2's own `CreateTags` writes onto the flow log the create made
//! ([`tag_resource`], for the reason the VPC-network arms use that call: the set carries the
//! three `aws:cloudformation:*` keys, which that request is the one EC2 admits them from).
//!
//! A declared property this module does not apply is REFUSED rather than dropped
//! ([`refuse_unmapped_properties`]): a flow log reported created with less than its declaration
//! asked for is the shallow success this arm exists to avoid.
//!
//! ## What a change applies to
//!
//! Every property of the type beside its tag set is a member of the create that no call of that
//! service restates — Amazon EC2 publishes no modify for a flow log — so a changed declaration
//! of one is reported as not applied ([`update`]) and the deployment replaces the resource
//! instead, while a changed TAG SET is reconciled on the flow log that exists ([`retag`]).

use std::collections::BTreeMap;

use serde_json::Value;

use super::ec2_vpc_network::{
    declared_scalar, forgiving, refuse_unmapped_properties, required, scalar, tag_resource,
    EC2_API_VERSION, EC2_SIGNING_NAME,
};
use super::{call_query, xml_element, xml_elements, Created, Refusal};
use crate::state::provisioner::{ec2_in_place::retag_ec2_resource, tags_of};
use crate::state::StoredResource;

/// The resource type this module provisions.
pub(in crate::state) const EC2_FLOW_LOG: &str = "AWS::EC2::FlowLog";

/// The code a refusal of this module's own carries for an answer it cannot read an identifier
/// out of.
const INVALID_REQUEST: &str = "InvalidRequest";

/// The code a refusal of this module's own carries for a declaration it cannot act on: the same
/// one the catalogue's arms use for a property this emulator does not apply.
const NOT_IMPLEMENTED: &str = "NotImplemented";

/// Every property `AWS::EC2::FlowLog` publishes, each a member of `CreateFlowLogs` under the
/// same name (the module docs record the reading).
const FLOW_LOG_PROPERTIES: &[&str] = &[
    "DeliverCrossAccountRole",
    "DeliverLogsPermissionArn",
    DESTINATION_OPTIONS,
    "LogDestination",
    "LogDestinationType",
    "LogFormat",
    "LogGroupName",
    "MaxAggregationInterval",
    RESOURCE_ID,
    RESOURCE_TYPE,
    "Tags",
    "TrafficType",
];

/// The properties that are `CreateFlowLogs`'s own SCALAR members under the same name, each
/// travelling as that member's own `ec2Query` parameter.
const FLOW_LOG_SCALAR_MEMBERS: &[&str] = &[
    "DeliverCrossAccountRole",
    "DeliverLogsPermissionArn",
    "LogDestination",
    "LogDestinationType",
    "LogFormat",
    "LogGroupName",
    "MaxAggregationInterval",
    RESOURCE_TYPE,
    "TrafficType",
];

/// The property naming the resource whose traffic is captured, which `CreateFlowLogs` takes as
/// the one entry of its `ResourceIds` list, and the property naming what kind of resource that
/// is. Both are what the create cannot be made without: `ResourceIds` and `ResourceType` are
/// that call's `@required` members.
const RESOURCE_ID: &str = "ResourceId";
const RESOURCE_TYPE: &str = "ResourceType";

/// The parameter the monitored resource travels under: the first entry of `CreateFlowLogs`'s own
/// `ResourceIds` list, which `ec2Query` flattens under the member's `xmlName` (`ResourceId`)
/// numbered from one.
const RESOURCE_ID_PARAMETER: &str = "ResourceId.1";

/// The property carrying the destination options, which `CreateFlowLogs` takes as its
/// `DestinationOptions` structure — written as that protocol spells a structure's members
/// (`DestinationOptions.FileFormat`).
const DESTINATION_OPTIONS: &str = "DestinationOptions";

/// The members of that structure (`smithy_query(query="shape",
/// shape="DestinationOptionsRequest")`): the format the records are written in, and the two
/// partitioning switches. A declared member outside this list is refused rather than dropped.
const DESTINATION_OPTIONS_MEMBERS: &[&str] =
    &["FileFormat", "HiveCompatiblePartitions", "PerHourPartition"];

/// The parameter one flow log id travels to the delete under: the first entry of
/// `DeleteFlowLogs`'s own `FlowLogIds` list, flattened the same way.
const FLOW_LOG_ID_PARAMETER: &str = "FlowLogId.1";

/// The element `CreateFlowLogs` reports the ids it minted in
/// (`CreateFlowLogsResult$FlowLogIds`, `xmlName: flowLogIdSet`).
const FLOW_LOG_ID_SET: &str = "flowLogIdSet";

/// The attribute `AWS::EC2::FlowLog` publishes through `Fn::GetAtt` ("Id: the Flow Log ID"),
/// which is also what its `Ref` returns.
pub(in crate::state) const ID_ATTRIBUTE: &str = "Id";

/// The one property of the type a flow log that already exists can take a NEW VALUE for: its
/// tag set, which Amazon EC2's tagging calls write onto the resource that exists. Every other
/// property is a member of `CreateFlowLogs` that no call of that service restates.
const UPDATABLE_PROPERTIES: &[&str] = &["Tags"];

/// Turn on the flow log an `AWS::EC2::FlowLog` declares, in Amazon EC2 itself — so a client that
/// deployed the stack can pass `!Ref <flow log>` straight to `DescribeFlowLogs`, and a describe
/// filtered by the monitored VPC reports the monitoring the template declared.
///
/// What this answers as the resource's identity is the `fl-…` id Amazon EC2 minted: that service
/// assigns it, so the stand-in CloudFormation's naming rules computed is replaced by the
/// identifier really in force ([`crate::state::template::identity_is_service_assigned`] names
/// the type).
///
/// `Err` is that service's own refusal of the create — a resource it does not hold, a
/// destination that is not there, a delivery role a CloudWatch Logs destination requires, an
/// aggregation interval it does not take — which is what the resource fails with, because a
/// create that did not answer 2xx turned no logging on. `CreateFlowLogs` also reports a flow log
/// it could not create PER MONITORED RESOURCE rather than raising
/// (`CreateFlowLogsResult$Unsuccessful`), so that report is read as this resource's failure too
/// ([`created_flow_log_id`]).
pub(super) async fn create(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, FLOW_LOG_PROPERTIES)?;
    let mut parameters = vec![(
        RESOURCE_ID_PARAMETER.to_string(),
        required(resource, RESOURCE_ID)?,
    )];
    required(resource, RESOURCE_TYPE)?;
    for member in FLOW_LOG_SCALAR_MEMBERS {
        if let Some(value) = scalar(resource, member) {
            parameters.push(((*member).to_string(), value));
        }
    }
    parameters.extend(destination_options(resource)?);
    let answered = call_query(
        ctx,
        EC2_SIGNING_NAME,
        region,
        EC2_API_VERSION,
        "CreateFlowLogs",
        &parameters,
    )
    .await?;
    let flow_log_id = created_flow_log_id(&answered)?;
    tag_resource(
        ctx,
        region,
        &flow_log_id,
        &tags_of(&resource.properties, propagated),
    )
    .await?;
    let mut attributes = BTreeMap::new();
    attributes.insert(ID_ATTRIBUTE.to_string(), flow_log_id.clone());
    Ok(Created {
        physical_resource_id: Some(flow_log_id),
        attributes,
    })
}

/// The declared destination options as the parameters `CreateFlowLogs` takes that structure's
/// members under, or the refusal a declaration this module cannot apply carries.
///
/// A declaration that states none sends none. A member outside the structure's own
/// ([`DESTINATION_OPTIONS_MEMBERS`]) is REFUSED naming it rather than dropped, and so is a
/// declaration that states the property as something other than a structure: a flow log created
/// without what its declared options asked for would write its records in a form the template
/// did not describe.
fn destination_options(resource: &StoredResource) -> Result<Vec<(String, String)>, Refusal> {
    let Some(declared) = resource
        .properties
        .get(DESTINATION_OPTIONS)
        .filter(|value| !value.is_null())
    else {
        return Ok(Vec::new());
    };
    let Value::Object(members) = declared else {
        return Err(unapplied_member(resource, DESTINATION_OPTIONS));
    };
    for member in members.keys() {
        if !DESTINATION_OPTIONS_MEMBERS.contains(&member.as_str()) {
            return Err(unapplied_member(
                resource,
                &format!("{DESTINATION_OPTIONS}.{member}"),
            ));
        }
    }
    let mut parameters = Vec::new();
    for member in DESTINATION_OPTIONS_MEMBERS {
        if let Some(value) = declared_scalar(declared, member) {
            parameters.push((format!("{DESTINATION_OPTIONS}.{member}"), value));
        }
    }
    Ok(parameters)
}

/// The refusal for a declared member this module does not apply, naming which one it was.
fn unapplied_member(resource: &StoredResource, member: &str) -> Refusal {
    Refusal {
        code: NOT_IMPLEMENTED.to_string(),
        message: format!(
            "this emulator does not apply the {member} property of {}",
            resource.resource_type
        ),
    }
}

/// The `fl-…` id `CreateFlowLogs` reports for the flow log it turned on.
///
/// "The IDs of the flow logs" is a LIST, and one call here names one monitored resource, so the
/// id is the first entry of that set. A call that turned none on reports WHY per monitored
/// resource instead — `<unsuccessful><item><error><code/><message/>` — so that report is this
/// resource's failure, in the code and the sentence Amazon EC2 worded it in rather than one
/// invented here.
fn created_flow_log_id(document: &str) -> Result<String, Refusal> {
    if let Some(flow_log_id) = set_items(document, FLOW_LOG_ID_SET)
        .into_iter()
        .find(|flow_log_id| !flow_log_id.is_empty())
    {
        return Ok(flow_log_id);
    }
    Err(Refusal {
        code: xml_element(document, "code")
            .filter(|code| !code.is_empty())
            .unwrap_or_else(|| INVALID_REQUEST.to_string()),
        message: xml_element(document, "message")
            .filter(|message| !message.is_empty())
            .unwrap_or_else(|| format!("Amazon EC2 answered no {FLOW_LOG_ID_SET}")),
    })
}

/// The entries of the `<set>` an `ec2Query` answer flattens a list of VALUES under, each as the
/// text its `<item>` holds.
///
/// Only that set's own entries: the read is bounded by the set's end tag, so an `<item>` of
/// another set of the same answer — the per-resource report of a flow log that was not created —
/// cannot be mistaken for one of these.
fn set_items(document: &str, set: &str) -> Vec<String> {
    let open = format!("<{set}>");
    let Some(start) = document.find(&open) else {
        return Vec::new();
    };
    let entries = &document[start + open.len()..];
    let end = entries
        .find(&format!("</{set}>"))
        .unwrap_or(entries.len());
    xml_elements(&entries[..end], "item")
}

/// Apply a CHANGED `AWS::EC2::FlowLog` declaration to the flow log the stack created.
///
/// The only property a flow log that exists takes anew is its TAG SET
/// ([`UPDATABLE_PROPERTIES`]), which travels on its own ([`retag`]) — so a declaration whose
/// only change is its tags reaches this with nothing left to ask of that service. A change to
/// any other property is one no call of Amazon EC2 carries, so it is reported as not applied —
/// `Ok(None)`, which [`super::reconcile`] turns into the resource's failure rather than a
/// success that dropped the caller's change — and the deployment replaces the resource instead.
pub(super) fn update(
    resource: &StoredResource,
    declared: &Value,
) -> Result<Option<Created>, Refusal> {
    let changed_elsewhere = declared_properties(declared)
        .into_iter()
        .chain(declared_properties(&resource.properties))
        .any(|property| {
            !UPDATABLE_PROPERTIES.contains(&property.as_str())
                && declared.get(&property) != resource.properties.get(&property)
        });
    if changed_elsewhere {
        return Ok(None);
    }
    Ok(Some(Created {
        physical_resource_id: Some(resource.physical_resource_id.clone()),
        attributes: resource.attributes.clone(),
    }))
}

/// The names one property document declares, so a change is judged over the union of what the
/// record carries and what this deployment states — a property the new declaration DROPS is a
/// change as much as one it restates.
fn declared_properties(properties: &Value) -> Vec<String> {
    match properties {
        Value::Object(members) => members.keys().cloned().collect(),
        _ => Vec::new(),
    }
}

/// Bring the tags of the flow log a record names to the ones this deployment gives it, through
/// Amazon EC2's own `CreateTags` and `DeleteTags` ([`retag_ec2_resource`]).
///
/// A flow log IS one of that service's taggable resources (its `ResourceType` is
/// `vpc-flow-log`), and the type publishes a `Tags` property, so the set it is to end up
/// carrying is reconciled on the `fl-…` id the create answered.
pub(super) async fn retag(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
    propagated: &[(String, String)],
) -> Result<(), Refusal> {
    retag_ec2_resource(
        ctx,
        region,
        &resource.physical_resource_id,
        &tags_of(declared, propagated),
    )
    .await
}

/// Delete the flow log a stack created, addressed by the id Amazon EC2 minted for it — this
/// resource's physical id, which is what `Ref` returns for the type.
///
/// A flow log that service no longer holds is already in the state the delete asks for, judged
/// on the CODE `DeleteFlowLogs` refuses an unknown id with (`InvalidFlowLogId.NotFound`, which
/// carries the suffix every such code of that service carries) and never on a message. The call
/// also reports per flow log what it could not delete, so that report is read the same way.
pub(super) async fn delete(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<(), Refusal> {
    let answered = forgiving(
        call_query(
            ctx,
            EC2_SIGNING_NAME,
            region,
            EC2_API_VERSION,
            "DeleteFlowLogs",
            &[(
                FLOW_LOG_ID_PARAMETER.to_string(),
                resource.physical_resource_id.clone(),
            )],
        )
        .await,
    )?;
    let Some(document) = answered else {
        return Ok(());
    };
    // One call, one flow log: the answer carries an error element only for a flow log it could
    // not delete, so a `<code>` anywhere in it is THIS flow log's.
    let Some(code) = xml_element(&document, "code").filter(|code| !code.is_empty()) else {
        return Ok(());
    };
    Err(Refusal {
        message: xml_element(&document, "message")
            .filter(|message| !message.is_empty())
            .unwrap_or_else(|| format!("Amazon EC2 did not delete the flow log: {code}")),
        code,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A flow-log resource record carrying `properties` — what the arms above read.
    fn declared(properties: Value) -> StoredResource {
        StoredResource {
            logical_id: "Declared".to_string(),
            resource_type: EC2_FLOW_LOG.to_string(),
            physical_resource_id: "fl-0123456789abcdef0".to_string(),
            attributes: BTreeMap::new(),
            metadata: None,
            properties,
            materialised: false,
            deletion_policy: None,
            update_replace_policy: None,
        }
    }

    /// Every member an arm sends is a published property of the type, and the one property the
    /// update applies is one too.
    #[test]
    fn every_sent_member_is_a_published_property() {
        for member in FLOW_LOG_SCALAR_MEMBERS.iter().chain(UPDATABLE_PROPERTIES) {
            assert!(
                FLOW_LOG_PROPERTIES.contains(member),
                "case {member:?}: expected the sent member to be a published property of \
                 {EC2_FLOW_LOG}, got none"
            );
        }
    }

    /// RULE: the monitored resource travels as the first entry of the create's own list and a
    /// declaration naming none is refused, while the destination options travel as that
    /// structure's own members and a member the structure does not publish is refused rather
    /// than dropped.
    #[test]
    fn a_declaration_is_sent_as_the_creates_own_members() {
        let resource = declared(serde_json::json!({
            RESOURCE_ID: "vpc-0123456789abcdef0",
            RESOURCE_TYPE: "VPC",
            "TrafficType": "ALL",
            "LogDestinationType": "s3",
            "LogDestination": "arn:aws:s3:::flow-logs",
            "MaxAggregationInterval": 60,
            DESTINATION_OPTIONS: {
                "FileFormat": "parquet",
                "PerHourPartition": true,
            },
        }));
        assert_eq!(
            required(&resource, RESOURCE_ID).ok(),
            Some("vpc-0123456789abcdef0".to_string()),
            "case \"the monitored resource\": expected the declared id, got none"
        );
        assert_eq!(
            scalar(&resource, "MaxAggregationInterval"),
            Some("60".to_string()),
            "case \"the aggregation interval\": expected the number as its parameter text, got \
             {:?}",
            scalar(&resource, "MaxAggregationInterval")
        );
        let options = destination_options(&resource).expect("the declared destination options");
        let expected: Vec<(String, String)> = vec![
            (
                "DestinationOptions.FileFormat".to_string(),
                "parquet".to_string(),
            ),
            (
                "DestinationOptions.PerHourPartition".to_string(),
                "true".to_string(),
            ),
        ];
        assert_eq!(
            options, expected,
            "case \"the destination options\": expected {expected:?}, got {options:?}"
        );
        let unnamed = declared(serde_json::json!({ RESOURCE_TYPE: "VPC" }));
        assert!(
            required(&unnamed, RESOURCE_ID).is_err(),
            "case \"a flow log monitoring nothing\": expected a refusal naming the required \
             property, got a request"
        );
        let unmapped = destination_options(&declared(serde_json::json!({
            RESOURCE_ID: "vpc-0123456789abcdef0",
            DESTINATION_OPTIONS: { "FileFormat": "parquet", "Compression": "gzip" },
        })));
        assert!(
            unmapped.is_err(),
            "case \"an option the structure does not publish\": expected a refusal naming the \
             member, got {unmapped:?}"
        );
        let unapplied = refuse_unmapped_properties(
            &declared(serde_json::json!({ "TagFieldSpecifications": [] })),
            FLOW_LOG_PROPERTIES,
        );
        assert!(
            unapplied.is_err(),
            "case \"a property the type does not publish\": expected a refusal naming the \
             property, got {unapplied:?}"
        );
    }

    /// RULE: the id the stack publishes is the one the create answered, read out of the set
    /// that call reports its ids in — and a call that turned no logging on is this resource's
    /// failure in the words Amazon EC2 reported per monitored resource.
    #[test]
    fn the_minted_id_is_read_off_the_answer() {
        /// What one answer is read as: the id the create minted, or the code and the message the
        /// refusal carries.
        type Minted = Result<&'static str, (&'static str, &'static str)>;
        let cases: &[(&str, &str, Minted)] = &[
            (
                "one flow log turned on",
                "<CreateFlowLogsResponse><clientToken>t</clientToken><flowLogIdSet><item>\
                 fl-0a1b2c3d4e5f60718</item></flowLogIdSet><unsuccessful/>\
                 </CreateFlowLogsResponse>",
                Ok("fl-0a1b2c3d4e5f60718"),
            ),
            (
                "a destination that is not there",
                "<CreateFlowLogsResponse><flowLogIdSet/><unsuccessful><item><error><code>\
                 400</code><message>Access Denied for LogDestination: absent</message></error>\
                 <resourceId>vpc-0123456789abcdef0</resourceId></item></unsuccessful>\
                 </CreateFlowLogsResponse>",
                Err(("400", "Access Denied for LogDestination: absent")),
            ),
            (
                "an answer reporting neither",
                "<CreateFlowLogsResponse><flowLogIdSet/></CreateFlowLogsResponse>",
                Err((INVALID_REQUEST, "Amazon EC2 answered no flowLogIdSet")),
            ),
        ];
        for (case, document, expected) in cases {
            let answered = created_flow_log_id(document);
            match (expected, &answered) {
                (Ok(flow_log_id), _) => assert_eq!(
                    answered.as_deref().ok(),
                    Some(*flow_log_id),
                    "case {case:?}: expected {flow_log_id:?}, got {answered:?}"
                ),
                (Err((code, message)), Err(refusal)) => {
                    assert_eq!(
                        (refusal.code.as_str(), refusal.message.as_str()),
                        (*code, *message),
                        "case {case:?}: expected ({code:?}, {message:?}), got {refusal:?}"
                    );
                }
                (Err(expected), Ok(flow_log_id)) => panic!(
                    "case {case:?}: expected the refusal {expected:?}, got {flow_log_id:?}"
                ),
            }
        }
    }

    /// RULE: a changed property that is not the tag set is reported as not applied — Amazon EC2
    /// publishes no call that restates one on a flow log that exists — while a change to the
    /// tags alone leaves the flow log its identity.
    #[test]
    fn only_a_changed_tag_set_is_applied_in_place() {
        let held = declared(serde_json::json!({
            RESOURCE_ID: "vpc-0123456789abcdef0",
            RESOURCE_TYPE: "VPC",
            "TrafficType": "ALL",
            "Tags": [{"Key": "team", "Value": "net"}],
        }));
        let cases: &[(&str, Value, bool)] = &[
            (
                "the tag set alone",
                serde_json::json!({
                    RESOURCE_ID: "vpc-0123456789abcdef0",
                    RESOURCE_TYPE: "VPC",
                    "TrafficType": "ALL",
                    "Tags": [{"Key": "team", "Value": "platform"}],
                }),
                true,
            ),
            (
                "the captured traffic",
                serde_json::json!({
                    RESOURCE_ID: "vpc-0123456789abcdef0",
                    RESOURCE_TYPE: "VPC",
                    "TrafficType": "REJECT",
                    "Tags": [{"Key": "team", "Value": "net"}],
                }),
                false,
            ),
            (
                "a destination the declaration adds",
                serde_json::json!({
                    RESOURCE_ID: "vpc-0123456789abcdef0",
                    RESOURCE_TYPE: "VPC",
                    "TrafficType": "ALL",
                    "LogGroupName": "added",
                    "Tags": [{"Key": "team", "Value": "net"}],
                }),
                false,
            ),
        ];
        for (case, stated, applied) in cases {
            let answered = update(&held, stated).expect("the update's own answer");
            assert_eq!(
                answered.is_some(),
                *applied,
                "case {case:?}: expected the change to be applied in place: {applied}, got \
                 {answered:?}"
            );
        }
    }
}
