// SPDX-License-Identifier: CC0-1.0

//! AWS's own catalog of managed policies — the `arn:aws:iam::aws:policy/` namespace
//! every account reads and attaches from, and the resolution of an ARN in it.
//!
//! A policy AWS owns is not account state (nothing creates or deletes one), which is
//! why the catalog is a constant ([`AWS_MANAGED_POLICIES`], the table in
//! [`published_policies`]) rather than a map in
//! [`ComAmazonawsIamAwsidentitymanagementv20100508State`]. What lives here is the
//! resolution every `PolicyArn` in that namespace is read through.

use super::*;
mod published_policies;
pub use published_policies::*;

/// One entry of AWS's own catalog of managed policies — a policy AWS owns and
/// every account can read and attach, addressed under the
/// `arn:aws:iam::aws:policy/` namespace ([`AWS_MANAGED_POLICY_ACCOUNT`]).
///
/// An AWS-managed policy is not account state: no call creates or deletes one, so
/// an entry carries no counter and no minted id. Everything a reader reports about
/// one is this entry's OWN data — its identity (the path and friendly name its ARN
/// spells, [`Self::arn`]), its id ([`Self::policy_id`]), the version number it is
/// currently published at ([`Self::default_version_id`]), the two instants of its
/// publication history ([`Self::published`], [`Self::revised`]), whether it may be
/// attached ([`Self::is_attachable`]) and its document — rather than a value a
/// template stamps on every entry alike. Two entries therefore differ in their id,
/// their version and their instants, as two published policies do.
///
/// The content carried for a policy is the ONE version a reader can serve: the
/// version [`Self::default_version_id`] names, which is what
/// `GetPolicy`'s `DefaultVersionId` reports and `GetPolicyVersion` serves. AWS's
/// friendly `Description` prose is not carried — the catalog holds a policy's
/// identity and document, so `Description` is reported only for a policy this
/// ACCOUNT created with one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AwsManagedPolicy {
    /// The policy's path, beginning and ending with `/`: `/` for a policy at the
    /// root, `/service-role/` for one AWS files under that path.
    pub path: &'static str,
    /// The policy's friendly name, as the AWS Managed Policy Reference spells it.
    pub policy_name: &'static str,
    /// This entry's `PolicyId`, carried as catalog data beside the path, name and
    /// document.
    ///
    /// Stable and unique, the two properties `Policy$PolicyId` documents ("the stable
    /// and unique string identifying the policy"): it is fixed per entry, so every
    /// read in every run reports the same id for the same policy, and the suite
    /// asserts the catalog's ids are distinct. AWS spells a policy's unique id as the
    /// `ANPA` prefix followed by 17 further characters, which is the form carried here
    /// and is of the modelled `idType` (len 16..128, `^[\w]+$`); it belongs to the
    /// policy rather than being read off its name, so renaming nothing about an entry
    /// but its id changes which policy a client correlating by id is looking at. An id
    /// the account's own `CreatePolicy` would mint onto a catalog id is passed over by
    /// the minter
    /// ([`ComAmazonawsIamAwsidentitymanagementv20100508State::next_policy_id`]), so one
    /// id never names two policies.
    pub policy_id: &'static str,
    /// The version currently set as this policy's default — `Policy$DefaultVersionId`,
    /// "the identifier for the version of the policy that is set as the default
    /// version".
    ///
    /// AWS bumps a managed policy's version as it revises the policy, so a long-lived
    /// entry is well past `v1` and two entries sit at different numbers. It is carried
    /// per entry, and it is the version a reader serves: the document below IS that
    /// version, so `GetPolicy`'s `DefaultVersionId` always names the version
    /// `GetPolicyVersion` serves.
    pub default_version_id: &'static str,
    /// When this policy was published — `Policy$CreateDate`, "the date and time, in
    /// ISO 8601 date-time format, when the policy was created" — written in that
    /// format and read through [`published_instant`].
    pub published: &'static str,
    /// When this policy was last revised — `Policy$UpdateDate`, "the date and time
    /// when the policy was last updated. When a policy has only one version, this
    /// field contains the date and time when the policy was created" — so an entry AWS
    /// has never revised carries the instant it was published, and a revised one
    /// carries the instant of the revision its [`Self::default_version_id`] names.
    pub revised: &'static str,
    /// Whether AWS publishes this policy as one that can be attached to an IAM user,
    /// group or role — `Policy$IsAttachable`, "specifies whether the policy can be
    /// attached to an IAM user, group, or role".
    ///
    /// Carried per entry, because it is a fact AWS publishes about the policy rather
    /// than something to read off its path. It is a REPORT, not the reservation: the
    /// policies AWS files under the path it reserves for service-linked roles are
    /// published as attachable like the rest, and an attempt to put one on an identity
    /// is what gets refused
    /// ([`ComAmazonawsIamAwsidentitymanagementv20100508State::policy_is_attachable`]).
    pub is_attachable: bool,
    /// The document of the version [`Self::default_version_id`] names, an IAM JSON
    /// policy — or `None` for an entry whose policy AWS publishes and whose TEXT this
    /// project has not read.
    ///
    /// The two facts an entry carries are separate: that AWS publishes the policy at
    /// this path under this name (which is the catalog's MEMBERSHIP, and so what every
    /// resolution of a `PolicyArn` answers from), and what the policy SAYS. An entry
    /// without a document is one this emulator can name, report and attach but cannot
    /// evaluate: the attachment resolves to no document, which is the grant a reader of
    /// what an identity may do reports as one it cannot read
    /// ([`ComAmazonawsIamAwsidentitymanagementv20100508State::default_version_document`],
    /// [`PrincipalPolicies::uncarried`]) rather than a document invented for it. It is
    /// never `None` for a policy whose text decides anything this emulator serves.
    pub document: Option<&'static str>,
}

impl AwsManagedPolicy {
    /// This entry's ARN: `arn:aws:iam::aws:policy<path><name>`.
    ///
    /// Built here rather than through `engine::emulator_arn` because that helper
    /// always writes the emulator's own account id into the account segment, and an
    /// AWS-managed policy is owned by AWS: its account segment is the literal
    /// [`AWS_MANAGED_POLICY_ACCOUNT`]. The rest of the ARN is the same grammar
    /// [`policy_arn`] builds and [`parse_policy_arn`] reads.
    pub fn arn(&self) -> String {
        format!(
            "arn:aws:iam::{AWS_MANAGED_POLICY_ACCOUNT}:policy{}{}",
            self.path, self.policy_name
        )
    }

    /// Whether AWS reserves this policy for the service-linked role it was written
    /// for, so no identity of an account may take it as a permissions policy or as a
    /// permissions boundary — "Amazon Web Services service role policies can only be
    /// attached to the service-linked role for that service"
    /// (`PolicyNotAttachableException`).
    ///
    /// The reservation is the PATH AWS files the policy under
    /// ([`SERVICE_LINKED_ROLE_PATH_PREFIX`]), which is why it is derived rather than
    /// carried: it holds for every policy under that path, including the ones this
    /// catalog does not carry. It is a different question from what
    /// [`Self::is_attachable`] reports, which is the flag AWS publishes for the policy.
    pub fn is_reserved_for_service_linked_role(&self) -> bool {
        is_service_linked_role_path(self.path)
    }

    /// This entry as a managed policy record: the `Policy` metadata every reader
    /// reports, plus the single version `GetPolicyVersion` serves.
    ///
    /// The two counts are the caller's, not the catalog's — they are what the
    /// account's own attachments and permissions boundaries make them, which is why
    /// they are passed in (see
    /// [`ComAmazonawsIamAwsidentitymanagementv20100508State::resolve_policy`]).
    pub(super) fn record(&self, attachment_count: i32, permissions_boundary_usage_count: i32) -> ManagedPolicy {
        let published = published_instant(self.published);
        let revised = published_instant(self.revised);
        let version = PolicyVersion {
            document: self.document.map(ToString::to_string),
            version_id: Some(self.default_version_id.to_string()),
            is_default_version: true,
            // The version in force came into being when the policy was last revised,
            // which is the instant that revision is published under.
            create_date: revised,
        };
        ManagedPolicy {
            policy: Policy {
                arn: Some(self.arn()),
                policy_id: Some(self.policy_id.to_string()),
                policy_name: Some(self.policy_name.to_string()),
                path: Some(self.path.to_string()),
                default_version_id: Some(self.default_version_id.to_string()),
                attachment_count: Some(attachment_count),
                permissions_boundary_usage_count: Some(permissions_boundary_usage_count),
                // "Specifies whether the policy can be attached to an IAM user,
                // group, or role" (`Policy$IsAttachable`): the flag AWS publishes for
                // this policy, carried per entry.
                is_attachable: self.is_attachable,
                // See the type's documentation: AWS's prose is not carried.
                description: None,
                create_date: published,
                update_date: revised,
                // An AWS-managed policy carries no tags: tagging is an account
                // operation on an account's own resource.
                tags: None,
            },
            versions: [(self.default_version_id.to_string(), version)]
                .into_iter()
                .collect(),
        }
    }
}

/// The instant a catalog entry's published timestamp names, or `None` when the text is
/// not an ISO 8601 date-time.
///
/// The calendar conversion comes from the one text-timestamp reader this crate holds
/// ([`parse_xs_date_time`]), so a catalog instant and a timestamp read off a request are
/// read the same way. The suite asserts every entry's two instants resolve, which is what
/// keeps a mistyped entry from reporting a policy with no dates at all.
fn published_instant(text: &str) -> Option<::aws_smithy_types::DateTime> {
    parse_xs_date_time(text)
}

/// The catalog entry `arn` names, or `None` when `arn` names no AWS-managed policy
/// this emulator carries.
///
/// The ARN is read through the one grammar this crate holds
/// ([`parse_policy_arn`]), so a value that is not a managed-policy ARN at all names
/// nothing here either; the account segment is what says the ARN is in AWS's
/// namespace rather than an account's, and the entry answers only when the ARN asked
/// for names IT ([`same_policy_arn`]: the path as published, the name whatever case it
/// is spelled in) — the same identity test
/// [`ComAmazonawsIamAwsidentitymanagementv20100508State::policy_by_arn`] applies to
/// the account's policies.
pub fn aws_managed_policy(arn: &str) -> Option<&'static AwsManagedPolicy> {
    let parsed = parse_policy_arn(arn)?;
    if parsed.account != AWS_MANAGED_POLICY_ACCOUNT {
        return None;
    }
    AWS_MANAGED_POLICIES
        .iter()
        .find(|entry| {
            entry.path == parsed.path
                && entry.policy_name.eq_ignore_ascii_case(&parsed.policy_name)
        })
        .filter(|entry| same_policy_arn(&entry.arn(), arn))
}

/// Whether `arn` is an ARN in AWS's own managed-policy namespace — well formed and
/// carrying [`AWS_MANAGED_POLICY_ACCOUNT`] as its account — whether or not
/// [`AWS_MANAGED_POLICIES`] carries that policy.
///
/// This is what separates "AWS owns this policy" from "this account owns it": the
/// write operations refuse an AWS-owned ARN as an out-of-range value for their
/// parameter rather than as a missing entity, because no account can create, change
/// or delete a policy AWS owns.
pub fn is_aws_managed_policy_arn(arn: &str) -> bool {
    parse_policy_arn(arn).is_some_and(|parsed| parsed.account == AWS_MANAGED_POLICY_ACCOUNT)
}

/// What IAM answers a TAG call addressed to a policy outside the account's own policy
/// domain with — an ARN in AWS's own managed-policy namespace
/// ([`is_aws_managed_policy_arn`]).
///
/// Entirely fixed text: the sentence states that the DOMAIN the addressed policy lives in
/// does not support tags at all, so it names neither the policy nor the tags the request
/// carried, and it is the same sentence whether the request was adding tags or removing
/// them — what it reports is a fact about the domain, not about the call.
pub const POLICY_TAGS_UNSUPPORTED_DOMAIN: &str = "Tags not supported for policies in this domain";

/// The friendly name AWS publishes the policy granting FULL administrative access to an
/// account under.
///
/// It is the attachment an account's administrator identity carries, which is what the IAM
/// user this emulator's published credential belongs to holds
/// ([`ComAmazonawsIamAwsidentitymanagementv20100508State::default`]). Named here, beside the
/// catalog entry it resolves to through [`aws_managed_policy_named`], so the ARN that
/// attachment is held under is the catalog's own rather than a second spelling of it.
pub const ADMINISTRATOR_ACCESS_POLICY_NAME: &str = "AdministratorAccess";

/// The catalog entry published under the friendly name `policy_name`, whatever path
/// AWS files it under, or `None` when the catalog carries no policy of that name.
///
/// A managed policy's friendly name identifies ONE policy in the namespace that owns
/// it — IAM holds a single policy per name whichever path it is filed under, which is
/// why the account's own policies are keyed by name alone
/// ([`ComAmazonawsIamAwsidentitymanagementv20100508State::policies`]) — so the name is
/// enough to say WHICH policy an ARN means to name, and the entry it answers with is
/// the one whose path that ARN has to carry to name it.
///
/// Matched without regard to ASCII case, the folding every IAM name is keyed under
/// ([`name_key`]).
pub fn aws_managed_policy_named(policy_name: &str) -> Option<&'static AwsManagedPolicy> {
    AWS_MANAGED_POLICIES
        .iter()
        .find(|entry| entry.policy_name.eq_ignore_ascii_case(policy_name))
}

/// Whether `arn`, an ARN in AWS's own managed-policy namespace, names a policy this
/// emulator's catalog CARRIES.
///
/// An AWS-managed policy is not account state, so what the account holds says nothing
/// about it; the catalog does. A policy's identity is its path AND its friendly name
/// (the two its ARN spells), and a name names one policy
/// ([`aws_managed_policy_named`]), so an ARN that spells a carried policy's name under
/// any other path is carried by no entry — the path is not a hint AWS ignores, it is
/// part of the published identifier.
///
/// [`AWS_MANAGED_POLICIES`] is what this emulator knows of that namespace: AWS publishes the
/// namespace and adds to it, so being short of AWS's full list is a gap in what this emulator
/// knows, closed by ADDING the missing entry. It is nevertheless the resolution every member
/// taking a `PolicyArn` in that namespace goes through
/// ([`ComAmazonawsIamAwsidentitymanagementv20100508State::managed_policy_exists`]), because an
/// ARN answered as published is one an attach may put on an identity and every read would then
/// report as absent. What the catalog decides is therefore both whether such a policy EXISTS
/// here and what can be READ of it — its metadata, its versions and its document, which a read
/// resolves through [`aws_managed_policy`]. This predicate is that membership question;
/// growing what the namespace holds is done by ADDING an entry (its document included, or
/// [`AwsManagedPolicy::document`] left unheld where only its publication is known).
pub fn is_published_aws_managed_policy_arn(arn: &str) -> bool {
    let Some(parsed) = parse_policy_arn(arn) else {
        return false;
    };
    if parsed.account != AWS_MANAGED_POLICY_ACCOUNT {
        return false;
    }
    aws_managed_policy_named(&parsed.policy_name)
        .is_some_and(|entry| same_policy_arn(&entry.arn(), arn))
}
