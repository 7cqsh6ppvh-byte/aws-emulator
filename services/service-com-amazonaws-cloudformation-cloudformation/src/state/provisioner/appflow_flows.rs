// SPDX-License-Identifier: CC0-1.0

//! The per-type provisioning arms of Amazon AppFlow's own data-transfer plane: the flow an
//! `AWS::AppFlow::Flow` declares. One file of [`super`]'s per-type arms, dispatched to by its
//! `Provisioner`, beside the connector-profile arms of the same service
//! ([`super::appflow_connector_profiles`]).
//!
//! A flow is NAMED: `CreateFlow` takes a `flowName` and that name is the handle every later call
//! on the flow takes — `UpdateFlow`, `DeleteFlow`, `DescribeFlow`, `StartFlow` and `StopFlow`
//! each address one by it. So the type's `Ref` returns the name the conventional
//! `<last segment>Name` reading of [`super::template`]'s `physical_name` already finds, and the
//! flow is created in the owning service under exactly it.
//!
//! What the type PUBLISHES beyond that name is the ARN Amazon AppFlow minted for the flow, which
//! is read off that service's own answer rather than recomputed here.
//!
//! The declaration is NOT the request body: a flow's definition is spelled with upper-initial
//! property names where the API's members are lower-initialled, and three places differ by more
//! than that initial — the CONNECTOR-keyed sections of a source, a destination and a task
//! operator, whose keys are member names that keep their upper-case initial on the wire; the
//! TRIGGER properties, which the type states as the scheduled properties themselves where the
//! API nests them under a `Scheduled` member; and a task's `TaskProperties`, which the type
//! states as a list of key/value pairs where the API member is a MAP.
//!
//! A flow is finished when its create answers: `CreateFlow` answers the status it stored the flow
//! in, and that service reports no provisioning status for one, so the resource needs no
//! readiness wait.

use super::*;

/// The `AWS::<Namespace>::<Resource>` type of an Amazon AppFlow FLOW, as the "AWS resource and
/// property types reference" publishes it.
pub(crate) const APPFLOW_FLOW: &str = "AWS::AppFlow::Flow";

/// The operations this module calls, as Amazon AppFlow's own model names them, with the URI each
/// is bound to (`POST` for every one of them, `/tags/{resourceArn}` for the tagging pair).
const CREATE_FLOW: &str = "CreateFlow";
const CREATE_FLOW_URI: &str = "/create-flow";
const UPDATE_FLOW: &str = "UpdateFlow";
const UPDATE_FLOW_URI: &str = "/update-flow";
const DELETE_FLOW: &str = "DeleteFlow";
const DELETE_FLOW_URI: &str = "/delete-flow";
const DESCRIBE_FLOW: &str = "DescribeFlow";
const DESCRIBE_FLOW_URI: &str = "/describe-flow";
const START_FLOW: &str = "StartFlow";
const START_FLOW_URI: &str = "/start-flow";
const STOP_FLOW: &str = "StopFlow";
const STOP_FLOW_URI: &str = "/stop-flow";
const FLOW_TAG_RESOURCE: &str = "TagResource";
const FLOW_UNTAG_RESOURCE: &str = "UntagResource";
const FLOW_TAGS_URI: &str = "/tags";

/// The query parameter `UntagResource` takes the keys to drop in (`tagKeys`, an `@httpQuery`
/// list, so one parameter per key).
const FLOW_TAG_KEYS_QUERY: &str = "tagKeys";

/// The members a call of that service carries the flow's identity, its ARN, its status and its
/// tag set in, as its own model names them.
const FLOW_NAME_MEMBER: &str = "flowName";
const FLOW_ARN_MEMBER: &str = "flowArn";
const FLOW_STATUS_MEMBER: &str = "flowStatus";
const FLOW_TAGS_MEMBER: &str = "tags";

/// The member `DeleteFlow` takes the opt-in to destroying a flow that is IN USE as
/// ([`delete_appflow_flow`] states why a stack's delete carries it).
const FORCE_DELETE_MEMBER: &str = "forceDelete";

/// The two `FlowStatus` values a declaration can ask a flow to be MOVED to, and the one it
/// cannot (`smithy_query(query="shape", shape="FlowStatus")` names the whole set; the type's own
/// `FlowStatus` property publishes these three).
///
/// `StartFlow` "[a]ctivates an existing flow" and `StopFlow` deactivates one, so those two are
/// the calls that move a flow's status. `Draft` is the status a flow that runs itself is CREATED
/// in and no call of that service returns a flow to, so a declaration stating it reaches no call
/// at all ([`apply_declared_status`]).
const FLOW_STATUS_ACTIVE: &str = "Active";
const FLOW_STATUS_SUSPENDED: &str = "Suspended";

/// The TEXT properties of [`APPFLOW_FLOW`] this arm carries onto `CreateFlow`, with the member
/// each travels as — the type's property names being its members' own, spelled with an
/// upper-case initial, with `KMSArn` the one whose published spelling is not the member's
/// initial-capped name.
const FLOW_TEXT_MEMBERS: &[(&str, &str)] = &[("Description", "description"), ("KMSArn", "kmsArn")];

/// The TEXT members `UpdateFlow` takes of those: that call carries a new description, addressed
/// by the name the flow was created under (`smithy_query(query="operation",
/// operation="UpdateFlow")`). The encryption key is a member of the CREATE alone, which is why a
/// declaration restating it replaces the resource
/// ([`super::template::replacement_properties`]) instead of reaching the update.
const FLOW_UPDATABLE_TEXT_MEMBERS: &[(&str, &str)] = &[("Description", "description")];

/// The DEFINITION properties of the type, with the member each travels as: the five documents
/// that say where a flow reads from, where it writes to, what it does to each record, when it
/// runs and what it catalogues. Every one is a member of `CreateFlow` and of `UpdateFlow` alike,
/// so one table serves both calls; each is converted rather than copied
/// ([`definition_request`]).
const FLOW_DEFINITION_MEMBERS: &[(&str, &str)] = &[
    ("DestinationFlowConfigList", "destinationFlowConfigList"),
    ("MetadataCatalogConfig", "metadataCatalogConfig"),
    ("SourceFlowConfig", "sourceFlowConfig"),
    ("Tasks", "tasks"),
    ("TriggerConfig", "triggerConfig"),
];

/// The property naming the status the declaration asks the flow to be in, which no call that
/// stores a definition carries: it is applied through that service's own `StartFlow` and
/// `StopFlow` ([`apply_declared_status`]).
const FLOW_STATUS_PROPERTY: &str = "FlowStatus";

/// Every property of the type this arm carries, so a declaration stating one outside the set is
/// REFUSED rather than reported as created without it ([`refuse_unmapped_properties`]).
const FLOW_MAPPED_PROPERTIES: &[&str] = &[
    "Description",
    "DestinationFlowConfigList",
    "FlowName",
    "FlowStatus",
    "KMSArn",
    "MetadataCatalogConfig",
    "SourceFlowConfig",
    "Tags",
    "Tasks",
    "TriggerConfig",
];

/// The attribute NAMES an [`APPFLOW_FLOW`] publishes — what the stand-in table reads
/// ([`super::template::published_attribute_names`]).
///
/// Source: the type's own "Return values" section — the ARN Amazon AppFlow minted for the flow,
/// which that service produces, so it is a STAND-IN until [`create_appflow_flow`] has reported
/// what that service really answered.
pub(crate) const FLOW_ATTRIBUTE_NAMES: &[&str] = &[FLOW_ARN_ATTRIBUTE];

/// The attribute of [`FLOW_ATTRIBUTE_NAMES`] that carries that ARN, Amazon AppFlow's own ARN
/// namespace (its model's `awsService.arnNamespace`, which is also its `sigv4Name`) and the
/// resource path a flow's ARN carries before its own name — the form `FlowArn`'s pattern
/// `^arn:aws:appflow:.*:[0-9]+:` admits and that service itself mints.
pub(crate) const FLOW_ARN_ATTRIBUTE: &str = "FlowArn";
pub(crate) const APPFLOW_ARN_NAMESPACE: &str = "appflow";
pub(crate) const FLOW_ARN_PATH: &str = "flow";

/// The scalar properties a read of the flow reports back under the names the type declares, for
/// drift detection: the name it is held under, its description, the key it is encrypted with and
/// the status that service reports it in. A property that is a STRUCTURE or a LIST on the wire
/// (the configurations, the tasks, the trigger) is left out, which is the position every arm
/// whose property is not a scalar is in.
const FLOW_REPORTED_PROPERTIES: &[(&str, &str)] = &[
    ("Description", "description"),
    ("FlowName", FLOW_NAME_MEMBER),
    ("FlowStatus", FLOW_STATUS_MEMBER),
    ("KMSArn", "kmsArn"),
];

/// The property of a source or destination configuration whose own keys are CONNECTOR names, and
/// the two properties of a TASK that are spelled differently from a plain member — the operator,
/// whose keys are connector names too, and the task properties, which the type states as a list
/// of key/value pairs where the member is a map
/// (`smithy_query(query="shape", shape="SourceConnectorProperties,DestinationConnectorProperties,\
/// ConnectorOperator,Task,TaskPropertiesMap")`).
const SOURCE_CONNECTOR_PROPERTIES: &str = "SourceConnectorProperties";
const DESTINATION_CONNECTOR_PROPERTIES: &str = "DestinationConnectorProperties";
const CONNECTOR_OPERATOR_PROPERTY: &str = "ConnectorOperator";
const TASK_PROPERTIES_PROPERTY: &str = "TaskProperties";

/// The members a declared task property's pair travels as, which is how CloudFormation spells a
/// map it publishes as a list.
const TASK_PROPERTY_KEY: &str = "Key";
const TASK_PROPERTY_VALUE: &str = "Value";

/// The trigger property the type states the SCHEDULED settings themselves under, and the member
/// and the nested member they travel as: `TriggerConfig$triggerProperties` is a
/// `TriggerProperties`, whose one member `Scheduled` is the `ScheduledTriggerProperties` the
/// type states directly (`smithy_query(query="shape",
/// shape="TriggerConfig,TriggerProperties")`) — and that member keeps its upper-case initial on
/// the wire.
const TRIGGER_PROPERTIES_PROPERTY: &str = "TriggerProperties";
const TRIGGER_PROPERTIES_MEMBER: &str = "triggerProperties";
const SCHEDULED_MEMBER: &str = "Scheduled";

/// The one scheduled-trigger property whose member is not its initial-lower-cased name: the type
/// publishes `TimeZone` where `ScheduledTriggerProperties$timezone` carries no inner capital
/// (`smithy_query(query="shape", shape="ScheduledTriggerProperties")`).
const TIME_ZONE_PROPERTY: &str = "TimeZone";
const TIMEZONE_MEMBER: &str = "timezone";

/// Create the flow an `AWS::AppFlow::Flow` declares, in Amazon AppFlow — so a client that
/// deployed the stack reads it back through that service's own `DescribeFlow` under the name the
/// stack published and can run it, rather than getting a `ResourceNotFoundException` for a flow
/// nothing created.
///
/// The declared properties ARE `CreateFlow`'s members ([`FLOW_TEXT_MEMBERS`],
/// [`FLOW_DEFINITION_MEMBERS`]), with the name the naming rules settled pushed as `flowName` —
/// this resource's physical id, which is what the type's `Ref` returns — and the declared tags
/// beside the ones CloudFormation gives the resource ([`tags_of`]) as the `TagMap` that call's
/// own `tags` member takes.
///
/// Everything about the flow is the owning service's to decide: the connector profiles the
/// definition names, and the Amazon S3 locations whose bucket policies have to grant it the
/// actions a run takes, are all its own refusals — which fail the resource and roll the stack
/// back rather than publishing a handle for a flow that could never move data.
///
/// What the resource PUBLISHES is read off that create's own answer: the ARN AppFlow minted for
/// the flow.
pub(super) async fn create_appflow_flow(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_unmapped_properties(resource, FLOW_MAPPED_PROPERTIES)?;
    let properties = resource
        .properties
        .as_object()
        .cloned()
        .unwrap_or_else(Map::new);
    let mut request = Map::new();
    copy_members(&properties, FLOW_TEXT_MEMBERS, &mut request);
    push_definition(&properties, &mut request)?;
    request.insert(
        FLOW_NAME_MEMBER.to_string(),
        Value::String(resource.physical_resource_id.clone()),
    );
    let tags = tags_as_map(&tags_of(&resource.properties, propagated));
    if !tags.is_empty() {
        request.insert(FLOW_TAGS_MEMBER.to_string(), Value::Object(tags));
    }
    let answered = call_appflow(
        ctx,
        region,
        CREATE_FLOW,
        CREATE_FLOW_URI,
        Some(&Value::Object(request)),
    )
    .await?;
    apply_declared_status(
        ctx,
        region,
        &resource.physical_resource_id,
        properties.get(FLOW_STATUS_PROPERTY),
        reported_text(&answered, FLOW_STATUS_MEMBER).as_deref(),
    )
    .await?;
    Ok(Created::attributes(reported_flow_attributes(Some(&answered))))
}

/// Apply a CHANGED declaration of the type to the flow the stack already has, through
/// `UpdateFlow` — the one call that re-defines a flow that exists.
///
/// It takes the whole definition — the trigger, the source, the destinations, the tasks and the
/// catalog configuration — with a new description, addressed by the name the flow was created
/// under; the encryption key is fixed when the flow is made, so a declaration restating it
/// replaces the resource rather than reaching here, and the tag set is reconciled through that
/// service's own tagging calls ([`retag_appflow_flow`]).
pub(super) async fn update_appflow_flow(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Created, Refusal> {
    let properties = declared.as_object().cloned().unwrap_or_else(Map::new);
    let mut request = Map::new();
    copy_members(&properties, FLOW_UPDATABLE_TEXT_MEMBERS, &mut request);
    push_definition(&properties, &mut request)?;
    request.insert(
        FLOW_NAME_MEMBER.to_string(),
        Value::String(resource.physical_resource_id.clone()),
    );
    let answered = call_appflow(
        ctx,
        region,
        UPDATE_FLOW,
        UPDATE_FLOW_URI,
        Some(&Value::Object(request)),
    )
    .await?;
    apply_declared_status(
        ctx,
        region,
        &resource.physical_resource_id,
        properties.get(FLOW_STATUS_PROPERTY),
        reported_text(&answered, FLOW_STATUS_MEMBER).as_deref(),
    )
    .await?;
    // What the resource now reports is read off that service's own report of the flow — the
    // update answers only the status — so the published ARN cannot differ by which call last
    // looked at it.
    let reported = read_flow(ctx, region, &resource.physical_resource_id).await?;
    Ok(Created::attributes(reported_flow_attributes(
        reported.as_ref(),
    )))
}

/// Bring the tags of the flow a resource record names to the ones this deployment gives it,
/// through that service's own `TagResource` and `UntagResource`.
///
/// `CreateFlow`'s `tags` map applies to the flow that call creates and to no flow that already
/// exists, and `UpdateFlow` carries no tags at all, so this is where the set a flow is to end up
/// carrying is reconciled: a key outside it is one this deployment no longer gives the resource
/// and is removed, and one in it with another value is re-valued. Where the two already agree
/// nothing is called, which is what makes this safe to ask on every deployment; a flow that
/// service no longer holds has no tags to reconcile.
///
/// Those calls address the resource by its ARN, which is not this resource's physical id (that is
/// the flow's name), so the ARN is read back off the flow itself rather than rebuilt here — the
/// same read that answers the tags the flow currently carries.
pub(super) async fn retag_appflow_flow(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
    propagated: &[(String, String)],
) -> Result<(), Refusal> {
    let Some(flow) = read_flow(ctx, region, &resource.physical_resource_id).await? else {
        return Ok(());
    };
    let Some(arn) = reported_text(&flow, FLOW_ARN_MEMBER) else {
        return Ok(());
    };
    let held = reported_tag_map(&flow, FLOW_TAGS_MEMBER);
    let desired = tags_of(declared, propagated);
    let (added, removed) = tag_delta(&held, &desired);
    if !added.is_empty() {
        let request = Value::Object(
            [(
                FLOW_TAGS_MEMBER.to_string(),
                Value::Object(tags_as_map(&added)),
            )]
            .into_iter()
            .collect(),
        );
        call_appflow(
            ctx,
            region,
            FLOW_TAG_RESOURCE,
            &flow_tags_uri(&arn),
            Some(&request),
        )
        .await?;
    }
    if !removed.is_empty() {
        call_rest_json_named(
            ctx,
            APPFLOW_SIGNING_NAME,
            region,
            FLOW_UNTAG_RESOURCE,
            "DELETE",
            &flow_untag_uri(&arn, &removed),
            None,
        )
        .await?;
    }
    Ok(())
}

/// Delete the flow a stack created, by the name it was created under — this resource's physical
/// id. One Amazon AppFlow no longer holds ([`APPFLOW_NOT_FOUND`], judged on the CODE) is already
/// in the state the delete asks for.
///
/// `forceDelete` IS sent: it indicates "whether Amazon AppFlow should delete the flow, even if
/// the flow is currently in use", and a flow whose trigger is armed is in use — so an unforced
/// delete leaves one behind and tells the caller to deactivate it first. CloudFormation owns the
/// whole lifecycle of a resource it created and is tearing the flow down WITH the locations it
/// transfers between, so there is no caller left to protect from losing it: the stack's delete is
/// the explicit instruction the opt-in stands for, and without it a stack declaring a flow that
/// runs on a trigger could never be deleted at all.
pub(super) async fn delete_appflow_flow(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<(), Refusal> {
    match call_appflow(
        ctx,
        region,
        DELETE_FLOW,
        DELETE_FLOW_URI,
        Some(&serde_json::json!({
            FLOW_NAME_MEMBER: physical_resource_id,
            FORCE_DELETE_MEMBER: true,
        })),
    )
    .await
    {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == APPFLOW_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The flow's configuration as Amazon AppFlow reports it, for drift detection: that service's own
/// read of the flow, by the name the stack published. One it no longer holds was deleted.
pub(super) async fn describe_appflow_flow(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    physical_resource_id: &str,
) -> Result<Option<Value>, Refusal> {
    Ok(read_flow(ctx, region, physical_resource_id)
        .await?
        .map(|flow| reported_as_properties(&flow, FLOW_REPORTED_PROPERTIES)))
}

/// Bring the flow to the `FlowStatus` the declaration states, where the call that just stored its
/// definition left it in another one.
///
/// `StartFlow` activates a flow — for one that runs itself, by arming its trigger — and
/// `StopFlow` deactivates one, so those are the two calls that move a flow's status. A
/// declaration stating the status the flow is ALREADY in reaches no call, which is both what
/// makes this safe to ask on every deployment and what keeps a flow AppFlow stored active from
/// being RUN by a declaration restating that status. `Draft` reaches no call either: it is the
/// status a self-running flow is created in, and that service publishes no call that returns a
/// flow to it.
async fn apply_declared_status(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    flow_name: &str,
    declared: Option<&Value>,
    reported: Option<&str>,
) -> Result<(), Refusal> {
    let Some(declared) = declared.and_then(scalar_text) else {
        return Ok(());
    };
    if reported.is_some_and(|held| held == declared) {
        return Ok(());
    }
    let (operation, uri) = match declared.as_str() {
        FLOW_STATUS_ACTIVE => (START_FLOW, START_FLOW_URI),
        FLOW_STATUS_SUSPENDED => (STOP_FLOW, STOP_FLOW_URI),
        _ => return Ok(()),
    };
    call_appflow(
        ctx,
        region,
        operation,
        uri,
        Some(&serde_json::json!({ FLOW_NAME_MEMBER: flow_name })),
    )
    .await?;
    Ok(())
}

/// The flow record that service holds under `flow_name`, or `None` when it holds none
/// (`ResourceNotFoundException`, judged on the CODE and never on a message, which carries the
/// request's own name).
async fn read_flow(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    flow_name: &str,
) -> Result<Option<Value>, Refusal> {
    match call_appflow(
        ctx,
        region,
        DESCRIBE_FLOW,
        DESCRIBE_FLOW_URI,
        Some(&serde_json::json!({ FLOW_NAME_MEMBER: flow_name })),
    )
    .await
    {
        Ok(answered) => Ok(Some(answered)),
        Err(refusal) if refusal.code == APPFLOW_NOT_FOUND => Ok(None),
        Err(refusal) => Err(refusal),
    }
}

/// The attributes one answer about the flow gives the resource: the ARN that service minted,
/// under every spelling the uniform convention answers a resource's ARN under
/// ([`template::arn_attributes`]) — the type's published `FlowArn` among them — so none is left
/// holding the stand-in the naming rules computed. An answer carrying no ARN gives none, so the
/// resource keeps what those rules computed.
fn reported_flow_attributes(answered: Option<&Value>) -> BTreeMap<String, String> {
    answered
        .and_then(|answered| reported_text(answered, FLOW_ARN_MEMBER))
        .map(|arn| {
            template::arn_attributes(APPFLOW_FLOW, &arn)
                .into_iter()
                .collect()
        })
        .unwrap_or_default()
}

/// Put every DEFINITION property the declaration states onto `request` as the member that call
/// takes, converted out of the type's own spelling ([`definition_request`]).
fn push_definition(
    properties: &Map<String, Value>,
    request: &mut Map<String, Value>,
) -> Result<(), Refusal> {
    for (property, member) in FLOW_DEFINITION_MEMBERS {
        if let Some(declared) = properties.get(*property) {
            request.insert((*member).to_string(), definition_request(property, declared)?);
        }
    }
    Ok(())
}

/// One declared definition property as the member `CreateFlow` and `UpdateFlow` take.
///
/// The usual re-casing ([`camel_cased`]) serves the catalog configuration as it stands, and the
/// three others each have one place where the declaration's spelling is not the member's:
///
/// 1. a SOURCE and a DESTINATION configuration carry a connector-keyed section, whose keys are
///    members that keep their upper-case initial on the wire;
/// 2. a TASK carries such a section too (its operator) and states the task properties as a list
///    of pairs where the member is a MAP;
/// 3. a TRIGGER states the scheduled settings themselves where the member nests them under
///    `Scheduled`.
fn definition_request(property: &str, declared: &Value) -> Result<Value, Refusal> {
    match property {
        "SourceFlowConfig" => flow_config_request(declared, SOURCE_CONNECTOR_PROPERTIES),
        "DestinationFlowConfigList" => {
            let Some(configs) = declared.as_array() else {
                return Ok(declared.clone());
            };
            let mut converted = Vec::with_capacity(configs.len());
            for config in configs {
                converted.push(flow_config_request(config, DESTINATION_CONNECTOR_PROPERTIES)?);
            }
            Ok(Value::Array(converted))
        }
        "Tasks" => {
            let Some(tasks) = declared.as_array() else {
                return Ok(declared.clone());
            };
            let mut converted = Vec::with_capacity(tasks.len());
            for task in tasks {
                converted.push(task_request(task)?);
            }
            Ok(Value::Array(converted))
        }
        "TriggerConfig" => trigger_config_request(declared),
        _ => camel_cased(declared, 0),
    }
}

/// One source or destination configuration as its member: every property initial-lower-cased,
/// with the connector-keyed section `connector_section` names carried through
/// [`connector_keyed`].
fn flow_config_request(declared: &Value, connector_section: &str) -> Result<Value, Refusal> {
    let Some(properties) = declared.as_object() else {
        // A configuration that is not a document at all is carried as it came: the owning
        // operation's own validation is what refuses it, rather than this dropping it.
        return Ok(declared.clone());
    };
    let mut converted = Map::new();
    for (property, value) in properties {
        let value = if property == connector_section {
            connector_keyed(value)?
        } else {
            camel_cased(value, 0)?
        };
        converted.insert(lower_initial(property), value);
    }
    Ok(Value::Object(converted))
}

/// One document whose own keys are CONNECTOR names — `S3`, `Salesforce`, `SAPOData` — which the
/// owning shape spells with an upper-case initial on the wire as well, so those keys are carried
/// through verbatim where lower-casing them would reach members that do not exist. Inside one
/// connector's settings, that connector's own members travel with a lower-case initial like every
/// other member.
fn connector_keyed(declared: &Value) -> Result<Value, Refusal> {
    let Some(connectors) = declared.as_object() else {
        return Ok(declared.clone());
    };
    let mut converted = Map::new();
    for (connector, settings) in connectors {
        converted.insert(connector.clone(), camel_cased(settings, 0)?);
    }
    Ok(Value::Object(converted))
}

/// One declared task as the `Task` structure the member carries: the operator is
/// connector-keyed, the task properties are a map, and every other property is the member of the
/// same name with a lower-case initial.
fn task_request(declared: &Value) -> Result<Value, Refusal> {
    let Some(properties) = declared.as_object() else {
        return Ok(declared.clone());
    };
    let mut converted = Map::new();
    for (property, value) in properties {
        let value = match property.as_str() {
            CONNECTOR_OPERATOR_PROPERTY => connector_keyed(value)?,
            TASK_PROPERTIES_PROPERTY => task_properties_map(value),
            _ => camel_cased(value, 0)?,
        };
        converted.insert(lower_initial(property), value);
    }
    Ok(Value::Object(converted))
}

/// A declared `TaskProperties` — the list of `{Key, Value}` pairs CloudFormation spells the
/// member's `TaskPropertiesMap` as — as that MAP. A pair stating neither half as a scalar is no
/// property and contributes nothing, rather than being sent as an entry with no value.
fn task_properties_map(declared: &Value) -> Value {
    let Some(pairs) = declared.as_array() else {
        return declared.clone();
    };
    let mut properties = Map::new();
    for pair in pairs {
        let Some(key) = pair.get(TASK_PROPERTY_KEY).and_then(scalar_text) else {
            continue;
        };
        let Some(value) = pair.get(TASK_PROPERTY_VALUE).and_then(scalar_text) else {
            continue;
        };
        properties.insert(key, Value::String(value));
    }
    Value::Object(properties)
}

/// One declared `TriggerConfig` as its member: the trigger type initial-lower-cased, and the
/// scheduled settings the type states directly nested under the `Scheduled` member the API's own
/// `TriggerProperties` carries them in.
fn trigger_config_request(declared: &Value) -> Result<Value, Refusal> {
    let Some(properties) = declared.as_object() else {
        return Ok(declared.clone());
    };
    let mut converted = Map::new();
    for (property, value) in properties {
        if property == TRIGGER_PROPERTIES_PROPERTY {
            converted.insert(
                TRIGGER_PROPERTIES_MEMBER.to_string(),
                Value::Object(
                    [(
                        SCHEDULED_MEMBER.to_string(),
                        scheduled_trigger_request(value)?,
                    )]
                    .into_iter()
                    .collect(),
                ),
            );
            continue;
        }
        converted.insert(lower_initial(property), camel_cased(value, 0)?);
    }
    Ok(Value::Object(converted))
}

/// One declared set of scheduled-trigger settings as the `ScheduledTriggerProperties` the
/// `Scheduled` member carries: every property initial-lower-cased but the time zone, whose member
/// carries no inner capital.
fn scheduled_trigger_request(declared: &Value) -> Result<Value, Refusal> {
    let Some(properties) = declared.as_object() else {
        return Ok(declared.clone());
    };
    let mut converted = Map::new();
    for (property, value) in properties {
        let member = if property == TIME_ZONE_PROPERTY {
            TIMEZONE_MEMBER.to_string()
        } else {
            lower_initial(property)
        };
        converted.insert(member, camel_cased(value, 0)?);
    }
    Ok(Value::Object(converted))
}

/// The URI the tagging calls address one flow at (`/tags/{resourceArn}`), with the ARN escaped as
/// a single path segment ([`percent_encoded`]) so its own `:` and `/` address one flow rather
/// than another path.
fn flow_tags_uri(arn: &str) -> String {
    format!("{FLOW_TAGS_URI}/{}", percent_encoded(arn))
}

/// That URI with the keys `UntagResource` is to drop as its `tagKeys` `@httpQuery` list — one
/// parameter per key, which is how a list bound to a query string travels.
fn flow_untag_uri(arn: &str, keys: &[String]) -> String {
    let parameters = keys
        .iter()
        .map(|key| format!("{FLOW_TAG_KEYS_QUERY}={}", percent_encoded(key)))
        .collect::<Vec<_>>()
        .join("&");
    format!("{}?{parameters}", flow_tags_uri(arn))
}

/// Call one Amazon AppFlow operation in process, on the REST-JSON wire that service publishes.
async fn call_appflow(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    operation: &str,
    uri: &str,
    body: Option<&Value>,
) -> Result<Value, Refusal> {
    call_rest_json_named(
        ctx,
        APPFLOW_SIGNING_NAME,
        region,
        operation,
        "POST",
        uri,
        body,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every member either call carries, and every property either reads, is a property the type
    /// publishes — so no arm sends a member for a property a declaration cannot state.
    #[test]
    fn every_carried_member_is_a_mapped_property() {
        for (property, _) in FLOW_TEXT_MEMBERS
            .iter()
            .chain(FLOW_UPDATABLE_TEXT_MEMBERS)
            .chain(FLOW_DEFINITION_MEMBERS)
            .chain(FLOW_REPORTED_PROPERTIES)
        {
            assert!(
                FLOW_MAPPED_PROPERTIES.contains(property),
                "case {property:?}: expected a property of {APPFLOW_FLOW:?}, which carries \
                 {FLOW_MAPPED_PROPERTIES:?}"
            );
        }
        assert!(
            FLOW_MAPPED_PROPERTIES.contains(&FLOW_STATUS_PROPERTY),
            "case {FLOW_STATUS_PROPERTY:?}: expected a property of {APPFLOW_FLOW:?}, which \
             carries {FLOW_MAPPED_PROPERTIES:?}"
        );
    }

    /// A declared source and destination configuration reach the owning API with each kind of key
    /// in the spelling that key takes on the wire: the connector keys verbatim, everything else
    /// initial-lower-cased.
    #[test]
    fn a_declared_location_keeps_the_connector_keys_and_re_cases_the_rest() {
        let source = serde_json::json!({
            "ConnectorType": "S3",
            "SourceConnectorProperties": {
                "S3": {
                    "BucketName": "records-in",
                    "BucketPrefix": "orders",
                    "S3InputFormatConfig": { "S3InputFileType": "JSON" },
                },
            },
        });
        let expected = serde_json::json!({
            "connectorType": "S3",
            "sourceConnectorProperties": {
                "S3": {
                    "bucketName": "records-in",
                    "bucketPrefix": "orders",
                    "s3InputFormatConfig": { "s3InputFileType": "JSON" },
                },
            },
        });
        let converted = definition_request("SourceFlowConfig", &source)
            .expect("the declared configuration is shallow enough to convert");
        assert_eq!(
            converted, expected,
            "case {APPFLOW_FLOW:?} source: expected the request members, got {converted:?}"
        );

        let destinations = serde_json::json!([{
            "ConnectorType": "S3",
            "DestinationConnectorProperties": {
                "S3": {
                    "BucketName": "records-out",
                    "S3OutputFormatConfig": {
                        "FileType": "CSV",
                        "AggregationConfig": { "AggregationType": "None" },
                    },
                },
            },
        }]);
        let expected = serde_json::json!([{
            "connectorType": "S3",
            "destinationConnectorProperties": {
                "S3": {
                    "bucketName": "records-out",
                    "s3OutputFormatConfig": {
                        "fileType": "CSV",
                        "aggregationConfig": { "aggregationType": "None" },
                    },
                },
            },
        }]);
        let converted = definition_request("DestinationFlowConfigList", &destinations)
            .expect("the declared configuration is shallow enough to convert");
        assert_eq!(
            converted, expected,
            "case {APPFLOW_FLOW:?} destinations: expected the request members, got {converted:?}"
        );
    }

    /// A declared task's operator keeps its connector keys and its `TaskProperties` list becomes
    /// the MAP the member is.
    #[test]
    fn a_declared_task_carries_its_properties_as_a_map() {
        let tasks = serde_json::json!([{
            "TaskType": "Map_all",
            "SourceFields": [],
            "ConnectorOperator": { "S3": "NO_OP" },
            "TaskProperties": [
                { "Key": "EXCLUDE_SOURCE_FIELDS_LIST", "Value": "[]" },
                { "Key": "SOURCE_DATA_TYPE" },
            ],
        }]);
        let expected = serde_json::json!([{
            "taskType": "Map_all",
            "sourceFields": [],
            "connectorOperator": { "S3": "NO_OP" },
            "taskProperties": { "EXCLUDE_SOURCE_FIELDS_LIST": "[]" },
        }]);
        let converted = definition_request("Tasks", &tasks)
            .expect("the declared tasks are shallow enough to convert");
        assert_eq!(
            converted, expected,
            "case {APPFLOW_FLOW:?} tasks: expected the request members, got {converted:?}"
        );
    }

    /// A declared trigger's scheduled settings reach the API under the `Scheduled` member, with
    /// the time zone under the member that carries no inner capital.
    #[test]
    fn a_declared_schedule_travels_under_the_scheduled_member() {
        let trigger = serde_json::json!({
            "TriggerType": "Scheduled",
            "TriggerProperties": {
                "ScheduleExpression": "rate(1hours)",
                "DataPullMode": "Incremental",
                "TimeZone": "America/New_York",
                "ScheduleOffset": 60,
            },
        });
        let expected = serde_json::json!({
            "triggerType": "Scheduled",
            "triggerProperties": {
                "Scheduled": {
                    "scheduleExpression": "rate(1hours)",
                    "dataPullMode": "Incremental",
                    "timezone": "America/New_York",
                    "scheduleOffset": 60,
                },
            },
        });
        let converted = definition_request("TriggerConfig", &trigger)
            .expect("the declared trigger is shallow enough to convert");
        assert_eq!(
            converted, expected,
            "case {APPFLOW_FLOW:?} trigger: expected the request members, got {converted:?}"
        );
    }
}
