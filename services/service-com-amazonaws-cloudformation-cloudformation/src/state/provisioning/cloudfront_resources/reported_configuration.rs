// SPDX-License-Identifier: CC0-1.0

//! What Amazon CloudFront reports a stack's resource to BE now — the ACTUAL side of the
//! comparison drift detection carries out ([`crate::state::drift`]).
//!
//! ## The rule
//!
//! A drift check "compares the actual configuration of the resource with its expected template
//! configuration", and the actual configuration is whatever the OWNING service reports for the
//! resource now. So every resource whose owning service serves a read of the configuration the
//! template declared is compared against that read, and an out-of-band change to it is reported
//! `MODIFIED` with one `PropertyDifference` per leaf the two sides disagree about. A resource
//! nothing is read for is `NOT_CHECKED` — a check that never happened, which is a different
//! answer from one that found nothing changed.
//!
//! ## Which CloudFront types are read here
//!
//! The ones a template declares as ONE configuration structure that is also the very document
//! CloudFront's own configuration read answers: a cache policy, an origin request policy, a
//! public key, a key group and a legacy origin access identity
//! ([`super::policy_and_key_resources`]), and an origin access control. For each of them the
//! property the type publishes IS the element the read answers, and below that element the
//! template's spelling and the API's are the same vocabulary, so the read is the resource's
//! declared configuration without anything being assumed about it.
//!
//! A DISTRIBUTION is not read here: the template's spelling of a `DistributionConfig` and the
//! API's part company structurally (a sibling member the API nests, a `{Quantity, Items}`
//! container the template writes as the list alone, an `Enabled` the template states by
//! declaring the member at all — [`super`] is where that correspondence lives), so reading one
//! back would report differences nobody made. The same holds for the types whose declaration
//! is not a configuration document at all — a key value store, a function, a connection
//! function or group, a monitoring subscription, a VPC origin, a real-time log configuration
//! and a trust store — which are left as checks this emulator does not make rather than
//! compared against a document assembled here.
//!
//! ## How the answered document is read
//!
//! The answer is XML, read by the one XML reading this tree holds
//! (`service_common::xml_document`), so an element with text is that text, an element with
//! children is the object of those children, and a repeated name is the array the protocol
//! means by repeating it. One inversion is applied on top of it: CloudFront's model wraps every
//! list in a `{Quantity, Items}` container whose `Items` element holds one element per member,
//! while a template declares the LIST alone — so an `Items` element is read as the ARRAY of
//! what its children carry, which is the shape the declaration wrote.

use serde_json::{Map, Value};

use super::{Refusal, StoredResource};

/// The configuration CloudFront reports for `resource` now, under the property names its type
/// publishes, or `None` for a resource CloudFront no longer holds (judged on the error CODE
/// its read answered, never on a message).
///
/// `Err` carrying [`super::NOT_IMPLEMENTED`] is a type no read here reports, which is the
/// convention every per-type arm answers a check this emulator does not make in
/// ([`crate::state::drift`]).
pub(super) async fn actual_configuration(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    kind: super::Kind,
    resource: &StoredResource,
) -> Result<Option<Value>, Refusal> {
    match kind {
        super::Kind::PolicyOrKey(kind) => {
            let (property, path, not_found) =
                super::policy_and_key_resources::reported_configuration_read(
                    kind,
                    &resource.physical_resource_id,
                );
            read_configuration(ctx, region, &path, property, not_found, resource).await
        }
        super::Kind::OriginAccessControl => {
            read_configuration(
                ctx,
                region,
                &super::origin_access_control_config_path(&resource.physical_resource_id),
                ORIGIN_ACCESS_CONTROL_CONFIG,
                super::NO_SUCH_ORIGIN_ACCESS_CONTROL,
                resource,
            )
            .await
        }
        _ => Err(unread_configuration(&resource.resource_type)),
    }
}

/// The property an `AWS::CloudFront::OriginAccessControl` publishes, which is also the element
/// `GetOriginAccessControlConfig` answers with.
const ORIGIN_ACCESS_CONTROL_CONFIG: &str = "OriginAccessControlConfig";

/// One configuration read: the document CloudFront answers at `path`, as the one property
/// `property` the type publishes it under.
///
/// A read refused with `not_found` is CloudFront answering that it no longer holds the
/// resource, which is the resource having been deleted; every other REFUSAL is that service's
/// own and travels as it is, so a check it stopped is reported as the detection failing rather
/// than as a resource in sync. An answer that carries no such configuration document at all is
/// a different outcome again: nothing about the resource was established, which is the check
/// not having been made ([`unreadable_answer`]).
///
/// `resource` is the stack's record of the resource, whose declaration says what TYPE each
/// property of it has ([`typed_as_declared`]).
async fn read_configuration(
    ctx: &smithy_server_runtime::OperationContext<'_>,
    region: &str,
    path: &str,
    property: &str,
    not_found: &str,
    resource: &StoredResource,
) -> Result<Option<Value>, Refusal> {
    let answered = match super::call_cloudfront(ctx, region, "GET", path, None, None).await {
        Ok(answered) => answered,
        Err(refusal) if refusal.code == not_found => return Ok(None),
        Err(refusal) => return Err(refusal),
    };
    let Some(configuration) = configuration_document(&answered, property) else {
        // The read answered, but not with the configuration element the operation's payload
        // is bound to, so nothing about the resource was established here.
        return Err(unreadable_answer(property));
    };
    let declared = resource.properties.get(property).cloned().unwrap_or(Value::Null);
    let configuration = typed_as_declared(&declared, configuration);
    let mut properties = Map::new();
    properties.insert(property.to_string(), configuration);
    Ok(Some(Value::Object(properties)))
}

/// The `element` document of `answered`, as the JSON document the template's property vocabulary
/// states it in, or `None` when the answer carries no such element.
fn configuration_document(answered: &str, element: &str) -> Option<Value> {
    let root = ::service_common::xml_document::read(answered.as_bytes()).ok()?;
    if root.name != element {
        return None;
    }
    Some(unwrapped(&::service_common::xml_document::as_value(&root)))
}

/// The member a `{Quantity, Items}` container carries its members in, which a template declares
/// as the list alone.
const ITEMS_MEMBER: &str = "Items";

/// The member a `{Quantity, Items}` container states its length in, which a template states by
/// the length of the list it wrote.
const QUANTITY_MEMBER: &str = "Quantity";

/// `value` with CloudFront's list containers read as the lists a declaration writes.
///
/// Two readings, which are the inverse of the two the request side applies ([`super`]): an
/// `Items` element is the ARRAY of what its elements carry, and a container that is nothing but
/// a `{Quantity, Items}` pair IS that array — "where CloudFront's model wraps a list in a
/// `{Quantity, Items}` container, the template declares the LIST alone".
///
/// A list of ONE member is an object rather than an array in the document the reader built — a
/// name is repeated only where there are two of it — so a single member is read as the
/// one-element array it stands for, and a container the answer reports with no `Items` at all
/// is the empty list.
fn unwrapped(value: &Value) -> Value {
    match value {
        Value::Object(members) => {
            let mut read = Map::new();
            for (member, held) in members {
                let held = unwrapped(held);
                read.insert(
                    member.clone(),
                    if member == ITEMS_MEMBER {
                        items_array(held)
                    } else {
                        held
                    },
                );
            }
            wrapped_list(read)
        }
        Value::Array(elements) => Value::Array(elements.iter().map(unwrapped).collect()),
        other => other.clone(),
    }
}

/// The LIST a `{Quantity, Items}` container stands for, or the object itself for a structure
/// that is no such container.
///
/// A container carries nothing but those two members — the length and the elements — so a
/// structure with a member beside them is a structure of its own and is left as it is.
fn wrapped_list(members: Map<String, Value>) -> Value {
    let container = members
        .keys()
        .all(|member| member == QUANTITY_MEMBER || member == ITEMS_MEMBER)
        && members.contains_key(QUANTITY_MEMBER);
    if !container {
        return Value::Object(members);
    }
    match members.get(ITEMS_MEMBER) {
        Some(items) => items.clone(),
        // A container stating a length and carrying no element at all is the empty list.
        None => Value::Array(Vec::new()),
    }
}

/// The members one `Items` element holds, as the array they stand for: the elements of its one
/// repeated child, whatever that child is named.
fn items_array(items: Value) -> Value {
    match items {
        // One element per member, already read as the array the repeated name stands for.
        Value::Object(members) => {
            let mut held: Vec<Value> = Vec::new();
            for value in members.into_values() {
                match value {
                    Value::Array(values) => held.extend(values),
                    single => held.push(single),
                }
            }
            Value::Array(held)
        }
        // An `Items` element the answer wrote empty holds no member at all.
        Value::String(text) if text.is_empty() => Value::Array(Vec::new()),
        other => other,
    }
}

/// `reported` in the TYPES the resource's properties have, which the declaration of those
/// properties states.
///
/// An XML document carries every value as text, and the reported configuration is "a JSON
/// structure that contains the actual property values of the stack resource" — the same
/// structure the EXPECTED one is reported as, where a property the template wrote as a number
/// or a boolean is that number or that boolean. So a leaf the declaration types that way, whose
/// reported text is a value of that type, is reported as that type: the live value IS that
/// number, and the text is only how the answering service's wire carries it. A leaf no
/// declaration types, and one whose reported text is no value of the declared type, stays
/// exactly the text the answer carried.
fn typed_as_declared(declared: &Value, reported: Value) -> Value {
    match (declared, reported) {
        (Value::Object(declared), Value::Object(reported)) => {
            let mut typed = Map::new();
            for (member, held) in reported {
                let declared = declared.get(&member).unwrap_or(&Value::Null);
                typed.insert(member, typed_as_declared(declared, held));
            }
            Value::Object(typed)
        }
        (Value::Array(declared), Value::Array(reported)) => Value::Array(
            reported
                .into_iter()
                .enumerate()
                .map(|(index, held)| {
                    // A list the template declares has one kind of element, so an element
                    // past the declared ones is typed by the first of them.
                    let declared = declared.get(index).or_else(|| declared.first());
                    typed_as_declared(declared.unwrap_or(&Value::Null), held)
                })
                .collect(),
        ),
        (declared, Value::String(text)) => match declared {
            Value::Number(_) => ::serde_json::from_str::<Value>(&text)
                .ok()
                .filter(Value::is_number)
                .unwrap_or(Value::String(text)),
            Value::Bool(_) => match text.as_str() {
                "true" => Value::Bool(true),
                "false" => Value::Bool(false),
                _ => Value::String(text),
            },
            _ => Value::String(text),
        },
        (_, reported) => reported,
    }
}

/// The refusal that says no read here reports a type's configuration, so nothing was asked of
/// any service for such a resource.
fn unread_configuration(resource_type: &str) -> Refusal {    Refusal {
        code: super::NOT_IMPLEMENTED.to_string(),
        message: format!(
            "this emulator does not read the configuration of a {resource_type} back for \
             drift detection"
        ),
    }
}

/// The refusal that says a configuration read answered something other than the configuration
/// element it is bound to: nothing about the resource was established, so the check was not
/// made — which is the same answer a type no read here reports gets
/// ([`unread_configuration`]), rather than the detection having FAILED on a refusal.
fn unreadable_answer(property: &str) -> Refusal {
    Refusal {
        code: super::NOT_IMPLEMENTED.to_string(),
        message: format!("the configuration read answered no {property} document"),
    }
}
