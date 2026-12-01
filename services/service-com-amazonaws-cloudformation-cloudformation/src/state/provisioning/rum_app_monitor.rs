// SPDX-License-Identifier: CC0-1.0

//! `AWS::RUM::AppMonitor`: the CloudWatch RUM app monitor a stack declares, created in RUM
//! itself.
//!
//! This is the per-type half of provisioning for one resource type, the half
//! [`super::super::provisioner`] holds for every other type this emulator creates; it lives
//! in its own module beside [`super::iot_thing`] for the reason that module records — the
//! catalogue file is far past the length a change to this repository may touch — and is
//! reached through the same seam ([`super::Owner`]).
//!
//! ## Why the app monitor is really created
//!
//! An app monitor is the resource every other RUM call resolves: `GetAppMonitor`,
//! `UpdateAppMonitor`, `DeleteAppMonitor`, the resource-policy and extended-metrics calls
//! each take its NAME, `ListTagsForResource` takes the ARN derived from that name, and the
//! data plane's `PutRumEvents` takes the ID that service minted for it. So a stack that
//! reported a monitor created while nothing created it publishes an id and a name that
//! resolve to nothing: every control-plane read of the deployed monitor answers
//! `ResourceNotFoundException`, its tag read answers the tagging frontend's not-found, and
//! the web client's telemetry for that id is refused. Creating it where it belongs is what
//! makes each of those answers the owning service's own — including the refusal of a second
//! stack declaring a monitor that already exists, which only RUM can give.
//!
//! ## The properties
//!
//! `AWS::RUM::AppMonitor`'s properties are `CreateAppMonitor`'s own members, spelled
//! identically ([`CREATE_MEMBERS`]: `AppMonitorConfiguration`, `CustomEvents`,
//! `CwLogEnabled`, `DeobfuscationConfiguration`, `Domain`, `DomainList`), beside three that
//! are not members of that call:
//!
//! * `Name` — the name the monitor is created UNDER, which is this resource's physical id and
//!   what its `Ref` resolves to. A declaration that names none is created under the
//!   identifier CloudFormation computed for the resource;
//! * `Tags` — the standard CloudFormation tag LIST, which that call takes as the tag MAP
//!   `TagMap` models ([`tag_map`]);
//! * `ResourcePolicy` — the resource-based policy the monitor carries, which is
//!   `PutResourcePolicy`'s own document and so a call of its own ([`put_resource_policy`]).
//!
//! The one return value the type publishes beside `Ref` is `Id`, "the unique ID of the new
//! app monitor", which RUM ASSIGNS: the create answers it, and that is the id the resource
//! publishes rather than the stand-in the naming rules computed.
//!
//! A declared property this arm does not apply is REFUSED rather than dropped
//! ([`refuse_unapplied_properties`]), inside `AppMonitorConfiguration` as well as at the top
//! level: a monitor reported created with less than its declaration asked for is the shallow
//! success this arm exists to avoid.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use super::{
    applicable_tags, call_rest_json, modelled_declaration, percent_encoded, Created,
    ModelledScalar, Readiness, Refusal, Removal,
};
use crate::state::provisioner::tags_of;
use crate::state::StoredResource;

/// The resource type this module provisions.
pub(crate) const RUM_APP_MONITOR: &str = "AWS::RUM::AppMonitor";

/// The SigV4 signing name of the service that owns it, which is what routes the in-process
/// call to RUM's own handlers (that model's `sigv4Name`/`endpointPrefix`,
/// `smithy_query(query="service_info")`). It speaks `restJson1`, so each call is a method and
/// a URI rather than an `X-Amz-Target`.
const RUM_SIGNING_NAME: &str = "rum";

/// The code RUM answers a read, an update or a delete of a monitor it does not hold with
/// (`GetAppMonitor`'s modelled `ResourceNotFoundException`, HTTP 404), which is what says the
/// service no longer holds the resource.
const NOT_FOUND: &str = "ResourceNotFoundException";

/// The code a refusal of this module's own carries for a declaration it cannot act on: the
/// same one the catalogue's arms use for a property this emulator does not apply.
const NOT_IMPLEMENTED: &str = "NotImplemented";

/// The property naming the monitor, which is the name it is created under: a member of the
/// create's body rather than of its URI, but one CloudFormation decides rather than the
/// declaration alone ([`create`]).
const NAME_PROPERTY: &str = "Name";

/// The property carrying the tag list, and the one carrying the resource-based policy: the
/// two the create takes in a form of its own, and the policy in a call of its own.
const TAGS_PROPERTY: &str = "Tags";
const RESOURCE_POLICY_PROPERTY: &str = "ResourcePolicy";

/// The members `ResourcePolicy` publishes, which are `PutResourcePolicy`'s own.
const POLICY_DOCUMENT_MEMBER: &str = "PolicyDocument";
const POLICY_REVISION_ID_MEMBER: &str = "PolicyRevisionId";

/// Every property of the type that IS a member of `CreateAppMonitor`, spelled the same on
/// both sides.
///
/// Source: `CreateAppMonitor`'s member list
/// (`smithy_query(query="operation",operation="CreateAppMonitor")`), intersected with the
/// properties `AWS::RUM::AppMonitor` publishes. `UpdateAppMonitor` takes the same six, which
/// is why a changed declaration of any of them is applied in place ([`update`]).
const CREATE_MEMBERS: &[&str] = &[
    "AppMonitorConfiguration",
    "CustomEvents",
    "CwLogEnabled",
    "DeobfuscationConfiguration",
    "Domain",
    "DomainList",
];

/// Every property `AWS::RUM::AppMonitor` publishes. A declared property this list does not
/// carry is one no call here applies, and is refused rather than dropped.
const APP_MONITOR_PROPERTIES: &[&str] = &[
    "AppMonitorConfiguration",
    "CustomEvents",
    "CwLogEnabled",
    "DeobfuscationConfiguration",
    "Domain",
    "DomainList",
    NAME_PROPERTY,
    RESOURCE_POLICY_PROPERTY,
    TAGS_PROPERTY,
];

/// Every member RUM's own `AppMonitorConfiguration` declares
/// (`smithy_query(query="shape",shape="AppMonitorConfiguration")`). A member of a declared
/// configuration this list does not carry reaches no call here — the extended-metrics
/// destinations a template may state inside it are resources of their own, created by
/// `PutRumMetricsDestination` and `BatchCreateRumMetricDefinitions` rather than by the create
/// — so it is refused rather than dropped.
const CONFIGURATION_MEMBERS: &[&str] = &[
    "AllowCookies",
    "EnableXRay",
    "ExcludedPages",
    "FavoritePages",
    "GuestRoleArn",
    "IdentityPoolId",
    "IncludedPages",
    "SessionSampleRate",
    "Telemetries",
];

/// The `Fn::GetAtt` attribute the type publishes, and the member the create answers it
/// under: "Id: the unique ID of the new app monitor" against `CreateAppMonitorResponse$Id`.
const ID_ATTRIBUTE: &str = "Id";
const ID_MEMBER: &str = "Id";

/// The member a read of a monitor answers the monitor itself under
/// (`GetAppMonitorResponse$AppMonitor`), and the two inside it that report whether a copy of
/// the telemetry is stored in CloudWatch Logs — which is what the `CwLogEnabled` property
/// asks for and the only property the answer reports under another name.
const APP_MONITOR_MEMBER: &str = "AppMonitor";
const DATA_STORAGE_MEMBER: &str = "DataStorage";
const CW_LOG_MEMBER: &str = "CwLog";
const CW_LOG_ENABLED_MEMBER: &str = "CwLogEnabled";

/// What RUM models the members of its create and update as, where that is not text: the two
/// flags and the sampling rate of `AppMonitorConfiguration`, and the flag that turns the
/// CloudWatch Logs copy on.
///
/// Source: `smithy_query(query="shape",shape="AppMonitorConfiguration")` (`AllowCookies` and
/// `EnableXRay` are `Boolean`, `SessionSampleRate` a `double` in 0..1) and
/// `smithy_query(query="operation",operation="CreateAppMonitor")` (`CwLogEnabled` is
/// `Boolean`). Read through the one walk every arm whose owning model types a member as a
/// number or a boolean uses ([`modelled_declaration`]), so a template that quoted one — or
/// fed it through a `Ref` to a `String` parameter — still reaches RUM as the type its model
/// declares.
fn modelled_as(member: &str) -> ModelledScalar {
    match member {
        "AllowCookies" | "CwLogEnabled" | "EnableXRay" => ModelledScalar::Boolean,
        "SessionSampleRate" => ModelledScalar::Number,
        _ => ModelledScalar::AsWritten,
    }
}

/// Create the app monitor an `AWS::RUM::AppMonitor` declares, in RUM itself — so the name and
/// the id the stack publishes are ones that service answers for, and the web client's
/// `PutRumEvents` for that id reaches a monitor that exists.
///
/// `Err` is the owning service's own refusal of the create, which is what the resource fails
/// with: a name the account already holds in the Region, a domain authority outside the
/// pattern RUM models, a configuration it will not take.
pub(super) async fn create(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    propagated: &[(String, String)],
) -> Result<Created, Refusal> {
    refuse_declared_properties(&resource.properties, &resource.resource_type)?;
    let name = resource.physical_resource_id.clone();
    let mut request = declared_members(&resource.properties);
    request.insert(NAME_PROPERTY.to_string(), Value::String(name.clone()));
    // The monitor carries the tags its declaration asks for plus the ones CloudFormation
    // gives the resource, as `CreateAppMonitor`'s own `Tags` map — less the keys in AWS's
    // reserved namespace, which RUM's modelled `TagKey` admits from no caller (its `@pattern`
    // opens `(?!aws:)`), so sending one would fail a deployment over tags CloudFormation
    // added of its own accord.
    let tags = applicable_tags(&tags_of(&resource.properties, propagated));
    if !tags.is_empty() {
        request.insert(TAGS_PROPERTY.to_string(), tag_map(tags));
    }
    let answered = call_rum(
        ctx,
        region,
        "POST",
        APP_MONITOR_URI,
        Some(&Value::Object(request)),
    )
    .await?;
    // The resource-based policy the declaration states is a document on the monitor rather
    // than a member of its create, so it is put once the monitor exists.
    put_resource_policy(ctx, region, &name, &resource.properties).await?;
    // The monitor was created under the name CloudFormation decided, so the computed physical
    // id is the one it answers to; what the create adds is the id RUM minted, which is the
    // type's one published attribute.
    Ok(Created::attributes(published_attributes(&answered)))
}

/// Whether the owning service reports the created monitor ready.
///
/// Nothing is asked, and nothing waits: `CreateAppMonitor` is synchronous and the monitor it
/// answers is in the terminal state RUM reports for one that exists — `GetAppMonitor`
/// resolves it and its data plane accepts `PutRumEvents` at once — so there is no transient
/// state it settles out of.
pub(super) fn ready() -> Readiness {
    Readiness::Ready
}

/// Whether the owning service has finished removing a deleted monitor.
///
/// Nothing is asked: `DeleteAppMonitor` takes the monitor away as it answers, and RUM reports
/// no state a deleted one is still being removed in.
pub(super) fn removal() -> Removal {
    Removal::Gone
}

/// Apply a CHANGED declaration to the monitor the stack already has, through
/// `UpdateAppMonitor` — the call that takes the monitor's own name, so it keeps its identity,
/// its id and its ARN, and nothing is replaced.
///
/// The monitor's NAME is its identity, and a declaration that changes it is a different
/// resource: [`super::super::template`] computes a new physical id for it, so the deployment
/// replaces the monitor rather than reaching here.
///
/// The six properties that call takes are sent as the new declaration states them; the
/// resource-based policy is reconciled beside them, since it is a document of its own
/// ([`put_resource_policy`], and `DeleteResourcePolicy` for a revision that drops it).
pub(super) async fn update(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
    declared: &Value,
) -> Result<Created, Refusal> {
    // The DECLARED document, not the record's: by the time this is reached the resource
    // carries the properties it was CREATED with, so a property the new declaration
    // introduces is only in `declared`.
    refuse_declared_properties(declared, &resource.resource_type)?;
    let name = resource.physical_resource_id.clone();
    call_rum(
        ctx,
        region,
        "PATCH",
        &monitor_uri(&name),
        Some(&Value::Object(declared_members(declared))),
    )
    .await?;
    if declared.get(RESOURCE_POLICY_PROPERTY).is_some() {
        put_resource_policy(ctx, region, &name, declared).await?;
    } else if resource.properties.get(RESOURCE_POLICY_PROPERTY).is_some() {
        // The revision in force states no policy where the one before it did, so the document
        // CloudFormation put is taken off the monitor rather than left behind.
        delete_resource_policy(ctx, region, &name).await?;
    }
    // `UpdateAppMonitor` answers no members at all, so the id the type publishes is the one
    // the monitor still holds, read back off the monitor that now exists.
    let described = read_monitor(ctx, region, &name).await?;
    Ok(Created::attributes(published_attributes(
        described.get(APP_MONITOR_MEMBER).unwrap_or(&Value::Null),
    )))
}

/// Delete the app monitor a stack created, addressed by the name it was created under.
///
/// Every refusal is the owning service's own, which is the point of deleting it there; a
/// monitor that service no longer holds is already in the state the delete asks for, judged
/// on the CODE and never on a message.
pub(super) async fn delete(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<(), Refusal> {
    match call_rum(
        ctx,
        region,
        "DELETE",
        &monitor_uri(&resource.physical_resource_id),
        None,
    )
    .await
    {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The monitor's configuration as the owning service reports it, for drift detection.
///
/// `GetAppMonitor` answers the monitor's own structure, whose members are the very ones the
/// type declares its properties with, so the answer maps onto the property vocabulary one for
/// one — except the CloudWatch Logs copy, which the answer reports inside `DataStorage.CwLog`
/// where the property is the flag that asked for it. A monitor the owning service no longer
/// holds was deleted ([`NOT_FOUND`]).
pub(super) async fn actual_configuration(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    resource: &StoredResource,
) -> Result<Option<Value>, Refusal> {
    let described = match read_monitor(ctx, region, &resource.physical_resource_id).await {
        Ok(described) => described,
        Err(refusal) if refusal.code == NOT_FOUND => return Ok(None),
        Err(refusal) => return Err(refusal),
    };
    let Some(monitor) = described.get(APP_MONITOR_MEMBER) else {
        return Ok(None);
    };
    let mut configuration = Map::new();
    for property in CREATE_MEMBERS.iter().chain([&NAME_PROPERTY]) {
        if let Some(value) = monitor.get(*property) {
            configuration.insert((*property).to_string(), value.clone());
        }
    }
    if let Some(enabled) = monitor
        .get(DATA_STORAGE_MEMBER)
        .and_then(|storage| storage.get(CW_LOG_MEMBER))
        .and_then(|log| log.get(CW_LOG_ENABLED_MEMBER))
    {
        configuration.insert(CW_LOG_ENABLED_MEMBER.to_string(), enabled.clone());
    }
    Ok(Some(Value::Object(configuration)))
}

/// The members of the create and the update a declaration states, read as the types RUM
/// models them as ([`modelled_as`]): the property and the member are the same name, so every
/// value goes through as the template wrote it.
fn declared_members(properties: &Value) -> Map<String, Value> {
    let mut request = Map::new();
    for property in CREATE_MEMBERS {
        let Some(value) = properties.get(*property).filter(|value| !value.is_null()) else {
            continue;
        };
        request.insert(
            (*property).to_string(),
            modelled_declaration(property, value, &modelled_as),
        );
    }
    request
}

/// A CloudFormation tag list as `TagMap` takes it: the key-value pairs as the map's own
/// entries, which is the one form RUM's create accepts a tag set in.
fn tag_map(tags: Vec<(String, String)>) -> Value {
    Value::Object(
        tags.into_iter()
            .map(|(key, value)| (key, Value::String(value)))
            .collect(),
    )
}

/// Put the resource-based policy a declaration states on the monitor `name`, through
/// `PutResourcePolicy` — the call that owns that document. A declaration stating none asks for
/// no policy at all, so nothing is called for it.
async fn put_resource_policy(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    name: &str,
    properties: &Value,
) -> Result<(), Refusal> {
    let Some(policy) = properties.get(RESOURCE_POLICY_PROPERTY) else {
        return Ok(());
    };
    let mut request = Map::new();
    for member in [POLICY_DOCUMENT_MEMBER, POLICY_REVISION_ID_MEMBER] {
        if let Some(value) = policy.get(member).filter(|value| !value.is_null()) {
            request.insert(member.to_string(), value.clone());
        }
    }
    call_rum(
        ctx,
        region,
        "PUT",
        &policy_uri(name),
        Some(&Value::Object(request)),
    )
    .await
    .map(|_| ())
}

/// Take the policy CloudFormation put off the monitor `name`, through `DeleteResourcePolicy`.
/// A monitor that carries none is already in the state asked for, judged on the CODE.
async fn delete_resource_policy(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    name: &str,
) -> Result<(), Refusal> {
    match call_rum(ctx, region, "DELETE", &policy_uri(name), None).await {
        Ok(_) => Ok(()),
        Err(refusal) if refusal.code == POLICY_NOT_FOUND => Ok(()),
        Err(refusal) => Err(refusal),
    }
}

/// The code RUM answers a policy read or delete on a monitor that carries none with
/// (`GetResourcePolicy`'s modelled `PolicyNotFoundException`, HTTP 404).
const POLICY_NOT_FOUND: &str = "PolicyNotFoundException";

/// The attributes the type publishes, read off whatever RUM answered about the monitor: the
/// id that service minted for it.
fn published_attributes(answered: &Value) -> BTreeMap<String, String> {
    let mut attributes = BTreeMap::new();
    if let Some(id) = answered
        .get(ID_MEMBER)
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
    {
        attributes.insert(ID_ATTRIBUTE.to_string(), id.to_string());
    }
    attributes
}

/// `GetAppMonitor` for `name`.
async fn read_monitor(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    name: &str,
) -> Result<Value, Refusal> {
    call_rum(ctx, region, "GET", &monitor_uri(name), None).await
}

/// The URI `CreateAppMonitor` is bound to (`POST /appmonitor`, that model's own `http`
/// binding), which takes the monitor's name in its BODY rather than in the path.
const APP_MONITOR_URI: &str = "/appmonitor";

/// The URI the per-monitor operations are bound to (`/appmonitor/{Name}`), with the name
/// written as ONE path segment so a name outside the modelled pattern is refused by that
/// operation's own validation instead of addressing a different one.
fn monitor_uri(name: &str) -> String {
    format!("{APP_MONITOR_URI}/{}", percent_encoded(name))
}

/// The URI the resource-policy operations are bound to (`/appmonitor/{Name}/policy`).
fn policy_uri(name: &str) -> String {
    format!("{}/policy", monitor_uri(name))
}

/// The declaration's properties, and the members of its `AppMonitorConfiguration`, held to
/// what this arm applies.
fn refuse_declared_properties(properties: &Value, resource_type: &str) -> Result<(), Refusal> {
    refuse_unapplied_properties(properties, resource_type, APP_MONITOR_PROPERTIES)?;
    if let Some(declared) = properties.get("AppMonitorConfiguration") {
        refuse_unapplied_properties(
            declared,
            &format!("{resource_type}'s AppMonitorConfiguration"),
            CONFIGURATION_MEMBERS,
        )?;
    }
    Ok(())
}

/// The refusal for a declared property this module does not apply, naming which property it
/// was: refusing is what keeps a monitor from being reported as created — or as updated —
/// with less than its declaration asked for.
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

/// Call one RUM operation on the REST-JSON wire its model declares.
async fn call_rum(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    method: &'static str,
    uri: &str,
    body: Option<&Value>,
) -> Result<Value, Refusal> {
    call_rest_json(ctx, RUM_SIGNING_NAME, region, method, uri, body).await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The declared properties reach `CreateAppMonitor` under that call's own member names —
    /// which are the property names — with a flag and a rate a template quoted read as the
    /// types RUM models them as, and with the name and the tags left to the halves that own
    /// them.
    #[test]
    fn the_declared_properties_are_carried_as_the_api_models_them() {
        let declared = serde_json::json!({
            "Name": "a-monitor",
            "Domain": "example.com",
            "CwLogEnabled": "true",
            "AppMonitorConfiguration": {
                "AllowCookies": "TRUE",
                "SessionSampleRate": "0.5",
                "Telemetries": ["errors", "performance"],
            },
            "Tags": [{"Key": "Owner", "Value": "web"}],
        });
        let carried = Value::Object(declared_members(&declared));
        let expected = serde_json::json!({
            "Domain": "example.com",
            "CwLogEnabled": true,
            "AppMonitorConfiguration": {
                "AllowCookies": true,
                "SessionSampleRate": 0.5,
                "Telemetries": ["errors", "performance"],
            },
        });
        assert_eq!(
            carried, expected,
            "case \"a quoted flag and rate\": expected {expected}, got {carried}"
        );
    }

    /// A whole sampling rate stays the number it names, and a value that names no number at
    /// all travels as written — the owning service's own validation is what judges that one.
    #[test]
    fn a_rate_that_names_no_number_travels_as_written() {
        let cases: &[(&str, Value, Value)] = &[
            (
                "the whole rate a template writes unquoted",
                serde_json::json!({"AppMonitorConfiguration": {"SessionSampleRate": 1}}),
                serde_json::json!({"AppMonitorConfiguration": {"SessionSampleRate": 1}}),
            ),
            (
                "a rate that names no number",
                serde_json::json!({"AppMonitorConfiguration": {"SessionSampleRate": "all"}}),
                serde_json::json!({"AppMonitorConfiguration": {"SessionSampleRate": "all"}}),
            ),
        ];
        for (case, declared, expected) in cases {
            let carried = Value::Object(declared_members(declared));
            assert_eq!(
                &carried, expected,
                "case {case:?}: expected {expected}, got {carried}"
            );
        }
    }

    /// The tag set reaches the create as the MAP its model takes, carrying the declaration's
    /// own tags and the ones CloudFormation propagates — and never a key in the reserved
    /// namespace, which RUM's modelled `TagKey` admits from no caller.
    #[test]
    fn the_tag_set_reaches_the_create_as_the_map_the_model_takes() {
        let declared = serde_json::json!({"Tags": [{"Key": "Owner", "Value": "web"}]});
        let propagated = vec![
            ("Stage".to_string(), "beta".to_string()),
            (
                "aws:cloudformation:logical-id".to_string(),
                "Monitor".to_string(),
            ),
        ];
        let carried = tag_map(applicable_tags(&tags_of(&declared, &propagated)));
        let expected = serde_json::json!({"Owner": "web", "Stage": "beta"});
        assert_eq!(
            carried, expected,
            "case \"a declaration beside the propagated tags\": expected {expected}, got {carried}"
        );
    }

    /// The URIs are the model's own bindings with the name as ONE path segment, so a name
    /// carrying a character that is structure in a URI cannot address another operation.
    #[test]
    fn the_uris_carry_the_name_as_one_segment() {
        let cases: &[(&str, &str, &str, &str)] = &[
            (
                "an ordinary name",
                "a-monitor",
                "/appmonitor/a-monitor",
                "/appmonitor/a-monitor/policy",
            ),
            (
                "a name with a slash",
                "a/b",
                "/appmonitor/a%2Fb",
                "/appmonitor/a%2Fb/policy",
            ),
        ];
        for (case, name, monitor, policy) in cases {
            assert_eq!(
                monitor_uri(name),
                *monitor,
                "case {case:?}: expected the monitor URI {monitor:?}"
            );
            assert_eq!(
                policy_uri(name),
                *policy,
                "case {case:?}: expected the policy URI {policy:?}"
            );
        }
    }

    /// The id the owning service minted is the type's published attribute, and an answer
    /// carrying none publishes none rather than an empty one.
    #[test]
    fn the_minted_id_is_the_published_attribute() {
        let answered = serde_json::json!({"Id": "11111111-2222-4333-8444-555555555555"});
        let published = published_attributes(&answered);
        assert_eq!(
            published.get(ID_ATTRIBUTE).map(String::as_str),
            Some("11111111-2222-4333-8444-555555555555"),
            "case \"an answered id\": expected it to be the Id attribute, got {published:?}"
        );
        let silent = published_attributes(&serde_json::json!({"Name": "a-monitor"}));
        assert!(
            silent.is_empty(),
            "case \"an answer carrying no id\": expected no attribute, got {silent:?}"
        );
    }

    /// Every property the type publishes is applied; one no call here carries is refused,
    /// naming it — inside the `AppMonitorConfiguration` as well as at the top level, where the
    /// extended-metrics destinations a template may state are resources of their own.
    #[test]
    fn an_unapplied_property_is_refused() {
        let declared = serde_json::json!({
            "Name": "a-monitor",
            "Domain": "example.com",
            "DomainList": ["example.com"],
            "CwLogEnabled": true,
            "CustomEvents": {"Status": "ENABLED"},
            "DeobfuscationConfiguration": {"JavaScriptSourceMaps": {"Status": "DISABLED"}},
            "AppMonitorConfiguration": {"AllowCookies": true, "SessionSampleRate": 1},
            "ResourcePolicy": {"PolicyDocument": "{}"},
            "Tags": [],
        });
        assert!(
            refuse_declared_properties(&declared, RUM_APP_MONITOR).is_ok(),
            "case \"every published property\": expected it to be applied, got a refusal"
        );
        let cases: &[(&str, Value, &str)] = &[
            (
                "a property no call carries",
                serde_json::json!({"Name": "a-monitor", "Unheard": 1}),
                "Unheard",
            ),
            (
                "a configuration member no call carries",
                serde_json::json!({
                    "AppMonitorConfiguration": {"MetricDestinations": [{"Destination": "CloudWatch"}]},
                }),
                "MetricDestinations",
            ),
        ];
        for (case, declared, named) in cases {
            let refusal = refuse_declared_properties(declared, RUM_APP_MONITOR)
                .expect_err(&format!("case {case:?}: expected a refusal"));
            assert!(
                refusal.message.contains(named),
                "case {case:?}: expected the refusal to name {named:?}, got {:?}",
                refusal.message
            );
        }
    }
}
