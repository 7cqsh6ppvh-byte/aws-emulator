// SPDX-License-Identifier: CC0-1.0

//! The small readers the per-type table's rows share: one family's stand-in attribute rows,
//! the ARN path of a nested resource, and the fallback a declared value is read with.
//!
//! One concern of [`super`], split out so that file stays inside the line bound this project
//! holds a file to.

use super::*;

/// The stand-in attributes one Amazon Redshift Serverless resource publishes before the owning
/// service has made it: every attribute the type publishes, each a value only that service can
/// produce ([`service_assigned_document`]) except `own_name`, the one that carries the
/// resource's own name — which IS the name the declaration asked for.
///
/// Written once for the three types, so no two of them stand in for the same kind of value
/// differently; `super::provisioning` re-points each at what the owning service really
/// answered.
pub(super) fn redshift_serverless_attributes(
    name: &str,
    published: &[&str],
    own_name: &str,
) -> BTreeMap<String, String> {
    published
        .iter()
        .map(|attribute| {
            let value = match *attribute == own_name {
                true => name.to_string(),
                false => service_assigned_document(name, attribute),
            };
            ((*attribute).to_string(), value)
        })
        .collect()
}

/// The RESOURCE PATH of the ARN one of the three NAMED `AWS::MediaPackageV2::*` types
/// publishes: the hierarchy of names that service addresses the resource by, under the
/// segments its own `@http` bindings nest them in
/// (`channelGroup/<group>/channel/<channel>/originEndpoint/<endpoint>`).
///
/// The resource's OWN name is its physical name, which the naming rules already computed from
/// the declaration or generated for it; each PARENT is the property the declaration names it
/// by, evaluated through the template's intrinsics so `ChannelGroupName: !Ref GroupName` is
/// the group. A declaration naming no parent falls back to the resource's own name: that
/// declaration addresses no resource at all, and the create is what refuses it
/// ([`crate::state::provisioner::mediapackagev2_resources`]).
pub(super) fn mediapackagev2_arn_path(
    resource_type: &str,
    properties: &Value,
    name: &str,
    scope: &Scope<'_>,
    budget: &mut Budget,
) -> String {
    let group = match resource_type == MEDIAPACKAGEV2_CHANNEL_GROUP {
        true => name.to_string(),
        false => declared_or(
            properties,
            mediapackagev2::CHANNEL_GROUP_NAME_PROPERTY,
            name,
            scope,
            budget,
        ),
    };
    let mut path = format!("{}/{group}", mediapackagev2::CHANNEL_GROUP_SEGMENT);
    if resource_type == MEDIAPACKAGEV2_CHANNEL_GROUP {
        return path;
    }
    let channel = match resource_type == MEDIAPACKAGEV2_CHANNEL {
        true => name.to_string(),
        false => declared_or(
            properties,
            mediapackagev2::CHANNEL_NAME_PROPERTY,
            name,
            scope,
            budget,
        ),
    };
    path.push_str(&format!("/{}/{channel}", mediapackagev2::CHANNEL_SEGMENT));
    if resource_type == MEDIAPACKAGEV2_CHANNEL {
        return path;
    }
    path.push_str(&format!(
        "/{}/{name}",
        mediapackagev2::ORIGIN_ENDPOINT_SEGMENT
    ));
    path
}

/// One property of a declaration as the text it resolves to through the template's
/// intrinsics, or `fallback` where the declaration states it as nothing.
pub(super) fn declared_or(
    properties: &Value,
    property: &str,
    fallback: &str,
    scope: &Scope<'_>,
    budget: &mut Budget,
) -> String {
    properties
        .get(property)
        .and_then(|value| text(value, scope, 0, budget))
        .filter(|declared| !declared.is_empty())
        .unwrap_or_else(|| fallback.to_string())
}
