// SPDX-License-Identifier: CC0-1.0

//! The ARN grammar every ARN-valued INPUT member of this service accepts, and the refusal
//! a value outside it earns.
//!
//! RULE: a value that is not a well-formed MPA ARN of the kind its member carries is
//! refused by the OPERATION, on its modelled error channel — `ValidationException` (400)
//! carrying the one sentence this service words the malformed-ARN class with
//! ([`super::invalid_arn`]) — and never by the framework's constraint boundary.
//!
//! WHY THE OPERATION AND NOT THE BOUNDARY. Status, error code and sentence are the same
//! either way, but only a modelled error is serialized through the error SHAPE, so only it
//! publishes the sentence under the member the model declares for it
//! (`ValidationException$Message`, `@required`, `@length(max: 1000)`, no `jsonName`, from
//! `smithy_query(query="shape",shape="ValidationException")`). A refusal raised at the
//! boundary is rendered by the protocol's pre-handler envelope instead, which writes the
//! message under a key of its own that is not a member of the shape at all: a client
//! deserializing the refusal against `ValidationException` then finds its one required
//! member absent and reads no message. So every member that carries an ARN is taken OFF
//! the boundary — `skip_validation` for that member on its input shape in
//! `crate::ops::types` — and judged here, which also makes the malformed-ARN class ONE
//! rule for the whole service: the members the model gives an ARN `@pattern` are now
//! refused exactly where the members it gives none always were
//! ([`super::screen_resource_arn`] for `ResourceArn`,
//! [`super::screen_identity_source_arn`] for the member that addresses an identity source,
//! [`super::malformed_approver_identity_source`] for an approver's identity source).
//!
//! Each grammar below reproduces its member's own modelled `@pattern` and `@length`, named
//! on the function, so what this service accepts cannot drift from what the model
//! declares. A `@length` measures a string in CHARACTERS, so every length bound below is
//! read in characters and never in bytes: every ARN pattern of this service puts a class
//! in the partition position that admits a character outside ASCII, so a bound counted in
//! bytes would refuse a value the member's own pattern and length admit.
//!
//! A member whose ARN names one of this service's own account-owned resources is
//! read through the ordered screen [`screen_addressed_arn`] fixes — the ARN grammar (400)
//! before the account boundary (403) — the same order [`super::screen_resource_arn`]
//! applies, so a value that is not an ARN at all is told so and a caller asking about
//! another account's resource is never told whether it exists.

use super::*;

/// Longest ARN a member that ADDRESSES one of this service's own resources may carry:
/// `ApprovalTeamArn` and `SessionArn` are both `@length(min: 20, max: 2048)`
/// (`smithy_query(query="shape",shape="ApprovalTeamArn,SessionArn")`), counted in
/// CHARACTERS, the unit this module's header states for every bound in it. The lower bound
/// needs no check of its own: the shortest value either pattern admits
/// (`arn:aws:mpa:<region>:<12 digits>:approval-team/<id>`) is already past 20 characters.
const MAX_ADDRESSED_ARN: usize = 2048;

/// Longest ARN a policy-valued member may carry: `UnqualifiedPolicyArn` and
/// `QualifiedPolicyArn` are both `@length(max: 1224)`
/// (`smithy_query(query="shape",shape="UnqualifiedPolicyArn,QualifiedPolicyArn")`), counted
/// in CHARACTERS, the same unit — their partition field is the any-character class
/// `.{1,63}`, so the unit is observable on these members as it is on the addressed ones.
const MAX_POLICY_REFERENCE: usize = 1224;

/// Longest ARN an `IdcInstanceArn` may carry, from its `@length(min: 20, max: 2048)`
/// (`smithy_query(query="shape",shape="IdcInstanceArn")`), in characters. The lower bound
/// is implied by the pattern, whose literal text alone runs past 20 characters.
const MAX_IDC_INSTANCE_ARN: usize = 2048;

/// The literal the resource field of an IAM Identity Center instance's ARN starts with,
/// from `IdcInstanceArn`'s pattern
/// (`^arn:.+:sso:::instance/(?:sso)?ins-[a-zA-Z0-9-.]{16}$`): the `sso` service, a global
/// AWS-owned resource (empty region and account), and the `instance/` resource kind.
const IDC_INSTANCE_INFIX: &str = ":sso:::instance/";

/// The optional `sso` prefix that same pattern allows in front of an instance id
/// (`(?:sso)?ins-`).
const IDC_INSTANCE_ID_ALIAS: &str = "sso";

/// The literal every IAM Identity Center instance id starts with (`ins-`).
const IDC_INSTANCE_ID_PREFIX: &str = "ins-";

/// Characters in an instance id after its prefix, from the `[a-zA-Z0-9-.]{16}` the pattern
/// fixes: exactly this many, never fewer and never more.
const IDC_INSTANCE_ID_BODY: usize = 16;

/// The resource field of an ARN of one of this service's REGIONAL, ACCOUNT-OWNED
/// resources, or `None` when `arn` is not one.
///
/// The five fields every such ARN of this service shares, as `ApprovalTeamArn`'s own
/// pattern spells them (`^arn:aws(-[^:]+)?:mpa:[a-z0-9-]{1,20}:[0-9]{12}:…$`): the `arn`
/// prefix, a partition, this service's namespace, a region and a twelve-digit account.
/// What the resource field must then hold is the caller's question —
/// [`is_service_resource_arn`] for a one-segment resource id, [`is_session_arn`] for the
/// two-segment resource a session's ARN carries.
pub(super) fn service_resource_field(arn: &str) -> Option<&str> {
    let mut fields = arn.splitn(6, ':');
    if fields.next() != Some("arn") {
        return None;
    }
    if !fields.next().is_some_and(is_arn_partition) {
        return None;
    }
    if fields.next() != Some(SERVICE_ACTION_PREFIX) {
        return None;
    }
    if !fields.next().is_some_and(is_arn_region) {
        return None;
    }
    if !fields.next().is_some_and(is_arn_account_id) {
        return None;
    }
    fields.next()
}

/// Whether `arn` is an approval team's ARN in the whole grammar
/// `GetApprovalTeamRequest$Arn` declares: the `ApprovalTeamArn` pattern
/// `^arn:aws(-[^:]+)?:mpa:[a-z0-9-]{1,20}:[0-9]{12}:approval-team/[a-zA-Z0-9._-]+$`
/// within `@length(max: 2048)`.
///
/// The one grammar every member that addresses an approval team takes — `Arn` on
/// `GetApprovalTeam`, `UpdateApprovalTeam`, `StartActiveApprovalTeamDeletion`,
/// `StartApprovalTeamBaseline` and `DeleteInactiveApprovalTeamVersion`, and
/// `ApprovalTeamArn` on `ListSessions` — so no two of them can disagree about which values
/// name a team at all.
#[must_use]
pub fn is_approval_team_arn(arn: &str) -> bool {
    arn.chars().count() <= MAX_ADDRESSED_ARN
        && is_service_resource_arn(arn, APPROVAL_TEAM_RESOURCE)
}

/// Whether `arn` is a session's ARN in the whole grammar `SessionArn` declares:
/// `^arn:aws(-[^:]+)?:mpa:[a-z0-9-]{1,20}:[0-9]{12}:session/[a-zA-Z0-9._-]+/[a-zA-Z0-9_-]+$`
/// within `@length(max: 2048)`.
///
/// A session's resource field carries TWO segments — the approval team the session belongs
/// to and the session's own id, which is why [`is_service_resource_arn`] (one segment) does
/// not answer this — and the two take different character classes: a team name may carry a
/// `.`, a session id may not.
#[must_use]
pub fn is_session_arn(arn: &str) -> bool {
    if arn.chars().count() > MAX_ADDRESSED_ARN {
        return false;
    }
    let Some(path) = service_resource_field(arn)
        .and_then(|resource| resource.strip_prefix(SESSION_RESOURCE))
        .and_then(|rest| rest.strip_prefix('/'))
    else {
        return false;
    };
    // Neither segment's class admits `/`, so the first one ends the team name and anything
    // further left in the second is refused by its own class.
    let Some((team, session)) = path.split_once('/') else {
        return false;
    };
    is_arn_resource_id(team) && is_session_id(session)
}

/// Whether `segment` fits the `[a-zA-Z0-9_-]+` session-id segment `SessionArn`'s pattern
/// declares — the team-name segment in front of it also admits `.`, this one does not.
fn is_session_id(segment: &str) -> bool {
    !segment.is_empty()
        && segment
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

/// Whether `arn` is a QUALIFIED policy reference in the whole grammar
/// `QualifiedPolicyArn` declares — an unqualified policy ARN followed by `/<version>`,
/// where the version is `$DEFAULT` or decimal digits
/// (`…/[a-zA-Z0-9_\.-]{1,1023}/(?:[\d]+|\$DEFAULT)$`) — within `@length(max: 1224)`.
///
/// The grammar of both members that carry one: `GetPolicyVersion$PolicyVersionArn`, which
/// ADDRESSES a version, and `PolicyReference$PolicyArn`, which ATTACHES one to a team.
///
/// It is the FORM alone, exactly as the member's own `@pattern` fixes it: a reference
/// whose version segment is digits the catalog holds no version under — `0`, below
/// `PolicyVersionId`'s `range(min: 1)`, or one past every version a policy has — is a
/// reference this member admits and a lookup that resolves to nothing
/// ([`parse_policy_version_arn`] is where a version is resolved), not a malformed ARN.
#[must_use]
pub fn is_qualified_policy_arn(arn: &str) -> bool {
    if arn.chars().count() > MAX_POLICY_REFERENCE {
        return false;
    }
    let Some((policy_arn, version)) = arn.rsplit_once('/') else {
        return false;
    };
    is_policy_arn(policy_arn) && is_policy_version_segment(version)
}

/// Whether `segment` fits the `(?:[\d]+|\$DEFAULT)` version segment
/// `QualifiedPolicyArn`'s pattern declares.
fn is_policy_version_segment(segment: &str) -> bool {
    segment == DEFAULT_POLICY_VERSION
        || (!segment.is_empty() && segment.bytes().all(|byte| byte.is_ascii_digit()))
}

/// Whether `arn` is an UNQUALIFIED policy ARN in the whole grammar
/// `UnqualifiedPolicyArn` declares — `arn:<partition>:mpa:::aws:policy/<Category>/<Name>`,
/// whose partition field is the any-character class `.{1,63}`, and no version segment
/// ([`is_policy_arn`]) — within `@length(max: 1224)`.
///
/// The grammar `ListPolicyVersions$PolicyArn` takes: it names the policy whose versions
/// are listed, so a reference that already names one version is outside it.
#[must_use]
pub fn is_unqualified_policy_arn(arn: &str) -> bool {
    arn.chars().count() <= MAX_POLICY_REFERENCE && is_policy_arn(arn)
}

/// Whether `arn` is an IAM Identity Center instance's ARN in the whole grammar
/// `IdcInstanceArn` declares: `^arn:.+:sso:::instance/(?:sso)?ins-[a-zA-Z0-9-.]{16}$`
/// within `@length(max: 2048)`.
///
/// The partition field is `.+` — any non-empty text a line terminator aside, colons
/// included ([`is_any_character_partition`]) — so the resource is located from the LAST
/// occurrence of the `sso` instance infix, which is what that greedy expression matches.
/// The instance is AWS-owned and global, so its region and account fields are empty and
/// there is no account boundary to read off it.
#[must_use]
pub fn is_idc_instance_arn(arn: &str) -> bool {
    if arn.chars().count() > MAX_IDC_INSTANCE_ARN {
        return false;
    }
    let Some(rest) = arn.strip_prefix("arn:") else {
        return false;
    };
    let Some((partition, id)) = rest.rsplit_once(IDC_INSTANCE_INFIX) else {
        return false;
    };
    // `.+` bounds the partition only by the member's own `@length`, read above.
    if !is_any_character_partition(partition, MAX_IDC_INSTANCE_ARN) {
        return false;
    }
    let id = id.strip_prefix(IDC_INSTANCE_ID_ALIAS).unwrap_or(id);
    id.strip_prefix(IDC_INSTANCE_ID_PREFIX).is_some_and(|body| {
        body.len() == IDC_INSTANCE_ID_BODY
            && body
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'.')
    })
}

/// Whether an operation ADDRESSED BY one of this service's own resource ARNs may act on
/// `arn`, decided in the ONE order every such operation applies. `action` is the
/// operation's name (`Self::NAME` in a handler), which an authorization refusal names as
/// the IAM action `mpa:<action>`.
///
/// 1. The ARN GRAMMAR (`grammar`, the member's own) — a value outside it identifies no
///    resource at all, so no owner can be read out of it: `ValidationException` (400) with
///    the one malformed-ARN sentence ([`super::invalid_arn`]), which names neither the
///    member nor the grammar.
/// 2. The ACCOUNT BOUNDARY ([`authorize_resource_arn`]) — an ARN whose account field is
///    not the caller's is an AUTHORIZATION decision, read off the ARN itself before
///    anything about the resource it names is: `AccessDeniedException` (403).
///
/// Both precede every lookup, and in this order — the same one
/// [`super::screen_resource_arn`] fixes for `ResourceArn`, so the whole service decides
/// these two classes alike.
pub fn screen_addressed_arn(
    action: &str,
    arn: &str,
    grammar: impl Fn(&str) -> bool,
) -> Result<(), ResourceArnRefusal> {
    if !grammar(arn) {
        return Err(ResourceArnRefusal::Invalid(invalid_arn()));
    }
    authorize_resource_arn(action, arn).map_err(ResourceArnRefusal::Denied)?;
    Ok(())
}

/// [`screen_addressed_arn`] for a member that addresses an APPROVAL TEAM
/// ([`is_approval_team_arn`]).
pub fn screen_approval_team_arn(action: &str, arn: &str) -> Result<(), ResourceArnRefusal> {
    screen_addressed_arn(action, arn, is_approval_team_arn)
}

/// [`screen_addressed_arn`] for a member that addresses a SESSION ([`is_session_arn`]).
///
/// Whether a session the ARN names EXISTS is decided afterwards, and is not disclosed:
/// see [`ComAmazonawsMpaAwsfluffycoreserviceState::visible_session`].
pub fn screen_session_arn(action: &str, arn: &str) -> Result<(), ResourceArnRefusal> {
    screen_addressed_arn(action, arn, is_session_arn)
}

/// The malformed-ARN refusal ([`super::invalid_arn`], 400) a value carried by a member
/// documented to hold an ARN earns when it is outside that member's grammar, or `None`
/// when it is inside it.
///
/// A POLICY-valued member has no account boundary to decide — a policy and its versions
/// are AWS-owned and global — so the grammar is the whole screen, and it is read before
/// the catalog is: a value that is not a policy reference at all names no version whatever
/// the catalog holds.
#[must_use]
fn malformed_arn(arn: &str, grammar: impl Fn(&str) -> bool) -> Option<ValidationException> {
    (!grammar(arn)).then(invalid_arn)
}

/// The refusal `GetPolicyVersion$PolicyVersionArn` earns for a value that is not a
/// qualified policy reference ([`is_qualified_policy_arn`]).
#[must_use]
pub fn malformed_policy_version_arn(arn: &str) -> Option<ValidationException> {
    malformed_arn(arn, is_qualified_policy_arn)
}

/// The refusal `ListPolicyVersions$PolicyArn` earns for a value that is not an unqualified
/// policy ARN ([`is_unqualified_policy_arn`]).
#[must_use]
pub fn malformed_policy_arn(arn: &str) -> Option<ValidationException> {
    malformed_arn(arn, is_unqualified_policy_arn)
}

/// The refusal a `Policies` list earns when any `PolicyReference$PolicyArn` in it is not a
/// qualified policy reference ([`is_qualified_policy_arn`]), or `None` when every entry is
/// one.
///
/// Read before the attach gate
/// ([`ComAmazonawsMpaAwsfluffycoreserviceState::unattachable_policy_reference`]): a value
/// that is not a policy reference at all is the malformed-ARN class, not a reference the
/// catalog happens not to hold.
#[must_use]
pub fn malformed_policy_reference<'a, I>(policy_arns: I) -> Option<ValidationException>
where
    I: IntoIterator<Item = &'a str>,
{
    policy_arns
        .into_iter()
        .any(|arn| !is_qualified_policy_arn(arn))
        .then(invalid_arn)
}

/// The refusal `IamIdentityCenter$InstanceArn` earns for a value that is not an IAM
/// Identity Center instance's ARN ([`is_idc_instance_arn`]).
#[must_use]
pub fn malformed_idc_instance_arn(arn: &str) -> Option<ValidationException> {
    malformed_arn(arn, is_idc_instance_arn)
}
