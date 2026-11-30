// SPDX-License-Identifier: CC0-1.0

//! The resource-policy plane of this service: what a sharing policy has to say for the
//! service to attach it, and what a read of an attached one reports.
//!
//! Three operations attach one — `PutFirewallRuleGroupPolicy`, `PutResolverRulePolicy` and
//! `PutResolverQueryLogConfigPolicy` — and each words its own refusal, so what lives here is
//! what the document itself means to THIS service: whether it delegates the operations the
//! share of that kind of resource grants ([`attachable_sharing_policy`]), and the bodies the
//! two sharing writes refuse a document with.
//!
//! Whether the text is an IAM resource-based policy at all is not this service's reading:
//! that is the tree's one grammar ([`::service_common::iam_policy::resource_policy_defect`]),
//! and so is the FORM an attached document is reported in
//! ([`::service_common::iam_policy_rendering`]) — the service's own rendering of the policy,
//! not the bytes the caller spelled.
//!
//! What a sharing document GRANTS is read here too ([`stored_share_document`]): a share
//! reaches the accounts other than the one that owns the resource, so what the resource
//! holds is the document without the grants to its own owner.

use super::*;

/// The `ValidationException` a DNS Firewall rule-group policy write answers for
/// an IAM policy document the service will not attach.
///
/// `PutFirewallRuleGroupPolicy` models no `InvalidPolicyDocument`
/// (`smithy_query(query="operation",operation="PutFirewallRuleGroupPolicy")`
/// lists `ValidationException` instead), so the faults the Resolver rule policy
/// reports through that shape are reported here through the exception this
/// operation does model.
///
/// The body carries the service's code for an invalid IAM policy
/// ([`RSLVR_CODE_INVALID_IAM_POLICY`]) and echoes the document it was handed, so
/// the caller sees exactly which document was refused, then the remediation
/// sentence that states what a document the service WOULD attach has to do
/// ([`FIREWALL_RULE_GROUP_POLICY_REMEDIATION`]), and finally the trace clause of
/// the request ([`traced_message`]) — the only part of the body that is not
/// fixed text beside the document itself. WHY the document was refused is not
/// part of it, so the one body covers a document outside the policy grammar and
/// one that does not delegate the rule-group operations a share grants.
pub fn invalid_iam_policy(policy: &str, trace_root: &str) -> ValidationException {
    ValidationException {
        message: Some(traced_message(
            rslvr_message_sentences(
                RSLVR_CODE_INVALID_IAM_POLICY,
                &[
                    &format!("The specified IAM policy isn't valid: \"{policy}\""),
                    FIREWALL_RULE_GROUP_POLICY_REMEDIATION,
                ],
            ),
            trace_root,
        )),
    }
}

/// The remediation sentence a DNS Firewall rule-group policy refusal closes
/// with: what a document the service would attach has to do.
///
/// It is the only part of the refusal that says what to send instead, and it is
/// fixed text — it echoes nothing from the request or the store. Carried as a
/// constant, WITHOUT its final period (as every sentence handed to
/// [`rslvr_message_sentences`] is), so the refusals of both classes of document
/// the rule-group policy write rejects cannot word it differently. The model
/// states no message text for `ValidationException`
/// (`smithy_query(query="shape",shape="ValidationException")` carries `Message`
/// alone), so this wording is the recorded behaviour of the operation.
pub const FIREWALL_RULE_GROUP_POLICY_REMEDIATION: &str =
    "Provide a valid policy that allows a DNS Firewall rule group to be shared with another AWS \
     account";

/// The Route 53 Resolver service error code for a resource-policy document the
/// service will not attach.
///
/// One code for the fault, whichever sharing plane reports it: the Resolver rule
/// policy write states it alone ([`invalid_resolver_rule_policy`]) and the
/// query-logging write states it behind that slice's own sentence
/// ([`RSLVR_CODE_QUERY_LOG_CONFIG_POLICY_INVALID`], which is this code), so the
/// digits are written once here.
pub const RSLVR_CODE_INVALID_POLICY: &str = "RSLVR-00312";

/// The `InvalidPolicyDocument` the Resolver rule policy write answers for a
/// document it will not attach — one outside the policy grammar, and one that
/// does not delegate the rule operations a share grants.
///
/// The model documents the shape as "the specified Resolver rule policy is
/// invalid"; the recorded body states the service's code for that fault and the
/// two words that name it, and nothing else: it echoes no part of the document
/// it refused, names no resource, and closes with no trace clause. Rendered here
/// rather than through [`rslvr_message`] because that formatter terminates its
/// sentence with a period and this body carries none — the same reason
/// [`query_log_access_denied_message`] is written out.
pub fn invalid_resolver_rule_policy() -> InvalidPolicyDocument {
    InvalidPolicyDocument {
        message: Some(format!("[{RSLVR_CODE_INVALID_POLICY}] Invalid Policy")),
    }
}

/// The policy document a resource with no stored resource policy reports: the
/// empty JSON object, a document that states no statement and so shares the
/// resource with nobody. Inside the modelled length of both members that report
/// one — `ResolverRulePolicy` and `FirewallRuleGroupPolicy`, each 0..30000
/// (`smithy_query(query="shape",shape="ResolverRulePolicy,FirewallRuleGroupPolicy")`).
pub const EMPTY_POLICY_DOCUMENT: &str = "{}";

/// The operations a share of one DNS Firewall rule group delegates, as the
/// `Action` section of its sharing policy names them.
///
/// A rule group is shared so another account can READ it — and AWS's sharing
/// policy for a rule group names exactly these two operations of this service's
/// model, `GetFirewallRuleGroup` and `ListFirewallRuleGroups`: a share of a rule
/// group grants no operation that changes it, and none that associates it, which
/// the account the group is shared WITH performs on its own VPC.
pub const FIREWALL_RULE_GROUP_SHARED_ACTIONS: &[&str] = &[
    "route53resolver:GetFirewallRuleGroup",
    "route53resolver:ListFirewallRuleGroups",
];

/// The operations a share of one Resolver rule delegates, as the `Action`
/// section of its sharing policy names them.
///
/// The model lists them for the member that carries the document:
/// `smithy_query(query="doc",shape="PutResolverRulePolicyRequest",member="ResolverRulePolicy")`
/// — "you can specify the following operations in the `Action` section of the
/// statement" — so a rule's share delegates the read of the rule, both sides of
/// associating it with a VPC, and the two listings.
pub const RESOLVER_RULE_SHARED_ACTIONS: &[&str] = &[
    "route53resolver:GetResolverRule",
    "route53resolver:AssociateResolverRule",
    "route53resolver:DisassociateResolverRule",
    "route53resolver:ListResolverRules",
    "route53resolver:ListResolverRuleAssociations",
];

/// Whether `policy` is a document a sharing write attaches to a resource whose
/// share delegates `delegated`: an IAM resource-based policy document that names
/// those operations in its action elements and no other.
///
/// Two readings, in order. Whether the text is a policy document at all is the
/// tree's one grammar ([`::service_common::iam_policy::resource_policy_defect`]):
/// a resource-based document is a JSON object declaring at least one statement,
/// each with an effect, an action and the principal the grant reaches. What the
/// document then has to SAY is this service's own: a resource policy on a
/// Resolver resource is read as the share it asks for, so the service attaches it
/// only when it asks for the share the service can make. A document that
/// delegates FEWER operations than the share grants, or that names an operation
/// the share does not cover, asks for a share the service cannot make and is
/// refused. The comparison is on the SET of the actions every statement names
/// ([`::service_common::iam_policy::action_values`], which reads `Action` and its
/// complement in both the string and the list form), so the order they are
/// written in and a repeated action change nothing.
///
/// Whom the document names as principal is NO part of this: the principal is the
/// account the resource is being shared with, and the service attaches whichever
/// account that is.
pub fn attachable_sharing_policy(policy: &str, delegated: &[&str]) -> bool {
    if ::service_common::iam_policy::resource_policy_defect(policy).is_some() {
        return false;
    }
    let named = ::service_common::iam_policy::action_values(policy);
    named.iter().map(String::as_str).collect::<HashSet<&str>>()
        == delegated.iter().copied().collect::<HashSet<&str>>()
}

/// The document the service holds for `policy`, which is what a read of the
/// resource's policy reports.
///
/// A resource policy is not reported as the bytes the caller spelled: what a read
/// answers is the service's own rendering of the policy the document expresses,
/// which is the tree's one rendering of an IAM policy document
/// ([`::service_common::iam_policy_rendering::rendered`]) walked with the one
/// spelling these reads add — an account named as a principal by its id alone is
/// written as that account's ROOT ARN
/// ([`::service_common::iam_policy_principals::account_root_principal`]), the
/// other spelling of the very same principal. Everything else is the caller's own
/// data and survives untouched, member order included.
///
/// A fixed point: rendering a rendered document returns it unchanged, so a caller
/// that puts back the document it read stores the same bytes again. A document
/// that is no policy never reaches here — each write refuses it
/// ([`attachable_sharing_policy`], and the query-logging write's own reading of
/// the same grammar) before the store is touched.
pub fn stored_policy_document(policy: &str) -> String {
    ::service_common::iam_policy_rendering::rendered_rewriting(
        policy,
        &::service_common::iam_policy_rendering::ElementValues {
            element: ACCOUNT_PRINCIPAL,
            written_as: &::service_common::iam_policy_principals::account_root_principal,
        },
    )
}

/// The key a policy names an ACCOUNT principal under — the `AWS` type of a
/// `Principal`/`NotPrincipal` map, as opposed to the `Service`, `Federated` and
/// `CanonicalUser` types, whose values name no account and are reported as they
/// were submitted.
const ACCOUNT_PRINCIPAL: &str = "AWS";

/// The element of a statement that names whom the grant reaches, as opposed to
/// `NotPrincipal`, which names whom it does not: a share is what the `Principal`
/// element states, so that is the element a share is read out of.
const PRINCIPAL_ELEMENT: &str = "Principal";

/// The element a document states its statements in.
const STATEMENT_ELEMENT: &str = "Statement";

/// The policy a SHARE of a resource owned by `owner` stores, or `None` when the
/// document shares the resource with nobody and so leaves it with no policy at
/// all.
///
/// A sharing policy records the grants the share makes to OTHER accounts: the
/// account that owns the resource already reaches it, so a principal naming that
/// account itself grants nothing and is no part of the share. Such a principal is
/// therefore dropped from the document the resource holds, a statement left
/// granting to nobody is dropped with it, and a document left with no statement
/// is no share at all — the resource holds no policy, and a read of it answers
/// the document that grants nothing ([`EMPTY_POLICY_DOCUMENT`]). The write itself
/// is unaffected: a document asking for a share of nothing is as acceptable as
/// any other.
///
/// An account is named by its bare id or by its root ARN, the two spellings of
/// the very same principal
/// ([`::service_common::iam_policy_principals::root_arn_account`], which reads a
/// root ARN of any partition), so both forms resolve to the account they name
/// before the comparison. A principal of another TYPE (`Service`, `Federated`,
/// `CanonicalUser`), an identity INSIDE the owning account, and the wildcard all
/// name somebody other than that account alone and stay.
///
/// What survives is reported as [`stored_policy_document`] reports any attached
/// document. A document nothing was dropped from is rendered from the caller's
/// own bytes, so member order and spelling survive exactly as they do for a share
/// with another account.
pub fn stored_share_document(policy: &str, owner: &str) -> Option<String> {
    let Ok(document) = ::serde_json::from_str::<::serde_json::Value>(policy) else {
        // A text that is no JSON document states no principal to resolve. Each
        // write refuses one before the store is touched, so this is the
        // rendering the store would have held for it.
        return Some(stored_policy_document(policy));
    };
    let shared = shared_document(&document, owner)?;
    if shared == document {
        return Some(stored_policy_document(policy));
    }
    Some(stored_policy_document(&shared.to_string()))
}

/// `document` with every grant to the account `owner` dropped, or `None` when
/// that leaves no statement granting to anybody.
///
/// The statements are the entries of the `Statement` list, or the one statement
/// written as the object itself, and the form the document used survives: a
/// document that stated its one statement as an object keeps stating it as one.
fn shared_document(
    document: &::serde_json::Value,
    owner: &str,
) -> Option<::serde_json::Value> {
    let mut shared = document.clone();
    let statements = shared.get_mut(STATEMENT_ELEMENT)?;
    if let Some(entries) = statements.as_array_mut() {
        let kept: Vec<::serde_json::Value> = entries
            .iter()
            .filter_map(|statement| shared_statement(statement, owner))
            .collect();
        if kept.is_empty() {
            return None;
        }
        *entries = kept;
    } else if statements.is_object() {
        let statement = statements.clone();
        *statements = shared_statement(&statement, owner)?;
    } else {
        return None;
    }
    Some(shared)
}

/// `statement` with every grant to the account `owner` dropped, or `None` when
/// what is left grants to nobody.
fn shared_statement(
    statement: &::serde_json::Value,
    owner: &str,
) -> Option<::serde_json::Value> {
    let Some(members) = statement.as_object() else {
        return Some(statement.clone());
    };
    // A statement naming no principal at all grants through its `NotPrincipal`
    // complement, which names whom the grant does NOT reach: nothing about it
    // is a grant to the owner.
    let Some(element) = members.get(PRINCIPAL_ELEMENT) else {
        return Some(statement.clone());
    };
    let shared = shared_principal(element, owner)?;
    if &shared == element {
        return Some(statement.clone());
    }
    let mut kept = members.clone();
    kept.insert(PRINCIPAL_ELEMENT.to_string(), shared);
    Some(::serde_json::Value::Object(kept))
}

/// One `Principal` element with the values naming the account `owner` dropped,
/// or `None` when it names nobody else.
///
/// The element is written either as a map from a principal TYPE to its values —
/// where only the `AWS` type names accounts — or as the untyped shorthand the
/// language defines for the wildcard.
fn shared_principal(
    element: &::serde_json::Value,
    owner: &str,
) -> Option<::serde_json::Value> {
    match element {
        ::serde_json::Value::Object(types) => {
            let kept: ::serde_json::Map<String, ::serde_json::Value> = types
                .iter()
                .filter_map(|(principal_type, named)| {
                    if principal_type == ACCOUNT_PRINCIPAL {
                        Some((principal_type.clone(), shared_accounts(named, owner)?))
                    } else {
                        Some((principal_type.clone(), named.clone()))
                    }
                })
                .collect();
            (!kept.is_empty()).then(|| ::serde_json::Value::Object(kept))
        }
        other => shared_accounts(other, owner),
    }
}

/// The values of one principal type with those naming the account `owner`
/// dropped, or `None` when none is left: a type names one value or a list of
/// them.
fn shared_accounts(
    named: &::serde_json::Value,
    owner: &str,
) -> Option<::serde_json::Value> {
    match named {
        ::serde_json::Value::String(value) => {
            (!names_the_account(value, owner)).then(|| named.clone())
        }
        ::serde_json::Value::Array(entries) => {
            let kept: Vec<::serde_json::Value> = entries
                .iter()
                .filter_map(|entry| shared_accounts(entry, owner))
                .collect();
            (!kept.is_empty()).then_some(::serde_json::Value::Array(kept))
        }
        other => Some(other.clone()),
    }
}

/// Whether the principal `value` names the account `owner` ITSELF: its bare
/// account id, or its root ARN in any partition — the two spellings of one whole
/// account. An identity inside the account, and the wildcard, name something
/// else.
fn names_the_account(value: &str, owner: &str) -> bool {
    value == owner
        || ::service_common::iam_policy_principals::root_arn_account(value) == Some(owner)
}
