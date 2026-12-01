// SPDX-License-Identifier: CC0-1.0

//! Which RESOURCES an action can be performed on at all, for the simulation that decides
//! one `(action, resource)` pair at a time.
//!
//! A statement's `Resource` element says which resources its grant covers, but a grant
//! covers a pair only where the ACTION applies to that resource in the first place. Every
//! action is published with the resource types it takes, and an action published with NONE
//! is performed on no resource: a policy can only permit it by covering every resource
//! (`"Resource": "*"`), and a request naming one concrete resource is not a request that
//! action could have been made as. So a simulation of such a pair reports that nothing
//! permitted it, however widely the documents in force are written — which is what tells a
//! reviewer that a token-minting grant has to stay scoped to `*` while the resource-scoped
//! actions of the same service do not.
//!
//! This is the reading this service already takes of its OWN account-wide actions, which
//! are decided against `*` because "the Service Authorization Reference lists no resource
//! type for such an IAM action" ([`super::authorization::ACCOUNT_WIDE_RESOURCE`]). The
//! question here is asked about ANOTHER service's action, which a simulation request names
//! itself, so the actions whose publication carries no resource type are held in one
//! catalog ([`ACTIONS_WITHOUT_RESOURCE_TYPES`]) rather than read off an operation of this
//! service.
//!
//! An action published WITH a resource type is performed on the resources of ONE service —
//! its own, or the service whose resources it acts on — so a pair naming a resource of
//! another service is likewise a request that action could not have been made as
//! ([`names_a_resource_of_the_action`]), and the TYPE the action is performed on is what the
//! action's own result names the resource it was simulated against by
//! ([`resource_arn_template`]). An account-wide reader, which is performed over the whole
//! COLLECTION of one type rather than on a resource of it, is simulated against that
//! collection ([`simulated_collection`]).
//!
//! One concern, held in one place: the catalogs, the lookups over them
//! ([`takes_a_named_resource`], [`resource_service`]) and the pair-level question the
//! simulation asks ([`applies_to_resource`]).

#[allow(unused_imports)]
use super::*;

/// Whether `action` can be performed on `resource` — the question a simulated
/// `(action, resource)` pair is read by BEFORE any document is evaluated for it.
///
/// The resource standing for every resource (`super::simulated_decisions::ANY_RESOURCE`,
/// which is also what a request naming no resource is decided about) is a resource every
/// action applies to: it is the resource element a policy has to use for an action that
/// takes no resource, and it covers the resources of every action that does. Any other
/// value names ONE resource, which only an action published with a resource type can be
/// performed on — and only where that resource is one of the resources the action is
/// published to take ([`names_a_resource_of_the_action`]).
#[must_use]
pub fn applies_to_resource(action: &str, resource: &str) -> bool {
    if resource == super::simulated_decisions::ANY_RESOURCE {
        return true;
    }
    takes_a_named_resource(action) && names_a_resource_of_the_action(action, resource)
}

/// Whether `resource` names a resource `action` is published to take, which is a resource of
/// the service the action acts on ([`resource_service`]): an action of one service performed
/// on a resource of another is a request that action could not have been made as, however
/// widely the documents in force are written.
///
/// The question is asked of the ARN's service segment, which is what an ARN names its
/// resource's service by; a value this cannot read as an ARN, or an action not spelled
/// `<namespace>:<Action>`, is resolved to the PERMISSIVE answer, the way an action no catalog
/// row names is — such a pair is decided from the documents in force, exactly as before this
/// question was asked.
#[must_use]
pub fn names_a_resource_of_the_action(action: &str, resource: &str) -> bool {
    match (resource_service(action), arn_service(resource)) {
        (Some(acts_on), Some(named)) => named.eq_ignore_ascii_case(acts_on),
        _ => true,
    }
}

/// The service whose resources `action` is performed on: the action's own namespace, or the
/// namespace [`ACTIONS_ON_ANOTHER_SERVICE`] records when the action acts on another service's
/// resources. `None` for a value not spelled `<namespace>:<Action>`.
#[must_use]
pub fn resource_service(action: &str) -> Option<&str> {
    let (namespace, operation) = action.split_once(':')?;
    if namespace.is_empty() || operation.is_empty() {
        return None;
    }
    let acts_on = ACTIONS_ON_ANOTHER_SERVICE
        .iter()
        .find(|(published, _)| published.eq_ignore_ascii_case(action))
        .map(|(_, service)| *service);
    Some(acts_on.unwrap_or(namespace))
}

/// The service segment of `resource` read as an ARN (`arn:<partition>:<service>:…`), or
/// `None` for a value that is no ARN.
fn arn_service(resource: &str) -> Option<&str> {
    let mut segments = resource.split(':');
    if segments.next()? != "arn" {
        return None;
    }
    // The partition, which this question is not about.
    segments.next()?;
    let service = segments.next()?;
    (!service.is_empty()).then_some(service)
}

/// The ARN TEMPLATE of the resource type `action` is performed on: "the ARN template for the
/// simulated resource type (for example, `arn:${Partition}:s3:::${BucketName}/${KeyName}`),
/// or `*` if no ARN format is defined for the action. This is not a specific
/// customer-provided resource ARN" (`EvaluationResult$EvalResourceName`).
///
/// So the value is a fact about the ACTION and the service whose resources it acts on
/// ([`resource_service`]) rather than about any resource a request named, and the wildcard
/// belongs to an action no ARN format is defined for — one published with no resource type at
/// all ([`ACTIONS_WITHOUT_RESOURCE_TYPES`]) or named in a spelling that is no action.
///
/// For EVERY action, whatever service owns the resource type it acts on, the template is the
/// ARN FORM that service publishes its resources under ([`SERVICE_ARN_TEMPLATES`], and
/// otherwise the general form of an ARN), whose variable segments stay as the publication
/// writes them: the value is "not a specific customer-provided resource ARN", so no segment of
/// it is filled in from this account or from the resource type the action acts on — not even
/// for IAM, the service this crate emulates, whose own published form
/// (`arn:aws:iam::${Account}:${ResourceType}/${ResourceName}`) is what a result about a
/// resource type of IAM names.
///
/// What a result reports where the simulation named NO resource of its own is a different
/// question, answered by [`simulated_collection`]: there the action was simulated against no
/// resource at all rather than against several, so what the result names is the collection it
/// was simulated over — an ARN of this account, since that collection is a resource the
/// documents are really decided against. Recorded behaviour answers the two differently, and
/// the two readings are therefore kept apart rather than folded into one.
#[must_use]
pub fn resource_arn_template(action: &str) -> String {
    let wildcard = || super::simulated_decisions::ANY_RESOURCE.to_string();
    if !takes_a_named_resource(action) {
        return wildcard();
    }
    let Some(service) = resource_service(action) else {
        return wildcard();
    };
    let service = service.to_ascii_lowercase();
    match SERVICE_ARN_TEMPLATES
        .iter()
        .find(|(published, _)| *published == service)
    {
        Some((_, template)) => (*template).to_string(),
        // The general form of an ARN, which is the form the services that carry both a region
        // and an owning account publish their resources under.
        None => format!("arn:aws:{service}:${{Region}}:${{Account}}:${{ResourceType}}/${{ResourcePath}}"),
    }
}

/// What the result of `action` is ABOUT where the simulation names no resource of its own —
/// a request that supplied no `ResourceArns`, or only the wildcard, so "the resource in a
/// simulation is `*`" (`EvaluationResult$MissingContextValues`) and the action was simulated
/// over EVERY resource it can be performed on.
///
/// An action performed over the whole COLLECTION of one resource type is simulated against
/// exactly that collection, and a collection has an ARN of its own: the type's ARN up to the
/// separator its resources are named after, with no resource name
/// ([`IAM_COLLECTION_RESOURCE_TYPES`] for the collections of this service). It is the ARN a
/// statement covering every resource of the type is written on — `arn:aws:iam::<account>:user/`
/// and its path forms scope an account-wide user listing the way a concrete user ARN scopes a
/// read of one user — so it is the resource such a simulation is about, and
/// `EvaluationResult$EvalResourceName` names it.
///
/// For every other action the wildcard: an action performed on ONE resource of a type was
/// simulated against no resource the request named and none the account holds, so there is no
/// ARN for the result to name and "`*` if no ARN format is defined for the action"
/// (`EvaluationResult$EvalResourceName`) is what it reports. That is the answer for an action
/// of another service too, whose collections this crate does not name.
///
/// So this is NOT [`resource_arn_template`] asked again: that one answers what the resource
/// TYPE of an action is named by, which a request naming several resources of it reports, and
/// it is defined for the actions performed on one resource too. The split is recorded
/// behaviour's: one request naming no resource at all reports the collection for the action
/// that reads one and the wildcard for the action performed on a single resource of a type, so
/// the type's own name is not what a resourceless simulation of such an action reports.
///
/// Every segment of the ARN is this emulator's own (`engine::emulator_arn`, the builder every
/// ARN of this crate is minted by), so nothing of a particular resource or a particular run
/// goes into it.
#[must_use]
pub fn simulated_collection(action: &str) -> String {
    match iam_collection_resource_type(action) {
        Some(resource_type) => iam_resource_type_arn(resource_type),
        None => super::simulated_decisions::ANY_RESOURCE.to_string(),
    }
}

/// The ARN of the resource type `resource_type` of this account: every segment an ARN of one
/// of its resources carries, up to the separator the resource's own name follows.
///
/// The ONE place a resource TYPE of this service is named by an ARN, so a simulation reporting
/// the type a result is about and the ARNs this crate mints for the resources of that type
/// ([`super::user_arn`] and the builders beside it) cannot disagree about either the account
/// or the spelling of the type.
fn iam_resource_type_arn(resource_type: &str) -> String {
    ::engine::emulator_arn(
        IAM_NAMESPACE,
        // IAM is global to its partition, so the region segment of one of its resources is
        // empty, exactly as it is in every ARN this crate mints.
        "",
        &format!("{resource_type}/"),
    )
}

/// The IAM resource type whose whole collection `action` is performed over, or `None` for an
/// action [`IAM_COLLECTION_RESOURCE_TYPES`] holds no row for.
///
/// Action names are not distinguished by case in the policy language, so the comparison is
/// case-folded, the way every other lookup over an action in this module is.
#[must_use]
fn iam_collection_resource_type(action: &str) -> Option<&'static str> {
    IAM_COLLECTION_RESOURCE_TYPES
        .iter()
        .find(|(published, _)| published.eq_ignore_ascii_case(action))
        .map(|(_, resource_type)| *resource_type)
}

/// The resource type whose whole collection each action of this service is performed over,
/// ascending by action: the account-wide readers, one per resource type this account holds a
/// collection of, each paired with the type its ARNs are minted under.
///
/// SOURCE: this service's own operations and the resource types this crate mints the ARNs of
/// (`user`, `group`, `role`, `policy`, `instance-profile`, `mfa`, `oidc-provider`,
/// `saml-provider`, `server-certificate` — [`super::user_arn`], [`super::role_arn`] and the
/// builders beside them), with the action spelled as the Service Authorization Reference
/// spells it ([`super::authorization::actions`]). An account-wide reader is performed over
/// every resource of ONE type and is named by that type's collection; a reader of one
/// resource's own contents (a user's access keys, a role's inline policies) is performed on
/// that one resource instead, and a reader spanning several types at once
/// (`iam:GetAccountAuthorizationDetails`) is performed over no single collection, so neither
/// is a row here.
///
/// Ascending, so a new row is filed at its place rather than appended and a duplicate cannot
/// hide in the list (asserted below).
///
/// A row's action is performed over a collection rather than on one resource of a type, so no
/// action is a row here and in `IAM_ACTION_RESOURCE_TYPES` both (asserted below). Whether it
/// is also one of the actions [`ACTIONS_WITHOUT_RESOURCE_TYPES`] records is a SEPARATE
/// question, which that catalog answers for the pair-level reading beside this one: it is an
/// excerpt that resolves a gap permissively, so an account-wide reader it holds no row for is
/// still decided from the documents in force against a named resource. Reporting what a
/// resourceless simulation is ABOUT does not depend on that reading.
const IAM_COLLECTION_RESOURCE_TYPES: &[(&str, &str)] = &[
    ("iam:ListGroups", "group"),
    ("iam:ListInstanceProfiles", "instance-profile"),
    ("iam:ListOpenIDConnectProviders", "oidc-provider"),
    ("iam:ListPolicies", "policy"),
    ("iam:ListRoles", "role"),
    ("iam:ListSAMLProviders", "saml-provider"),
    ("iam:ListServerCertificates", "server-certificate"),
    ("iam:ListUsers", "user"),
    ("iam:ListVirtualMFADevices", "mfa"),
];

/// The namespace IAM's own actions and resources are published under, which is the service
/// segment of every ARN this crate mints.
const IAM_NAMESPACE: &str = "iam";

/// The IAM resource type `action` is performed on, or `None` for an action
/// `IAM_ACTION_RESOURCE_TYPES` holds no row for.
///
/// Published reference data of this service: which resource type one of its actions acts on
/// is a fact about the action rather than about any one request, and a caller that has to
/// scope a statement to a resource of the right type reads it here. What a SIMULATION reports
/// as the resource its result is about is a different question, answered by
/// [`resource_arn_template`] from the ARN format the service publishes.
///
/// Action names are not distinguished by case in the policy language, so the comparison is
/// case-folded, the way every other lookup over an action in this module is.
///
/// A CROSS-CHECK of the catalogs this module serves answers from rather than one of those
/// answers: what a simulation reports about a resource type is the ARN FORM the owning
/// service publishes ([`resource_arn_template`]), which names no single type, so nothing
/// served reads an action's own type.
#[cfg(test)]
#[must_use]
pub fn iam_resource_type(action: &str) -> Option<&'static str> {
    IAM_ACTION_RESOURCE_TYPES
        .iter()
        .find(|(published, _)| published.eq_ignore_ascii_case(action))
        .map(|(_, resource_type)| *resource_type)
}

/// The IAM resource type each action performed on an IAM resource acts on, ascending by
/// action.
///
/// SOURCE: the Service Authorization Reference's resource-type column for each action
/// ("Actions, resources, and condition keys for Identity And Access Management"), the same
/// publication [`ACTIONS_WITHOUT_RESOURCE_TYPES`] and [`ACTIONS_ON_ANOTHER_SERVICE`] are read
/// from, and the resource types are the ones this crate mints the ARNs of
/// (`user`, `role`, `group`, `policy`, `instance-profile`, `mfa`, `oidc-provider`,
/// `saml-provider`, `server-certificate`). An action whose row names a resource type of IAM
/// is held here whichever service's namespace it is published under, which is why the token
/// service's session mints are rows: each of them is performed on the ROLE it mints a session
/// of ([`ACTIONS_ON_ANOTHER_SERVICE`]).
///
/// It is an EXCERPT, as the catalogs above it are: an action no row names is one whose
/// resource type this crate cannot write the ARN of. What a simulation REPORTS about a
/// resource type is the ARN form the owning service publishes
/// ([`resource_arn_template`]), which names no single type, so this catalog is a
/// cross-check of the catalogs that are served rather than one of them — which is why it is
/// held for the suite below alone. An action published with NO resource type
/// belongs in [`ACTIONS_WITHOUT_RESOURCE_TYPES`] rather than here, which is what makes the
/// wildcard its answer, and the COLLECTION one of those is performed over is named by
/// [`IAM_COLLECTION_RESOURCE_TYPES`].
///
/// Ascending, so a new row is filed at its place rather than appended and a duplicate cannot
/// hide in the list (asserted below).
#[cfg(test)]
const IAM_ACTION_RESOURCE_TYPES: &[(&str, &str)] = &[
    ("iam:AddClientIDToOpenIDConnectProvider", "oidc-provider"),
    ("iam:AddRoleToInstanceProfile", "instance-profile"),
    ("iam:AddUserToGroup", "group"),
    ("iam:AttachGroupPolicy", "group"),
    ("iam:AttachRolePolicy", "role"),
    ("iam:AttachUserPolicy", "user"),
    ("iam:ChangePassword", "user"),
    ("iam:CreateAccessKey", "user"),
    ("iam:CreateGroup", "group"),
    ("iam:CreateInstanceProfile", "instance-profile"),
    ("iam:CreateLoginProfile", "user"),
    ("iam:CreateOpenIDConnectProvider", "oidc-provider"),
    ("iam:CreatePolicy", "policy"),
    ("iam:CreatePolicyVersion", "policy"),
    ("iam:CreateRole", "role"),
    ("iam:CreateSAMLProvider", "saml-provider"),
    ("iam:CreateServiceLinkedRole", "role"),
    ("iam:CreateServiceSpecificCredential", "user"),
    ("iam:CreateUser", "user"),
    ("iam:CreateVirtualMFADevice", "mfa"),
    ("iam:DeactivateMFADevice", "user"),
    ("iam:DeleteAccessKey", "user"),
    ("iam:DeleteGroup", "group"),
    ("iam:DeleteGroupPolicy", "group"),
    ("iam:DeleteInstanceProfile", "instance-profile"),
    ("iam:DeleteLoginProfile", "user"),
    ("iam:DeleteOpenIDConnectProvider", "oidc-provider"),
    ("iam:DeletePolicy", "policy"),
    ("iam:DeletePolicyVersion", "policy"),
    ("iam:DeleteRole", "role"),
    ("iam:DeleteRolePermissionsBoundary", "role"),
    ("iam:DeleteRolePolicy", "role"),
    ("iam:DeleteSAMLProvider", "saml-provider"),
    ("iam:DeleteSSHPublicKey", "user"),
    ("iam:DeleteServerCertificate", "server-certificate"),
    ("iam:DeleteServiceLinkedRole", "role"),
    ("iam:DeleteServiceSpecificCredential", "user"),
    ("iam:DeleteSigningCertificate", "user"),
    ("iam:DeleteUser", "user"),
    ("iam:DeleteUserPermissionsBoundary", "user"),
    ("iam:DeleteUserPolicy", "user"),
    ("iam:DeleteVirtualMFADevice", "mfa"),
    ("iam:DetachGroupPolicy", "group"),
    ("iam:DetachRolePolicy", "role"),
    ("iam:DetachUserPolicy", "user"),
    ("iam:EnableMFADevice", "user"),
    ("iam:GetAccessKeyLastUsed", "user"),
    ("iam:GetGroup", "group"),
    ("iam:GetGroupPolicy", "group"),
    ("iam:GetInstanceProfile", "instance-profile"),
    ("iam:GetLoginProfile", "user"),
    ("iam:GetMFADevice", "mfa"),
    ("iam:GetOpenIDConnectProvider", "oidc-provider"),
    ("iam:GetPolicy", "policy"),
    ("iam:GetPolicyVersion", "policy"),
    ("iam:GetRole", "role"),
    ("iam:GetRolePolicy", "role"),
    ("iam:GetSAMLProvider", "saml-provider"),
    ("iam:GetSSHPublicKey", "user"),
    ("iam:GetServerCertificate", "server-certificate"),
    ("iam:GetServiceLinkedRoleDeletionStatus", "role"),
    ("iam:GetUser", "user"),
    ("iam:GetUserPolicy", "user"),
    ("iam:ListAccessKeys", "user"),
    ("iam:ListAttachedGroupPolicies", "group"),
    ("iam:ListAttachedRolePolicies", "role"),
    ("iam:ListAttachedUserPolicies", "user"),
    ("iam:ListEntitiesForPolicy", "policy"),
    ("iam:ListGroupPolicies", "group"),
    ("iam:ListGroupsForUser", "user"),
    ("iam:ListInstanceProfileTags", "instance-profile"),
    ("iam:ListInstanceProfilesForRole", "role"),
    ("iam:ListMFADeviceTags", "mfa"),
    ("iam:ListMFADevices", "user"),
    ("iam:ListOpenIDConnectProviderTags", "oidc-provider"),
    ("iam:ListPolicyTags", "policy"),
    ("iam:ListPolicyVersions", "policy"),
    ("iam:ListRolePolicies", "role"),
    ("iam:ListRoleTags", "role"),
    ("iam:ListSAMLProviderTags", "saml-provider"),
    ("iam:ListSSHPublicKeys", "user"),
    ("iam:ListServerCertificateTags", "server-certificate"),
    ("iam:ListServiceSpecificCredentials", "user"),
    ("iam:ListSigningCertificates", "user"),
    ("iam:ListUserPolicies", "user"),
    ("iam:ListUserTags", "user"),
    ("iam:PassRole", "role"),
    ("iam:PutGroupPolicy", "group"),
    ("iam:PutRolePermissionsBoundary", "role"),
    ("iam:PutRolePolicy", "role"),
    ("iam:PutUserPermissionsBoundary", "user"),
    ("iam:PutUserPolicy", "user"),
    (
        "iam:RemoveClientIDFromOpenIDConnectProvider",
        "oidc-provider",
    ),
    ("iam:RemoveRoleFromInstanceProfile", "instance-profile"),
    ("iam:RemoveUserFromGroup", "group"),
    ("iam:ResetServiceSpecificCredential", "user"),
    ("iam:ResyncMFADevice", "user"),
    ("iam:SetDefaultPolicyVersion", "policy"),
    ("iam:TagInstanceProfile", "instance-profile"),
    ("iam:TagMFADevice", "mfa"),
    ("iam:TagOpenIDConnectProvider", "oidc-provider"),
    ("iam:TagPolicy", "policy"),
    ("iam:TagRole", "role"),
    ("iam:TagSAMLProvider", "saml-provider"),
    ("iam:TagServerCertificate", "server-certificate"),
    ("iam:TagUser", "user"),
    ("iam:UntagInstanceProfile", "instance-profile"),
    ("iam:UntagMFADevice", "mfa"),
    ("iam:UntagOpenIDConnectProvider", "oidc-provider"),
    ("iam:UntagPolicy", "policy"),
    ("iam:UntagRole", "role"),
    ("iam:UntagSAMLProvider", "saml-provider"),
    ("iam:UntagServerCertificate", "server-certificate"),
    ("iam:UntagUser", "user"),
    ("iam:UpdateAccessKey", "user"),
    ("iam:UpdateAssumeRolePolicy", "role"),
    ("iam:UpdateGroup", "group"),
    ("iam:UpdateLoginProfile", "user"),
    (
        "iam:UpdateOpenIDConnectProviderThumbprint",
        "oidc-provider",
    ),
    ("iam:UpdateRole", "role"),
    ("iam:UpdateRoleDescription", "role"),
    ("iam:UpdateSAMLProvider", "saml-provider"),
    ("iam:UpdateSSHPublicKey", "user"),
    ("iam:UpdateServerCertificate", "server-certificate"),
    ("iam:UpdateServiceSpecificCredential", "user"),
    ("iam:UpdateSigningCertificate", "user"),
    ("iam:UpdateUser", "user"),
    ("iam:UploadSSHPublicKey", "user"),
    ("iam:UploadServerCertificate", "server-certificate"),
    ("iam:UploadSigningCertificate", "user"),
    ("sts:AssumeRole", "role"),
    ("sts:AssumeRoleWithSAML", "role"),
    ("sts:AssumeRoleWithWebIdentity", "role"),
    ("sts:SetSourceIdentity", "role"),
    ("sts:TagSession", "role"),
];

/// The services whose published ARN format is NOT the general one every segment of an ARN is
/// filled in, ascending by namespace.
///
/// SOURCE: the ARN format each service publishes in the Service Authorization Reference
/// ("Resource types defined by …"), the same publication the catalogs above are excerpts of.
/// A service whose resources are not owned by an account carries neither region nor account —
/// which is why the general form cannot stand for it. Every other service's resources are
/// named `arn:aws:<service>:<region>:<account>:<type>/<path>`, which [`resource_arn_template`]
/// writes as the template directly.
const SERVICE_ARN_TEMPLATES: &[(&str, &str)] = &[
    // IAM is global to its partition, so its resources carry an owning account and no region.
    // Its own published form names the resource type as a variable segment like every other,
    // which is what a result about a resource type of IAM reports.
    ("iam", "arn:aws:iam::${Account}:${ResourceType}/${ResourceName}"),
    // An S3 bucket's name is global, so neither the region nor the owning account is written
    // into the ARN of a bucket or of an object in one — the example
    // `EvaluationResult$EvalResourceName`'s own documentation gives.
    ("s3", "arn:aws:s3:::${BucketName}/${KeyName}"),
];

/// The actions performed on the resources of ANOTHER service than their own namespace, with
/// that service's namespace, ascending by action.
///
/// SOURCE: the Service Authorization Reference's resource-type column for each action, as
/// [`ACTIONS_WITHOUT_RESOURCE_TYPES`] is read from its resource-type column too: a token
/// mint of the token service is performed on the IAM role it mints a session of, which is a
/// resource of IAM. An action no row names is performed on its own service's resources,
/// which is the rule the rows are the exception to.
const ACTIONS_ON_ANOTHER_SERVICE: &[(&str, &str)] = &[
    // Every action of the RDS Data API is performed on the DB CLUSTER it addresses, which is
    // a resource of Amazon RDS: the reference's resource-type column for each of them names
    // RDS's `cluster`, and a policy that admits a Data API call therefore scopes it to a
    // cluster ARN.
    ("rds-data:BatchExecuteStatement", "rds"),
    ("rds-data:BeginTransaction", "rds"),
    ("rds-data:CommitTransaction", "rds"),
    ("rds-data:ExecuteSql", "rds"),
    ("rds-data:ExecuteStatement", "rds"),
    ("rds-data:RollbackTransaction", "rds"),
    ("sts:AssumeRole", "iam"),
    ("sts:AssumeRoleWithSAML", "iam"),
    ("sts:AssumeRoleWithWebIdentity", "iam"),
    ("sts:SetSourceIdentity", "iam"),
    ("sts:TagSession", "iam"),
];

/// Whether `action` is published with any resource type at all, i.e. whether a policy can
/// scope it to a named resource.
///
/// Action names are not distinguished by case in the policy language, so the comparison is
/// case-folded; an action no catalog row names is one that takes a resource, because the
/// catalog records the exception rather than the rule — and because the catalog is an
/// excerpt, so resolving a gap in it the other way would withhold grants the documents
/// carry ([`ACTIONS_WITHOUT_RESOURCE_TYPES`]).
#[must_use]
pub fn takes_a_named_resource(action: &str) -> bool {
    !ACTIONS_WITHOUT_RESOURCE_TYPES
        .iter()
        .any(|published| published.eq_ignore_ascii_case(action))
}

/// The actions published with NO resource type, ascending by their `<namespace>:<Action>`
/// spelling.
///
/// SOURCE: the Service Authorization Reference ("Actions, resources, and condition keys for
/// Amazon Web Services services"), the same publication this crate reads a service's
/// namespace out of ([`super::PUBLISHED_SERVICES`]) and names each IAM action from
/// ([`super::authorization::actions`]): an action whose row lists no resource type is one
/// "that does not support resource-level permissions", which a statement must therefore
/// permit on `*`.
///
/// The rows span the services such an action belongs to — a registry's token mint, an
/// identity read, an account-wide listing, a key mint, a random-value generator — because
/// the property is the ACTION's, not one service's: each of them is performed on the
/// account rather than on anything a policy could name.
///
/// Ascending, so a new row is filed at its place rather than appended and a duplicate
/// cannot hide in the list (asserted below).
///
/// It is an EXCERPT of that publication rather than the whole of it, and the lookup over it
/// resolves an action no row names to the PERMISSIVE answer — such an action is decided from
/// the documents in force, against a named resource as against the wildcard, exactly as
/// before this catalog existed. So a simulation that reports an allow for an uncatalogued
/// action against a named resource says what the documents decide and nothing about the
/// action's own publication; a resourceless action is filed here, at its place, as the
/// behaviour that needs it arrives, the way a service is filed into
/// [`super::PUBLISHED_SERVICES`]. The permissive resolution is deliberate: denying on a gap
/// in this list would withhold a grant the documents DO carry, which is the answer a
/// least-privilege review would then have to work around.
pub const ACTIONS_WITHOUT_RESOURCE_TYPES: &[&str] = &[
    "cloudformation:ListStacks",
    "dynamodb:ListTables",
    "ec2:DescribeAvailabilityZones",
    "ec2:DescribeInstances",
    "ec2:DescribeRegions",
    "ecr-public:GetAuthorizationToken",
    "ecr:GetAuthorizationToken",
    "ecs:ListClusters",
    "iam:GenerateCredentialReport",
    "iam:GetAccountAuthorizationDetails",
    "iam:GetAccountSummary",
    "iam:GetCredentialReport",
    "iam:ListAccountAliases",
    "iam:ListGroups",
    "iam:ListPolicies",
    "iam:ListRoles",
    "iam:ListUsers",
    "iam:SimulateCustomPolicy",
    "kms:CreateKey",
    "kms:GenerateRandom",
    "kms:ListKeys",
    "lambda:ListFunctions",
    "s3:ListAllMyBuckets",
    "secretsmanager:GetRandomPassword",
    "secretsmanager:ListSecrets",
    "sns:ListTopics",
    "sqs:ListQueues",
    "ssm:DescribeParameters",
    "ssm:ListDocuments",
    "sts:DecodeAuthorizationMessage",
    "sts:GetCallerIdentity",
    "sts:GetSessionToken",
];

#[cfg(test)]
mod tests {
    use super::*;

    /// Every catalog is ordered and every row of one names an action or a service: strictly
    /// ascending (so no row is duplicated) and each action spelled `<namespace>:<Action>`
    /// with both halves non-empty, which is the form a request names an action in.
    #[test]
    fn the_catalog_is_ordered_and_every_row_names_an_action() {
        for pair in ACTIONS_WITHOUT_RESOURCE_TYPES.windows(2) {
            assert!(
                pair[0] < pair[1],
                "the catalog must ascend strictly: {:?} is not before {:?}",
                pair[0],
                pair[1]
            );
        }
        for pair in ACTIONS_ON_ANOTHER_SERVICE.windows(2) {
            assert!(
                pair[0].0 < pair[1].0,
                "the cross-service catalog must ascend strictly: {:?} is not before {:?}",
                pair[0].0,
                pair[1].0
            );
        }
        for pair in SERVICE_ARN_TEMPLATES.windows(2) {
            assert!(
                pair[0].0 < pair[1].0,
                "the template catalog must ascend strictly: {:?} is not before {:?}",
                pair[0].0,
                pair[1].0
            );
        }
        for pair in IAM_ACTION_RESOURCE_TYPES.windows(2) {
            assert!(
                pair[0].0 < pair[1].0,
                "the resource-type catalog must ascend strictly: {:?} is not before {:?}",
                pair[0].0,
                pair[1].0
            );
        }
        for pair in IAM_COLLECTION_RESOURCE_TYPES.windows(2) {
            assert!(
                pair[0].0 < pair[1].0,
                "the collection catalog must ascend strictly: {:?} is not before {:?}",
                pair[0].0,
                pair[1].0
            );
        }
        // No action is performed both on ONE resource of a type and over the whole collection
        // of one: the two catalogs answer different questions about the same action, and a row
        // in both would make the answer the order the lookups happen to run in. An action
        // published with no resource type at all is a third reading, which
        // `ACTIONS_WITHOUT_RESOURCE_TYPES` holds and resolves permissively where it has no row.
        for (action, _) in IAM_ACTION_RESOURCE_TYPES {
            assert!(
                takes_a_named_resource(action),
                "an action with a resource type must not also be published with none, got \
                 {action:?}"
            );
            assert!(
                iam_collection_resource_type(action).is_none(),
                "an action performed on one resource is performed over no collection, got \
                 {action:?}"
            );
        }
        for (action, _) in IAM_COLLECTION_RESOURCE_TYPES {
            assert!(
                iam_resource_type(action).is_none(),
                "an action performed over a collection is performed on no single resource of \
                 the type, got {action:?}"
            );
        }
        let actions = ACTIONS_WITHOUT_RESOURCE_TYPES
            .iter()
            .copied()
            .chain(ACTIONS_ON_ANOTHER_SERVICE.iter().map(|(action, _)| *action))
            .chain(IAM_ACTION_RESOURCE_TYPES.iter().map(|(action, _)| *action))
            .chain(
                IAM_COLLECTION_RESOURCE_TYPES
                    .iter()
                    .map(|(action, _)| *action),
            );
        for action in actions {
            let named = action
                .split_once(':')
                .is_some_and(|(service, operation)| !service.is_empty() && !operation.is_empty());
            assert!(
                named,
                "every catalog row names a service and an action, got {action:?}"
            );
        }
    }

    /// RULE: a catalogued action applies to the wildcard resource alone, while every other
    /// action applies to a named resource of the service it acts on.
    #[test]
    fn only_a_catalogued_action_is_confined_to_the_wildcard() {
        let any = super::super::simulated_decisions::ANY_RESOURCE;
        // The rows differ along what the rule generalises over: whether the action is
        // published with a resource type, the service it belongs to, the casing it is
        // written in, and the resource it is asked about (the wildcard, an ARN of its own
        // service, an ARN of another service, and a value that is no ARN).
        let rows: [(&str, &str, &str, bool); 17] = [
            (
                "a registry token mint, on the wildcard",
                "ecr:GetAuthorizationToken",
                any,
                true,
            ),
            (
                "the same action on a repository",
                "ecr:GetAuthorizationToken",
                "arn:aws:ecr:us-west-2:000000000000:repository/app",
                false,
            ),
            (
                "a repository read on the same repository",
                "ecr:BatchGetImage",
                "arn:aws:ecr:us-west-2:000000000000:repository/app",
                true,
            ),
            (
                "an identity read, on an identity's ARN",
                "sts:GetCallerIdentity",
                "arn:aws:iam::000000000000:user/builder",
                false,
            ),
            (
                "an account-wide listing, on a bucket",
                "s3:ListAllMyBuckets",
                "arn:aws:s3:::reports",
                false,
            ),
            (
                "an object read, on an object",
                "s3:GetObject",
                "arn:aws:s3:::reports/june.csv",
                true,
            ),
            (
                "a key listing, on a key",
                "kms:ListKeys",
                "arn:aws:kms:eu-west-1:000000000000:key/3f6c7a4e",
                false,
            ),
            (
                "a key use, on the same key",
                "kms:Decrypt",
                "arn:aws:kms:eu-west-1:000000000000:key/3f6c7a4e",
                true,
            ),
            (
                "a catalogued action in another casing",
                "ECR:getauthorizationtoken",
                "arn:aws:ecr:us-west-2:000000000000:repository/app",
                false,
            ),
            (
                "an action of a service no row names",
                "sqs:SendMessage",
                "arn:aws:sqs:us-west-2:000000000000:orders",
                true,
            ),
            (
                "a task run, on a resource of its own service",
                "ecs:RunTask",
                "arn:aws:ecs:us-west-2:000000000000:task-definition/reports:1",
                true,
            ),
            (
                "the same task run, on a resource of ANOTHER service",
                "ecs:RunTask",
                "arn:aws:iam::000000000000:role/task-execution",
                false,
            ),
            (
                "a session mint, on the role it mints a session of",
                "sts:AssumeRole",
                "arn:aws:iam::000000000000:role/deployer",
                true,
            ),
            (
                "the same session mint, on a queue",
                "sts:AssumeRole",
                "arn:aws:sqs:us-west-2:000000000000:orders",
                false,
            ),
            (
                "an object read, on a value that is no ARN at all",
                "s3:GetObject",
                "reports/june.csv",
                true,
            ),
            (
                "a statement run, on the DB cluster it is run against",
                "rds-data:ExecuteStatement",
                "arn:aws:rds:us-west-2:000000000000:cluster:widgets",
                true,
            ),
            (
                "the same statement run, on a secret",
                "rds-data:ExecuteStatement",
                "arn:aws:secretsmanager:us-west-2:000000000000:secret:login",
                false,
            ),
        ];

        for (case, action, resource, expected) in rows {
            let applies = applies_to_resource(action, resource);
            assert_eq!(
                applies, expected,
                "case {case:?}: expected {action} on {resource} to apply? {expected}, got \
                 {applies}"
            );
        }
    }

    /// RULE: the ARN template of an action is the ARN FORM the service whose resources it acts
    /// on publishes them under, its variable segments as published — for IAM's own resources as
    /// much as for another service's — and the wildcard for an action no ARN format is defined
    /// for.
    #[test]
    fn an_actions_template_is_the_arn_format_of_the_service_it_acts_on() {
        let any = super::super::simulated_decisions::ANY_RESOURCE;
        // The published ARN form of IAM's own resources, which every action acting on one of
        // them reports.
        let iam = "arn:aws:iam::${Account}:${ResourceType}/${ResourceName}".to_string();
        // The rows differ along what the rule generalises over: whether the service is
        // regional, global to its partition or global outright, which resource type of IAM the
        // action acts on, whether the action acts on another service's resources, whether it
        // is published with a resource type at all, and the casing the action is written in.
        let rows: &[(&str, &str, String)] = &[
            (
                "a task run, on a regional service's resources",
                "ecs:RunTask",
                "arn:aws:ecs:${Region}:${Account}:${ResourceType}/${ResourcePath}".to_string(),
            ),
            (
                "a log write, on another regional service's resources",
                "logs:PutLogEvents",
                "arn:aws:logs:${Region}:${Account}:${ResourceType}/${ResourcePath}".to_string(),
            ),
            (
                "a role handover, on the role resource of a service global to its partition",
                "iam:PassRole",
                iam.clone(),
            ),
            (
                "a user read, on the user resource of the same service",
                "iam:GetUser",
                iam.clone(),
            ),
            (
                "a provider read, on a resource type named with a dash",
                "iam:GetOpenIDConnectProvider",
                iam.clone(),
            ),
            (
                "an object read, on a service whose names are global",
                "s3:GetObject",
                "arn:aws:s3:::${BucketName}/${KeyName}".to_string(),
            ),
            (
                "a session mint, on the role resource it acts on",
                "sts:AssumeRole",
                iam.clone(),
            ),
            (
                "an action published with no resource type",
                "ec2:DescribeInstances",
                any.to_string(),
            ),
            (
                "an account-wide reader, which is performed over a collection",
                "iam:ListUsers",
                any.to_string(),
            ),
            ("a value that is no action", "ListUsers", any.to_string()),
            (
                "an object read in another casing",
                "S3:getobject",
                "arn:aws:s3:::${BucketName}/${KeyName}".to_string(),
            ),
            (
                "an IAM action in another casing",
                "IAM:getrole",
                iam.clone(),
            ),
            (
                "an IAM action no resource-type row names",
                "iam:GetAccountEmailAddress",
                iam.clone(),
            ),
        ];

        for (case, action, expected) in rows {
            let template = resource_arn_template(action);
            assert_eq!(
                template, *expected,
                "case {case:?}: expected the template {expected:?} for {action}, got \
                 {template:?}"
            );
        }
    }

    /// RULE: a simulation that names no resource of its own is about the COLLECTION the action
    /// is performed over — that resource type's own ARN, with no resource name — and about the
    /// wildcard for every action performed over no collection.
    #[test]
    fn a_simulation_naming_no_resource_is_about_the_collection_the_action_reads() {
        let any = super::super::simulated_decisions::ANY_RESOURCE;
        let account = ::engine::emulator_account_id();
        // The rows differ along what the rule generalises over: whether the action is an
        // account-wide reader of a collection, which resource type that collection holds (a
        // type spelled as one word, one spelled with a dash, one spelled as an initialism),
        // whether the action reads ONE resource's own contents instead, whether it reads
        // several types at once, the service it belongs to, and the casing it is written in.
        let rows: &[(&str, &str, String)] = &[
            (
                "the account's users",
                "iam:ListUsers",
                format!("arn:aws:iam::{account}:user/"),
            ),
            (
                "the account's roles",
                "iam:ListRoles",
                format!("arn:aws:iam::{account}:role/"),
            ),
            (
                "the account's managed policies",
                "iam:ListPolicies",
                format!("arn:aws:iam::{account}:policy/"),
            ),
            (
                "a collection whose type is spelled with a dash",
                "iam:ListInstanceProfiles",
                format!("arn:aws:iam::{account}:instance-profile/"),
            ),
            (
                "a collection whose readers name the type by an initialism",
                "iam:ListVirtualMFADevices",
                format!("arn:aws:iam::{account}:mfa/"),
            ),
            (
                "an account-wide reader in another casing",
                "IAM:listgroups",
                format!("arn:aws:iam::{account}:group/"),
            ),
            (
                "a reader of one user's own access keys",
                "iam:ListAccessKeys",
                any.to_string(),
            ),
            ("a read of one user", "iam:GetUser", any.to_string()),
            (
                "a reader of several types at once",
                "iam:GetAccountAuthorizationDetails",
                any.to_string(),
            ),
            (
                "an account-wide reader of another service",
                "s3:ListAllMyBuckets",
                any.to_string(),
            ),
            ("a value that is no action", "ListUsers", any.to_string()),
        ];

        for (case, action, expected) in rows {
            let about = simulated_collection(action);
            assert_eq!(
                about, *expected,
                "case {case:?}: expected {action} to be simulated against {expected:?}, got \
                 {about:?}"
            );
        }
    }
}
