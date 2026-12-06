// SPDX-License-Identifier: CC0-1.0

//! The resource-based policy document a SHARED billing view carries, as
//! `GetResourcePolicy` reports it.
//!
//! This service's model declares no operation that attaches a policy to a
//! billing view — there is no `PutResourcePolicy` — because a custom view comes
//! to carry one when the account SHARES it, which is AWS Resource Access
//! Manager's action. So the document is not a field of a stored view: it is
//! derived, at the instant the read is answered, from the shares that resource
//! sharing holds over the view's ARN, the same way the organization gate reads
//! the organization out of AWS Organizations' store
//! ([`super::organization_management_account_id`]). Nothing is copied into this
//! service's state, so a view's policy cannot go stale against the shares that
//! produce it, and a share torn down stops the view carrying one.
//!
//! A resource carries ONE policy document, while a resource may be shared by
//! several shares, so the document this reports is the one the statements of
//! those shares' documents make up — see [`attached_resource_policy`].
//!
//! Which ARNs this surface has a resource under at all — only the account's
//! CUSTOM views, since a managed view's sharing is the service's own — is the
//! other half of the read, refused by [`no_custom_billing_view`].

use std::time::SystemTime;

use service_com_amazonaws_ram_amazonresourcesharing::state as resource_sharing;

use crate::ops::types::ResourceNotFoundException;

/// The policy-language version element of a policy document, and the element
/// carrying its statements: the two elements a resource policy is made of.
const POLICY_VERSION_ELEMENT: &str = "Version";
const POLICY_STATEMENT_ELEMENT: &str = "Statement";

/// The sentence the resource-policy read answers for an ARN that is no resource
/// of this surface — fixed text, interpolating nothing from the request or from
/// the store: the ARN that resolved to no such resource is reported in the
/// error's own `resourceId`/`resourceType` members instead.
const NO_CUSTOM_BILLING_VIEW_MESSAGE: &str = "The custom billing view does not exist.";

/// The modeled `ResourceNotFoundException` payload (HTTP 404) the resource-policy
/// read answers for an ARN this surface holds no resource under.
///
/// A resource-based policy is attached to a CUSTOM billing view and to nothing
/// else — a view the service manages (`PRIMARY`, a `BILLING_GROUP` view
/// projected from a billing group, a billing-transfer view) is shared by the
/// service itself, so no document can be attached to it and it is not a resource
/// of this surface at all. So this ONE refusal answers both an ARN naming no
/// billing view of the account and an ARN naming a managed one: the read decides
/// ELIGIBILITY before existence, the way the writers of a view's definition do
/// ([`super::not_a_custom_view`]), and what it reports is that there is no
/// custom billing view at the ARN.
///
/// The ARN a request named is reported in the modeled members, never in the
/// sentence, which is why [`NO_CUSTOM_BILLING_VIEW_MESSAGE`] is fixed. An ARN
/// resolved by the reads of the view PLANE — whose resource is every billing
/// view, managed ones included — is refused in that plane's ARN-validation form
/// ([`super::unresolved_billing_view_arn`]) instead.
pub fn no_custom_billing_view(arn: &str) -> ResourceNotFoundException {
    ResourceNotFoundException {
        message: NO_CUSTOM_BILLING_VIEW_MESSAGE.to_string(),
        resource_id: arn.to_string(),
        resource_type: super::BILLING_VIEW_RESOURCE_TYPE.to_string(),
    }
}

/// The resource-based policy document attached to the billing view `view_arn`,
/// or `None` while nothing has attached one.
///
/// A billing view carries a policy exactly while a live resource share of the
/// account shares it with a principal that needs one to reach it: resource
/// sharing instantiates the managed permission governing each share on the
/// resources that share shares, and those instantiated statements ARE the
/// document attached to the resource. A view no share shares, one whose shares
/// instantiate no statement, and a view read on an engine holding no resource
/// sharing store at all, all carry none — the case the read reports as the
/// resolved ARN with its optional `policy` member absent, NOT as the modelled
/// `ResourceNotFoundException`, which answers an ARN under which this surface
/// has no resource ([`no_custom_billing_view`]).
///
/// Asked only about an ARN that names a CUSTOM view of the account, since that
/// is the only resource a document can be attached to.
///
/// `engine` is the handler's own `&*self.engine`, so this reads the one store
/// the emulator's resource sharing service writes. Every live share there is a
/// share this account owns — the only account the emulator serves, and the
/// account every ARN this read is asked about belongs to (the caller-account
/// boundary is decided before the read) — so the shares that hold the view's
/// ARN are the owner's own.
pub fn attached_resource_policy<Eng: Send + Sync + 'static>(
    engine: &Eng,
    view_arn: &str,
) -> Option<String> {
    let shares = resource_sharing::service_state(engine)?;
    let documents = {
        let mut shares = shares.lock();
        // What the clock already owed that store is materialised before it is
        // read, exactly as its own reads do it: an association that has fallen
        // due has stopped sharing the view whether or not anybody asked, and
        // that is what decides whether the view still carries a policy.
        shares.settle_due_associations(super::epoch_millis(SystemTime::now()));
        // Every principal the view is shared with, not one the caller named:
        // the document attached to the resource is the whole policy, which is
        // what this service's single `policy` member reports.
        shares.resource_policies(view_arn, None)?
    };
    merged_policy(&documents)
}

/// The ONE document a resource carries, built from the documents its shares
/// contribute: their statements, in the order the shares are reported, under
/// the policy language version those statements are written for.
///
/// `None` when the shares contribute no statement at all, which is a resource
/// that is shared but carries no grant anything could read.
fn merged_policy(documents: &[String]) -> Option<String> {
    let mut statements: Vec<::serde_json::Value> = Vec::new();
    for document in documents {
        // A document that cannot be read as a policy contributes no statement,
        // rather than erasing the statements of the shares that can: a resource
        // carries whatever is attached to it, not nothing.
        let Ok(parsed) = ::serde_json::from_str::<::serde_json::Value>(document) else {
            continue;
        };
        // A policy's statements are written as a list, or as the one statement
        // itself where there is only one.
        match parsed.get(POLICY_STATEMENT_ELEMENT) {
            Some(::serde_json::Value::Array(entries)) => statements.extend(entries.iter().cloned()),
            Some(statement) => statements.push(statement.clone()),
            None => {}
        }
    }
    if statements.is_empty() {
        return None;
    }
    let mut document = ::serde_json::Map::new();
    document.insert(
        POLICY_VERSION_ELEMENT.to_string(),
        ::serde_json::Value::from(resource_sharing::POLICY_LANGUAGE_VERSION),
    );
    document.insert(
        POLICY_STATEMENT_ELEMENT.to_string(),
        ::serde_json::Value::Array(statements),
    );
    Some(::serde_json::Value::Object(document).to_string())
}
