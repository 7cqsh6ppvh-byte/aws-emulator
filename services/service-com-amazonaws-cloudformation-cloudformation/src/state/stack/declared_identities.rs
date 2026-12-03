// SPDX-License-Identifier: CC0-1.0

//! The identity a resource's own DECLARATION states, and the attributes a record publishes
//! straight from it.
//!
//! ## The rule this module implements
//!
//! A deployment that deploys a template again has to decide, per declaration, WHICH resource
//! that declaration means and what the record of it publishes. Two readings of the
//! declaration answer both: the NAME it asks for ([`declared_name`]), which is what says a
//! renamed resource is a different one for a type whose identifier the owning service assigns;
//! and the attributes the declaration itself states ([`published_from_a_declared_property`]),
//! which a revision recomputes from the document it is deploying. Every OTHER attribute a
//! record carries is one no rule here can recompute — an identifier, an ARN, an endpoint or a
//! version the owning service assigned — so a re-deploy carries those forward from the record
//! in force ([`adopt_identities_in_force`]), which is what keeps a deployment from reporting a
//! resource under an identity nothing ever created.
//!
//! One module for that one concern, so the readings of a declaration's identity live together
//! rather than beside the stack's own status bookkeeping.

use super::*;

/// The `Name` a resource's own declaration asks for, if it declares one — read through
/// [`template::name_property_candidates`], the one list of the properties a type takes its
/// name from, so this comparison and the deployment's own naming cannot disagree.
///
/// For a type whose identifier the OWNING SERVICE assigns, the declaration no longer
/// carries that identifier, so the name it asks for is what is left to say WHICH resource
/// a re-deploy means: AWS replaces such a resource when the template renames it, while a
/// declaration that names none leaves the name to CloudFormation and so still means the
/// same resource on the next deployment. Read off the evaluated properties, never off the
/// physical id, which for such a type is what the owning service minted.
pub(crate) fn declared_name(resource: &StoredResource) -> Option<String> {
    template::name_property_candidates(&resource.resource_type)
        .into_iter()
        .find_map(|property| {
            resource
                .properties
                .get(&property)
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned)
        })
}

/// The attributes a record publishes STRAIGHT FROM its own declaration: the attribute names
/// the resource also declares a property for, whose stated value is exactly what the record
/// publishes under that name.
///
/// Several types publish a declared property back as a return value — a parameter's `Value`
/// and `Type`, a queue's `QueueName` — and such an attribute is a function of the template:
/// the deployment computes it from the declaration it is deploying
/// ([`template::published_attribute_names`] catalogues what each type publishes), so a
/// revision that states the property differently publishes the new value. Every other
/// attribute a record carries is one no rule here can recompute — an identifier, ARN,
/// endpoint or version the OWNING SERVICE assigned — which is why a re-deploy carries those
/// forward from the record in force instead ([`adopt_identities_in_force`],
/// [`provisioning::reconcile`]).
///
/// A declared value is read as the one text its scalar spells, through the crate's single
/// reading of that ([`super::scalar_text`]), so what this compares and what a deployment
/// really sends the owning service cannot disagree.
pub(crate) fn published_from_a_declared_property(resource: &StoredResource) -> BTreeSet<String> {
    resource
        .attributes
        .iter()
        .filter(|(name, published)| {
            resource
                .properties
                .get(name.as_str())
                .and_then(super::scalar_text)
                .as_ref()
                == Some(*published)
        })
        .map(|(name, _)| name.clone())
        .collect()
}

/// How many times a deployment takes over the identities in force and resolves its
/// declarations against them ([`adopt_identities_in_force`]): enough passes for a chain of
/// resources that NAME one another — an api, the integration inside it, the route wired to
/// that integration, the response of that route — and bounded, so no template can make the
/// walk go on indefinitely.
pub(super) const MAX_IDENTITY_PASSES: usize = 4;

/// Re-publish the attributes `resource` publishes STRAIGHT FROM a declared property
/// ([`published_from_a_declared_property`]), now that its properties have been resolved
/// against the identities in force — `previously` being what they resolved to before that.
///
/// "Fn::GetAtt returns the value of an attribute from a resource in the template": such an
/// attribute IS the property, so a property that resolves to another value — a reference to a
/// resource whose identity its owning service MINTED, re-resolved once that identity is in
/// force — publishes that value under the attribute's name too. Without this the record goes
/// on publishing the STAND-IN the naming rules computed before the identity existed, and every
/// reader of it reads an identifier nothing answers to: an output or another resource's
/// property that `Fn::GetAtt`s it, and the calls this stack itself makes about the resource,
/// which are addressed by the attributes its record carries.
///
/// Only an attribute whose value is exactly what the property resolved to BEFORE is moved: a
/// value the resource's own type publishes as its return value is not a copy of a declared
/// property, so nothing recomputed here may overwrite it.
pub(super) fn republish_declared_attributes(resource: &mut StoredResource, previously: &::serde_json::Value) {
    let names: Vec<String> = resource.attributes.keys().cloned().collect();
    for name in names {
        let (Some(was), Some(now)) = (
            previously.get(&name).and_then(super::scalar_text),
            resource.properties.get(&name).and_then(super::scalar_text),
        ) else {
            continue;
        };
        if was == now {
            continue;
        }
        if resource.attributes.get(&name) == Some(&was) {
            resource.attributes.insert(name, now);
        }
    }
}

/// Give every record of a deployment the identity in force for the resource it declares, and
/// answer whether any of them took one over that the properties were NOT resolved against.
///
/// `already_created` is what the stack has in the services that own its resources, and
/// `adopted_in_force` the identifier each resource the stack ADOPTED already exists under
/// ([`StoredStack::adopted`]). A record matched to one of those is the resource the stack
/// already has: it carries forward the fact that it exists, what the owning service reported
/// about it, and an identity that service MINTED, which no deployment can recompute.
///
/// `true` says a record now carries an identity the declarations were not resolved against,
/// so a reference to it still holds the stand-in the naming rules computed — which is what
/// makes the caller resolve them again and ask once more.
pub(super) fn adopt_identities_in_force(
    resources: &mut [StoredResource],
    already_created: &[StoredResource],
    adopted_in_force: &BTreeMap<String, String>,
) -> bool {
    // Whether any record took over an identifier its owning service MINTED, which is
    // not the one the properties were resolved against.
    let mut adopted_minted_identity = false;
    for resource in resources.iter_mut() {
        // A resource this stack ADOPTED already exists in the service that owns it, under
        // the identifier the plan that adopted it reported: that identifier is the one in
        // force, so the record takes it over before anything is compared against it
        // ([`resource_import::adopt_identifier`]). A declaration that STATES the
        // resource's name decides the identity itself, so an adoption no longer applies
        // to it — such a declaration asks for the resource that name belongs to.
        let adopted = adopted_in_force
            .get(&resource.logical_id)
            .filter(|_| declared_name(resource).is_none());
        if let Some(identifier) = adopted {
            if resource_import::adopt_identifier(resource, identifier) {
                adopted_minted_identity = true;
            }
        }
        // Whether the identifier a resource of this type is known by is one this
        // deployment cannot recompute, so the record carries the one in force FORWARD
        // rather than reading the resource as a different one: an identifier assigned
        // ELSEWHERE ([`identity_is_assigned_elsewhere`]), and the identifier of a
        // resource this stack ADOPTED, which CloudFormation did not create and the
        // template therefore states nowhere.
        let keeps_its_identifier =
            identity_is_assigned_elsewhere(&resource.resource_type) || adopted.is_some();
        // The record of the same resource this stack already created. Judged by
        // identity first; for a type whose id the OWNING SERVICE assigns, a record
        // under the same logical id and type IS that resource, because nothing here
        // can recompute the id it was created with — as long as the declaration still
        // asks for the same resource, which is what the type's REPLACEMENT properties
        // say ([`declares_the_same_replacing_properties`]). A declaration that states
        // one of them differently is a different resource (AWS replaces such a resource
        // when the template changes one), and a type that publishes none declares none
        // on either side, so the test is vacuous for it.
        let existing = already_created
            .iter()
            .find(|existing| {
                existing.materialised && provisioning::is_same_resource(existing, resource)
            })
            .or_else(|| {
                keeps_its_identifier
                    .then(|| {
                        // Over the records the stack ALREADY DEPLOYED
                        // ([`provisioning::already_deployed`]), which is the set the
                        // deployment reconciles against: a resource whose owning service
                        // created it, and one of a type no service here provisions — a wait
                        // condition handle among them, whose identity is the URL THIS service
                        // published for it and which nothing recomputes either.
                        already_created.iter().find(|existing| {
                            provisioning::already_deployed(existing)
                                && existing.logical_id == resource.logical_id
                                && existing.resource_type == resource.resource_type
                                && declares_the_same_replacing_properties(existing, resource)
                        })
                    })
                    .flatten()
            });
        if let Some(existing) = existing {
            // Deliberately NOT `provisioning::carry_forward`: that one also carries
            // the properties the resource was created with, and this record's
            // properties are what `reconcile` compares against them to see whether
            // the deployment asks for a DIFFERENT configuration of a resource that
            // already exists. Only the fact that it exists, what the owning service
            // reported about it, and an identity that service MINTED (which no
            // deployment recomputes) carry forward here.
            //
            // Whether the resource exists in an owning service is the EXISTING record's
            // answer: a record of a type no service here provisions says nothing was created
            // anywhere for it, and a deployment that re-declares it carries that forward as
            // it stands rather than reporting a resource as created in a service that has
            // none ([`provisioning::already_deployed`] is what admitted such a record).
            resource.materialised = existing.materialised;
            // The identity in force is the record's for the types above, and also for a
            // resource matched under ANOTHER SPELLING of one address
            // ([`provisioning::is_same_resource`]): the identifier of such a resource is the
            // one its owning service REPORTED — a queue url carries the endpoint this emulator
            // answered at — so the record keeps it rather than the value the naming rules
            // recomputed against that service's own published host, which is the stand-in.
            let carries_the_recorded_identity = keeps_its_identifier
                || template::identity_is_a_reported_address(&resource.resource_type);
            if carries_the_recorded_identity {
                // The identifier in force is the one that service minted, or the one an
                // adopted resource already had, so the record keeps it: an output naming
                // the resource reports the id a client can call that service with, and
                // `reconcile` sees the resource the stack already has rather than one to
                // create again.
                if existing.physical_resource_id != resource.physical_resource_id {
                    adopted_minted_identity = true;
                }
                resource.physical_resource_id = existing.physical_resource_id.clone();
            }
            // ...and what the owning service reported about it, EXCEPT the values this
            // deployment's own declaration publishes.
            //
            // "Fn::GetAtt returns the value of an attribute from a resource in the
            // template": an attribute a type publishes STRAIGHT FROM a declared property of
            // the resource ([`published_from_a_declared_property`]) is a function of the
            // template being deployed, so the deployment republishes it — a revision that
            // states that property differently publishes the new value, and every reference
            // to it (another resource's property, an output, the export that output
            // declares) reads it. Every other attribute is one no rule here recomputes — an
            // identifier, ARN, endpoint or version the owning service assigned — and the
            // record in force is what publishes it.
            let publishes_its_declaration = published_from_a_declared_property(resource);
            for (name, value) in &existing.attributes {
                if publishes_its_declaration.contains(name) {
                    continue;
                }
                resource.attributes.insert(name.clone(), value.clone());
            }
        }
    }
    adopted_minted_identity
}
