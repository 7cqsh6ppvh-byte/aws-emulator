// SPDX-License-Identifier: CC0-1.0

//! The account's DEVICE DEFENDER AUDIT SUPPRESSIONS: what identifies one, the record one
//! holds, and what every reader of one reports.
//!
//! A suppression "filters out specific findings of a Device Defender audit"
//! (`smithy_query(query="shape",shape="AuditSuppression")`), and WHAT IT IS ABOUT is its
//! identity: every operation of the family addresses one by the PAIR `checkName` +
//! `resourceIdentifier`, both `@required` on the create, the read, the update and the
//! delete alike (`smithy_query(query="operation",operation="DescribeAuditSuppression")`),
//! and the family models no id, name or ARN of its own. So the store is keyed by that pair
//! ([`AuditSuppressionKey`]) rather than by a name a caller chose.
//!
//! `BTreeMap` (not `HashMap`) because `ListAuditSuppressions` is `@paginated` and a page
//! boundary is only meaningful over a stable order — the reason every other record in this
//! store is ordered.
//!
//! One record carries everything a reader hands back, so `DescribeAuditSuppression` after
//! `CreateAuditSuppression` reports the created suppression member for member: a reader
//! clones what the writer stored and the two cannot drift.
//!
//! THE KEY IS THE IDENTIFIER CANONICALISED, not the JSON a request happened to send. A
//! `ResourceIdentifier` is a flat set of optional members plus two nested identifiers, and
//! a nested identifier none of whose members is set names nothing at all — so the key
//! flattens the pair ([`AuditSuppressionKey::of`]) and two requests that identify the same
//! resource address the same suppression however the client spelled the absent parts. An
//! identifier that identifies NO resource is refused ([`AuditSuppressionRefusal`]): it is
//! "information that identifies the noncompliant resource", so nothing is what it cannot
//! be the identity of.
//!
//! Which CHECK a suppression may be created for is the catalog of audit checks
//! ([`super::AUDIT_CHECK_NAMES`]) — `checkName` is "an audit check name" — and a name
//! outside it is refused in the one wording this crate states an unknown check in
//! ([`super::AuditConfigurationRefusal::UnknownCheck`]), so the suppression family and the
//! audit configuration cannot disagree about what an audit check is. Whether the account
//! has ENABLED that check is deliberately NOT a condition here, unlike the checks an audit
//! TASK performs ([`super::audit_tasks::targetable_checks`]): a suppression records that a
//! finding is to be filtered out whenever the check runs, so it outlives any one setting of
//! that check.
//!
//! An `expirationDate` is kept exactly as the writer supplied it — "the epoch timestamp in
//! seconds at which this suppression expires" — and no reader of this store treats a date
//! that has passed as a record that is gone: the model documents no such removal, and the
//! stored suppression is what every later call reports.
//!
//! HOW LONG A SUPPRESSION LASTS is ONE definition stated in two alternative members
//! ([`AuditSuppressionExpiration`]): an `expirationDate` the suppression expires at, or the
//! `suppressIndefinitely` flag set, never both and never neither. It is a property of the
//! request alone, so it is read BEFORE the pair a request addresses, and a writer that
//! states either member states the whole definition — which is why an update replaces both
//! members together ([`RegisteredAuditSuppression::apply_update`]).
//!
//! A suppression's identity is also what a refusal about it REPORTS, and only one half of
//! the pair is a name: the other is a structure, which a message states as the JSON object
//! of the members it names ([`resource_identifier_json`]).

use std::collections::BTreeMap;

use crate::ops::types::{
    AuditSuppression, DescribeAuditSuppressionOutput, IssuerCertificateIdentifier,
    PolicyVersionIdentifier, ResourceIdentifier,
};

/// How many audit suppressions this emulator keeps for the account.
///
/// AWS publishes a service quota on an account's audit suppressions; the exact figure is
/// not in the model, so this is the emulator's own ceiling on a store a caller can grow —
/// the same reason [`super::MAX_SCHEDULED_AUDITS`] exists — and `CreateAuditSuppression`
/// past it refuses with the modelled `LimitExceededException` rather than growing without
/// bound.
pub const MAX_AUDIT_SUPPRESSIONS: usize = 1000;

/// The input member every operation of this family carries the audit check at —
/// `smithy_query(query="operation",operation="DescribeAuditSuppression")`: `checkName`,
/// `@required` — which is what this family's not-found sentence names.
pub const AUDIT_SUPPRESSION_CHECK_NAME_MEMBER: &str = "checkName";

/// The input member every operation of this family carries the suppressed resource at:
/// `resourceIdentifier`, `@required`, the other half of a suppression's identity.
pub const AUDIT_SUPPRESSION_RESOURCE_MEMBER: &str = "resourceIdentifier";

/// A `ResourceIdentifier` as a message states it: the JSON object of the members it names.
///
/// One half of a suppression's identity is a structure rather than a name, so a sentence
/// about the pair reports it the way the wire carries it — the members the request named, in
/// the order the model declares them
/// (`smithy_query(query="shape",shape="ResourceIdentifier")`), with the two nested
/// identifiers as nested objects and nothing the request left out.
pub fn resource_identifier_json(resource_identifier: &ResourceIdentifier) -> String {
    let mut members = Vec::new();
    json_member(
        &mut members,
        "deviceCertificateId",
        resource_identifier.device_certificate_id.as_deref(),
    );
    json_member(
        &mut members,
        "caCertificateId",
        resource_identifier.ca_certificate_id.as_deref(),
    );
    json_member(
        &mut members,
        "cognitoIdentityPoolId",
        resource_identifier.cognito_identity_pool_id.as_deref(),
    );
    json_member(
        &mut members,
        "clientId",
        resource_identifier.client_id.as_deref(),
    );
    if let Some(policy_version) = &resource_identifier.policy_version_identifier {
        let mut nested = Vec::new();
        json_member(&mut nested, "policyName", policy_version.policy_name.as_deref());
        json_member(
            &mut nested,
            "policyVersionId",
            policy_version.policy_version_id.as_deref(),
        );
        members.push(format!(
            "{}:{}",
            json_text("policyVersionIdentifier"),
            json_object(&nested)
        ));
    }
    json_member(&mut members, "account", resource_identifier.account.as_deref());
    json_member(
        &mut members,
        "iamRoleArn",
        resource_identifier.iam_role_arn.as_deref(),
    );
    json_member(
        &mut members,
        "roleAliasArn",
        resource_identifier.role_alias_arn.as_deref(),
    );
    if let Some(issuer) = &resource_identifier.issuer_certificate_identifier {
        let mut nested = Vec::new();
        json_member(
            &mut nested,
            "issuerCertificateSubject",
            issuer.issuer_certificate_subject.as_deref(),
        );
        json_member(&mut nested, "issuerId", issuer.issuer_id.as_deref());
        json_member(
            &mut nested,
            "issuerCertificateSerialNumber",
            issuer.issuer_certificate_serial_number.as_deref(),
        );
        members.push(format!(
            "{}:{}",
            json_text("issuerCertificateIdentifier"),
            json_object(&nested)
        ));
    }
    json_member(
        &mut members,
        "deviceCertificateArn",
        resource_identifier.device_certificate_arn.as_deref(),
    );
    json_object(&members)
}

/// One string as JSON: quoted and escaped, so a value carrying a quote or a backslash is
/// still the JSON text of that value.
fn json_text(value: &str) -> String {
    ::serde_json::Value::String(value.to_string()).to_string()
}

/// Append `name`: `value` to an object's members when the request named it, and nothing when
/// it did not — a member left out is not part of what identifies the resource.
fn json_member(members: &mut Vec<String>, name: &str, value: Option<&str>) {
    if let Some(value) = value {
        members.push(format!("{}:{}", json_text(name), json_text(value)));
    }
}

/// The members collected into one JSON object, in the order they were appended.
fn json_object(members: &[String]) -> String {
    format!("{{{}}}", members.join(","))
}

/// HOW LONG a suppression lasts: the instant it expires at, or the indefinite flag.
///
/// The two are ALTERNATIVES — "the epoch timestamp in seconds at which this suppression
/// expires" against "indicates whether a suppression should exist indefinitely or not" — so
/// a request that states both, or states neither, defines no expiration at all and is
/// refused ([`audit_suppression_expiration`]); the flag left `false` is no definition
/// either, since only setting it says the suppression never expires.
#[derive(Debug, Clone, Copy, Default)]
pub struct AuditSuppressionExpiration {
    /// "The epoch timestamp in seconds at which this suppression expires", when the writer
    /// stated one.
    pub expiration_date: Option<::aws_smithy_types::DateTime>,
    /// "Indicates whether a suppression should exist indefinitely or not", as the writer
    /// stated it.
    pub suppress_indefinitely: Option<bool>,
}

impl AuditSuppressionExpiration {
    /// Is exactly ONE of the two alternatives stated — a date to expire at, or the flag set?
    fn defines_an_expiration(&self) -> bool {
        self.expiration_date.is_some() != (self.suppress_indefinitely == Some(true))
    }
}

/// The expiration definition a request states, or why it states none.
///
/// Read before the pair a request addresses, because WHAT the request asks for is a property
/// of the request alone: whichever check or resource it names, a request whose expiration
/// definition is neither alternative is refused for that definition.
pub fn audit_suppression_expiration(
    expiration_date: Option<::aws_smithy_types::DateTime>,
    suppress_indefinitely: Option<bool>,
) -> Result<AuditSuppressionExpiration, AuditSuppressionRefusal> {
    let expiration = AuditSuppressionExpiration {
        expiration_date,
        suppress_indefinitely,
    };
    if !expiration.defines_an_expiration() {
        return Err(AuditSuppressionRefusal::UndefinedExpiration);
    }
    Ok(expiration)
}

/// The expiration definition an UPDATE redefines a suppression's expiration to, `None` when
/// it names neither member and so redefines nothing.
///
/// An update "updates" a suppression rather than replacing it, so a definition it does not
/// state leaves the stored one as it was; one it DOES state is read by the same rule a
/// create's is, so no write can leave a record stating both alternatives or neither.
pub fn audit_suppression_expiration_change(
    expiration_date: Option<::aws_smithy_types::DateTime>,
    suppress_indefinitely: Option<bool>,
) -> Result<Option<AuditSuppressionExpiration>, AuditSuppressionRefusal> {
    if expiration_date.is_none() && suppress_indefinitely.is_none() {
        return Ok(None);
    }
    audit_suppression_expiration(expiration_date, suppress_indefinitely).map(Some)
}

/// The identity of ONE audit suppression: the audit check it filters a finding of, and the
/// resource that finding is about.
///
/// Every member of the modelled `ResourceIdentifier` is flattened into one orderable key,
/// including the members of its two NESTED identifiers, so that a nested identifier left
/// out entirely and one sent with no member set are the same identity — neither names a
/// resource part. Ordered (`Ord`) because the store is a `BTreeMap`: a `@paginated` listing
/// of suppressions needs a stable order to cut a page on.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct AuditSuppressionKey {
    /// "An audit check name" — one of [`super::AUDIT_CHECK_NAMES`].
    pub check_name: String,
    /// "The ID of the certificate attached to the resource."
    pub device_certificate_id: Option<String>,
    /// "The ID of the CA certificate used to authorize the certificate."
    pub ca_certificate_id: Option<String>,
    /// "The ID of the Amazon Cognito identity pool."
    pub cognito_identity_pool_id: Option<String>,
    /// "The client ID."
    pub client_id: Option<String>,
    /// `policyVersionIdentifier$policyName` — "the name of the policy".
    pub policy_name: Option<String>,
    /// `policyVersionIdentifier$policyVersionId` — "the ID of the version of the policy
    /// associated with the resource".
    pub policy_version_id: Option<String>,
    /// "The account with which the resource is associated."
    pub account: Option<String>,
    /// "The ARN of the IAM role that has overly permissive actions."
    pub iam_role_arn: Option<String>,
    /// "The ARN of the role alias that has overly permissive actions."
    pub role_alias_arn: Option<String>,
    /// `issuerCertificateIdentifier$issuerCertificateSubject` — "the subject of the issuer
    /// certificate".
    pub issuer_certificate_subject: Option<String>,
    /// `issuerCertificateIdentifier$issuerId` — "the issuer ID".
    pub issuer_id: Option<String>,
    /// `issuerCertificateIdentifier$issuerCertificateSerialNumber` — "the issuer
    /// certificate serial number".
    pub issuer_certificate_serial_number: Option<String>,
    /// "The ARN of the identified device certificate."
    pub device_certificate_arn: Option<String>,
}

impl AuditSuppressionKey {
    /// The identity the pair `check_name` + `resource_identifier` addresses.
    ///
    /// The ONE reading of a suppression's identity: the create, the read and every other
    /// operation that addresses one builds its key here, so they cannot disagree about
    /// which record a request names.
    pub fn of(check_name: &str, resource_identifier: &ResourceIdentifier) -> Self {
        let policy_version = resource_identifier
            .policy_version_identifier
            .clone()
            .unwrap_or_default();
        let issuer = resource_identifier
            .issuer_certificate_identifier
            .clone()
            .unwrap_or_default();
        Self {
            check_name: check_name.to_string(),
            device_certificate_id: resource_identifier.device_certificate_id.clone(),
            ca_certificate_id: resource_identifier.ca_certificate_id.clone(),
            cognito_identity_pool_id: resource_identifier.cognito_identity_pool_id.clone(),
            client_id: resource_identifier.client_id.clone(),
            policy_name: policy_version.policy_name,
            policy_version_id: policy_version.policy_version_id,
            account: resource_identifier.account.clone(),
            iam_role_arn: resource_identifier.iam_role_arn.clone(),
            role_alias_arn: resource_identifier.role_alias_arn.clone(),
            issuer_certificate_subject: issuer.issuer_certificate_subject,
            issuer_id: issuer.issuer_id,
            issuer_certificate_serial_number: issuer.issuer_certificate_serial_number,
            device_certificate_arn: resource_identifier.device_certificate_arn.clone(),
        }
    }

    /// Does this key identify a resource at all — is any member of the identifier set?
    ///
    /// A `ResourceIdentifier` is "information that identifies the noncompliant resource",
    /// so one carrying no member identifies nothing and cannot be half of a suppression's
    /// identity.
    pub fn identifies_a_resource(&self) -> bool {
        [
            &self.device_certificate_id,
            &self.ca_certificate_id,
            &self.cognito_identity_pool_id,
            &self.client_id,
            &self.policy_name,
            &self.policy_version_id,
            &self.account,
            &self.iam_role_arn,
            &self.role_alias_arn,
            &self.issuer_certificate_subject,
            &self.issuer_id,
            &self.issuer_certificate_serial_number,
            &self.device_certificate_arn,
        ]
        .into_iter()
        .any(Option::is_some)
    }

    /// The identifier this key flattened, as a reader of the suppression reports it.
    ///
    /// The two NESTED identifiers are reported only when a member of one is set, so a
    /// reader states the parts that identify the resource and claims no empty identifier
    /// the writer never supplied.
    pub fn resource_identifier(&self) -> ResourceIdentifier {
        let policy_version_identifier = (self.policy_name.is_some()
            || self.policy_version_id.is_some())
        .then(|| PolicyVersionIdentifier {
            policy_name: self.policy_name.clone(),
            policy_version_id: self.policy_version_id.clone(),
        });
        let issuer_certificate_identifier = (self.issuer_certificate_subject.is_some()
            || self.issuer_id.is_some()
            || self.issuer_certificate_serial_number.is_some())
        .then(|| IssuerCertificateIdentifier {
            issuer_certificate_subject: self.issuer_certificate_subject.clone(),
            issuer_id: self.issuer_id.clone(),
            issuer_certificate_serial_number: self.issuer_certificate_serial_number.clone(),
        });
        ResourceIdentifier {
            device_certificate_id: self.device_certificate_id.clone(),
            ca_certificate_id: self.ca_certificate_id.clone(),
            cognito_identity_pool_id: self.cognito_identity_pool_id.clone(),
            client_id: self.client_id.clone(),
            policy_version_identifier,
            account: self.account.clone(),
            iam_role_arn: self.iam_role_arn.clone(),
            role_alias_arn: self.role_alias_arn.clone(),
            issuer_certificate_identifier,
            device_certificate_arn: self.device_certificate_arn.clone(),
        }
    }

    /// This suppression's POSITION among the suppressions that expire at the same instant.
    ///
    /// A page marker names a position rather than a record ([`super::page_of`]), and a
    /// position is ONE string, so the whole identifier is folded into one: the check name,
    /// then every member of the identifier the key flattened, each hex-encoded. Hex is what
    /// makes the fold injective — a member is an arbitrary string, which may carry the
    /// separator — and a member the identifier does not name is written as a marker no hex
    /// encoding produces, so a resource identified by an empty value and one that does not
    /// name that member at all occupy different positions.
    pub fn page_position(&self) -> String {
        let mut position = ::hex::encode(&self.check_name);
        for member in [
            &self.device_certificate_id,
            &self.ca_certificate_id,
            &self.cognito_identity_pool_id,
            &self.client_id,
            &self.policy_name,
            &self.policy_version_id,
            &self.account,
            &self.iam_role_arn,
            &self.role_alias_arn,
            &self.issuer_certificate_subject,
            &self.issuer_id,
            &self.issuer_certificate_serial_number,
            &self.device_certificate_arn,
        ] {
            position.push(POSITION_MEMBER_SEPARATOR);
            match member {
                Some(value) => position.push_str(&::hex::encode(value)),
                None => position.push(POSITION_ABSENT_MEMBER),
            }
        }
        position
    }
}

/// What separates one member of a suppression's listing position from the next. Neither a
/// hex digit nor [`POSITION_ABSENT_MEMBER`], so a position is read as the members it folds.
const POSITION_MEMBER_SEPARATOR: char = '/';

/// What stands at a member the identifier does NOT name: not a hex encoding of anything,
/// since every hex encoding is an even number of hex digits.
const POSITION_ABSENT_MEMBER: char = '-';

/// Why a request about an audit suppression names no suppression this service can address,
/// mapped to the operation's modelled `InvalidRequestException` ("The request is not
/// valid", HTTP 400) by the handler.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuditSuppressionRefusal {
    /// A `checkName` that names no audit check ([`super::AUDIT_CHECK_NAMES`]).
    UnknownCheck(String),
    /// A `resourceIdentifier` that identifies no resource at all — no member of it is set.
    UnidentifiedResource,
    /// An expiration definition that is neither alternative: both an `expirationDate` and a
    /// set `suppressIndefinitely` flag, or neither of them
    /// ([`AuditSuppressionExpiration`]).
    UndefinedExpiration,
}

impl AuditSuppressionRefusal {
    /// The message a handler refuses the request with: the member and the rule it broke, so
    /// the caller can fix the request from the text alone.
    pub fn message(&self) -> String {
        match self {
            // A name outside the catalog is ONE rule however it arrives, so it is worded
            // where the catalog lives and not a second time here — exactly as an audit
            // task's unknown check is ([`super::AuditTaskRefusal::UnknownCheck`]).
            Self::UnknownCheck(check_name) => {
                super::AuditConfigurationRefusal::UnknownCheck(check_name.clone()).message()
            }
            Self::UnidentifiedResource => {
                format!("{AUDIT_SUPPRESSION_RESOURCE_MEMBER} must identify a resource")
            }
            // Wholly fixed text: the rule is about the SHAPE of the definition rather than
            // about any value the request carried, so the sentence names the alternatives
            // and nothing of the request.
            Self::UndefinedExpiration => "Definition for suppression's expiration in request \
                 is invalid. Either set isSuppressIndefinitely flag to true or provide a \
                 valid expiration date but not both."
                .to_string(),
        }
    }
}

/// The identity the pair a request carried addresses, or why it addresses none.
///
/// Both halves are read here — the check is one of the account's audit checks, and the
/// identifier identifies a resource — so every operation of the family refuses the same
/// request the same way, and a refused request reaches no record.
pub fn audit_suppression_key(
    check_name: &str,
    resource_identifier: &ResourceIdentifier,
) -> Result<AuditSuppressionKey, AuditSuppressionRefusal> {
    if !super::is_audit_check(check_name) {
        return Err(AuditSuppressionRefusal::UnknownCheck(
            check_name.to_string(),
        ));
    }
    let key = AuditSuppressionKey::of(check_name, resource_identifier);
    if !key.identifies_a_resource() {
        return Err(AuditSuppressionRefusal::UnidentifiedResource);
    }
    Ok(key)
}

/// How this service states that the pair a request named is no audit suppression this
/// account holds.
///
/// A suppression is a DEVICE DEFENDER configuration resource, so the miss is stated in that
/// family's sentence ([`super::unresolved_resource_message`]): the fixed word `Resource`,
/// the input member the request carried the resource's name at, and ` was not found`, with
/// neither the account nor a terminating period. The member it names is the one half of
/// this family's identity that IS a name — the audit check — since the other half is a
/// structure rather than a name a sentence can state.
pub fn missing_audit_suppression_message(check_name: &str) -> String {
    super::unresolved_resource_message(AUDIT_SUPPRESSION_CHECK_NAME_MEMBER, check_name)
}

/// One audit suppression in the store, as this service persists it.
///
/// It holds what `DescribeAuditSuppression` reports member for member — the pair that
/// identifies it, how long it lasts and what it is for — plus the `clientRequestToken` the
/// create was made with, which the family documents as unique across an account's
/// suppressions. A reader clones this record, so the writer and the reader cannot drift.
#[derive(Debug, Clone)]
pub struct RegisteredAuditSuppression {
    /// The identity the create addressed; also this record's key in the store.
    pub key: AuditSuppressionKey,
    /// "The epoch timestamp in seconds at which this suppression expires", as the writer
    /// supplied it.
    pub expiration_date: Option<::aws_smithy_types::DateTime>,
    /// "Indicates whether a suppression should exist indefinitely or not."
    pub suppress_indefinitely: Option<bool>,
    /// "The description of the audit suppression."
    pub description: Option<String>,
    /// The `clientRequestToken` the create carried: "each audit supression must have a
    /// unique client request token", so the token a suppression was created with is part of
    /// the record and a second create under it is a conflict.
    pub client_request_token: String,
}

impl RegisteredAuditSuppression {
    /// A newly created suppression: the identity it addresses, the span it lasts for and
    /// the token it was created under.
    pub fn new(
        key: AuditSuppressionKey,
        expiration_date: Option<::aws_smithy_types::DateTime>,
        suppress_indefinitely: Option<bool>,
        description: Option<String>,
        client_request_token: String,
    ) -> Self {
        Self {
            key,
            expiration_date,
            suppress_indefinitely,
            description,
            client_request_token,
        }
    }

    /// Apply an update to this record: each member the request states replaces what the
    /// record carries, and a member it does not state leaves that part of the suppression as
    /// it was — the call being documented "updates a Device Defender audit suppression"
    /// rather than one that replaces the whole record.
    ///
    /// The two expiration members are ONE definition rather than two independent members, so
    /// an update that states either replaces both: a suppression that now expires at an
    /// instant is no longer indefinite, and one that is now indefinite expires at no instant.
    /// The identity — the pair — is what addressed this record, so no update changes it.
    pub fn apply_update(
        &mut self,
        expiration: Option<AuditSuppressionExpiration>,
        description: Option<String>,
    ) {
        if let Some(expiration) = expiration {
            self.expiration_date = expiration.expiration_date;
            self.suppress_indefinitely = expiration.suppress_indefinitely;
        }
        if let Some(description) = description {
            self.description = Some(description);
        }
    }

    /// The record as `DescribeAuditSuppression` reports it — every member of the stored
    /// record, so the read and the write cannot drift.
    pub fn to_description(&self) -> DescribeAuditSuppressionOutput {
        DescribeAuditSuppressionOutput {
            check_name: Some(self.key.check_name.clone()),
            resource_identifier: Some(self.key.resource_identifier()),
            expiration_date: self.expiration_date,
            suppress_indefinitely: self.suppress_indefinitely,
            description: self.description.clone(),
        }
    }

    /// The record as ONE ENTRY of a suppression listing — the modelled `AuditSuppression`,
    /// "filters out specific findings of a Device Defender audit", whose members are the
    /// ones the single-suppression reader reports, so a listed entry and
    /// `DescribeAuditSuppression` cannot drift.
    pub fn to_suppression(&self) -> AuditSuppression {
        AuditSuppression {
            check_name: self.key.check_name.clone(),
            resource_identifier: self.key.resource_identifier(),
            expiration_date: self.expiration_date,
            suppress_indefinitely: self.suppress_indefinitely,
            description: self.description.clone(),
        }
    }

    /// WHERE this suppression sits in a listing ordered by WHEN it expires.
    ///
    /// The ordering grain is the second, which is what the member is ("the epoch timestamp
    /// in seconds at which this suppression expires"), mapped onto the unsigned range the
    /// shared pager orders its rows by ([`super::position_listing_row`]) so that an instant
    /// before the epoch still sorts before a later one. A suppression that never expires
    /// takes the LAST position of all, which no dated one can reach: no instant it could
    /// expire at comes later.
    fn expiration_position(&self) -> u64 {
        match self.expiration_date {
            Some(expiration_date) => ((expiration_date.secs() as u64) ^ (1u64 << 63))
                .min(u64::MAX.saturating_sub(1)),
            None => u64::MAX,
        }
    }
}

/// How many suppressions one page of a listing carries when the request names no page size:
/// `ListAuditSuppressions$maxResults` is "the maximum number of results to return at one
/// time. The default is 25"
/// (`smithy_query(query="operation",operation="ListAuditSuppressions")`).
pub const DEFAULT_AUDIT_SUPPRESSION_PAGE_SIZE: i32 = 25;

/// WHICH of the account's suppressions a listing reports: the halves of the identity the
/// request filters on.
///
/// A listing carries `checkName` and `resourceIdentifier` as OPTIONAL members — unlike the
/// create and the single reader, where both halves are `@required`
/// (`smithy_query(query="operation",operation="ListAuditSuppressions")`) — so each is a
/// FILTER over the suppressions the account holds: a half the request states selects the
/// suppressions whose identity carries it, and a half it leaves out selects them all.
#[derive(Debug, Clone, Default)]
pub struct AuditSuppressionFilter {
    /// "An audit check name": the check a listing restricts itself to, when the request
    /// named one.
    check_name: Option<String>,
    /// "Information that identifies the noncompliant resource": the resource a listing
    /// restricts itself to, when the request named one.
    resource_identifier: Option<ResourceIdentifier>,
}

impl AuditSuppressionFilter {
    /// Does the suppression `key` identifies pass this filter — does its identity carry
    /// every half the request named?
    ///
    /// The resource half is compared CANONICALISED, through the one reading of an identifier
    /// this family has ([`AuditSuppressionKey::of`]), so a filter selects a suppression
    /// however the client spelled the parts it does not name.
    pub fn admits(&self, key: &AuditSuppressionKey) -> bool {
        if self
            .check_name
            .as_deref()
            .is_some_and(|check_name| check_name != key.check_name)
        {
            return false;
        }
        self.resource_identifier
            .as_ref()
            .is_none_or(|resource_identifier| {
                AuditSuppressionKey::of(&key.check_name, resource_identifier) == *key
            })
    }
}

/// The filter a listing request states, or why it states one this service cannot read.
///
/// Each half is read by the same rule the rest of the family reads it by — the check names
/// one of the audit checks, and the identifier identifies a resource — so a listing refuses
/// what a create and a single read refuse, rather than answering an empty page that would
/// read as "the account holds none like that".
pub fn audit_suppression_filter(
    check_name: Option<&str>,
    resource_identifier: Option<&ResourceIdentifier>,
) -> Result<AuditSuppressionFilter, AuditSuppressionRefusal> {
    if let Some(check_name) = check_name {
        if !super::is_audit_check(check_name) {
            return Err(AuditSuppressionRefusal::UnknownCheck(
                check_name.to_string(),
            ));
        }
    }
    if let Some(resource_identifier) = resource_identifier {
        if !AuditSuppressionKey::of("", resource_identifier).identifies_a_resource() {
            return Err(AuditSuppressionRefusal::UnidentifiedResource);
        }
    }
    Ok(AuditSuppressionFilter {
        check_name: check_name.map(str::to_string),
        resource_identifier: resource_identifier.cloned(),
    })
}

/// The suppressions `filter` admits, each beside the POSITION it occupies in the listing's
/// total order, ascending.
///
/// The listing's order is WHEN a suppression expires — `ascendingOrder` "determines whether
/// suppressions are listed in ascending order by expiration date or not" — and two
/// suppressions expiring in the same second are ordered by the identity that tells them
/// apart ([`AuditSuppressionKey::page_position`]). So the order is TOTAL in either
/// direction, which is what makes the page boundary meaningful: a marker names one position
/// in it ([`super::page_of`]).
pub fn audit_suppression_rows(
    suppressions: &BTreeMap<AuditSuppressionKey, RegisteredAuditSuppression>,
    filter: &AuditSuppressionFilter,
    ascending_order: bool,
) -> Vec<(String, AuditSuppression)> {
    let mut rows: Vec<(String, AuditSuppression)> = suppressions
        .iter()
        .filter(|(key, _)| filter.admits(key))
        .map(|(key, suppression)| {
            (
                super::position_listing_row(
                    suppression.expiration_position(),
                    ascending_order,
                    &key.page_position(),
                ),
                suppression.to_suppression(),
            )
        })
        .collect();
    rows.sort_by(|(left, _), (right, _)| left.cmp(right));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One audit check of the catalog, read through it so the case cannot name a check the
    /// service does not have.
    fn a_check() -> &'static str {
        crate::state::AUDIT_CHECK_NAMES[0]
    }

    /// An identifier naming one device certificate.
    fn by_certificate(device_certificate_id: &str) -> ResourceIdentifier {
        ResourceIdentifier {
            device_certificate_id: Some(device_certificate_id.to_string()),
            ..ResourceIdentifier::default()
        }
    }

    /// Two requests that identify the same resource address one suppression, whichever way
    /// the client spelled the parts it does not name: a nested identifier left out and one
    /// sent empty are the same identity.
    #[test]
    fn an_empty_nested_identifier_is_the_identity_without_it() {
        let without = by_certificate("abc");
        let with_empty = ResourceIdentifier {
            policy_version_identifier: Some(PolicyVersionIdentifier::default()),
            issuer_certificate_identifier: Some(IssuerCertificateIdentifier::default()),
            ..by_certificate("abc")
        };
        let left = AuditSuppressionKey::of(a_check(), &without);
        let right = AuditSuppressionKey::of(a_check(), &with_empty);
        assert_eq!(
            left, right,
            "case empty nested identifiers: expected one identity, got {left:?} and {right:?}"
        );
    }

    /// An identifier that names a part of a nested identifier identifies a resource, and the
    /// key reports that identifier back with only the nested parts the writer named.
    #[test]
    fn a_nested_identifier_round_trips_through_the_key() {
        let identifier = ResourceIdentifier {
            policy_version_identifier: Some(PolicyVersionIdentifier {
                policy_name: Some("a-policy".to_string()),
                policy_version_id: Some("2".to_string()),
            }),
            ..ResourceIdentifier::default()
        };
        let key = AuditSuppressionKey::of(a_check(), &identifier);
        assert!(
            key.identifies_a_resource(),
            "case policy version: expected an identified resource, got {key:?}"
        );
        let reported = key.resource_identifier();
        let policy_version = reported
            .policy_version_identifier
            .expect("case policy version: the reported identifier names the policy version");
        assert_eq!(
            (
                policy_version.policy_name.as_deref(),
                policy_version.policy_version_id.as_deref()
            ),
            (Some("a-policy"), Some("2")),
            "case policy version: expected the stored policy version, got {policy_version:?}"
        );
        assert!(
            reported.issuer_certificate_identifier.is_none(),
            "case policy version: expected no issuer identifier, got {:?}",
            reported.issuer_certificate_identifier
        );
    }

    /// An identifier with no member at all identifies nothing, and the pair it is half of is
    /// refused rather than keyed.
    #[test]
    fn an_identifier_naming_nothing_is_refused() {
        let refusal = audit_suppression_key(a_check(), &ResourceIdentifier::default());
        assert_eq!(
            refusal,
            Err(AuditSuppressionRefusal::UnidentifiedResource),
            "case empty identifier: got {refusal:?}"
        );
    }

    /// A `checkName` outside the catalog of audit checks is refused, in the one wording this
    /// crate states an unknown check in.
    #[test]
    fn a_check_outside_the_catalog_is_refused() {
        let refusal = audit_suppression_key("NOT_AN_AUDIT_CHECK", &by_certificate("abc"));
        assert_eq!(
            refusal,
            Err(AuditSuppressionRefusal::UnknownCheck(
                "NOT_AN_AUDIT_CHECK".to_string()
            )),
            "case unknown check: got {refusal:?}"
        );
        assert_eq!(
            AuditSuppressionRefusal::UnknownCheck("NOT_AN_AUDIT_CHECK".to_string()).message(),
            crate::state::AuditConfigurationRefusal::UnknownCheck("NOT_AN_AUDIT_CHECK".to_string())
                .message(),
            "case unknown check: expected the crate's one unknown-check sentence"
        );
    }

    /// Every audit check of the catalog is a check a suppression can be created for: the
    /// family's own condition on `checkName` is the catalog, not the account's settings.
    #[test]
    fn every_catalog_check_can_be_suppressed() {
        for check_name in crate::state::AUDIT_CHECK_NAMES {
            let key = audit_suppression_key(check_name, &by_certificate("abc"));
            assert!(
                key.is_ok(),
                "case {check_name}: expected a key, got {key:?}"
            );
        }
    }

    /// An instant a suppression can expire at.
    fn an_instant() -> ::aws_smithy_types::DateTime {
        ::aws_smithy_types::DateTime::from_secs(2_000_000_000)
    }

    /// An expiration definition is exactly ONE of the two alternatives: a definition that
    /// states both, or neither, is no definition at all.
    #[test]
    fn an_expiration_definition_states_one_alternative() {
        let cases: Vec<(&str, Option<::aws_smithy_types::DateTime>, Option<bool>, bool)> = vec![
            ("date alone", Some(an_instant()), None, true),
            ("date with the flag unset", Some(an_instant()), Some(false), true),
            ("the flag set", None, Some(true), true),
            ("both", Some(an_instant()), Some(true), false),
            ("neither", None, None, false),
            ("the flag unset alone", None, Some(false), false),
        ];
        for (case, expiration_date, suppress_indefinitely, defined) in cases {
            let read = audit_suppression_expiration(expiration_date, suppress_indefinitely);
            assert_eq!(
                read.is_ok(),
                defined,
                "case {case}: expected defined={defined}, got {read:?}"
            );
            if let Err(refusal) = read {
                assert_eq!(
                    refusal,
                    AuditSuppressionRefusal::UndefinedExpiration,
                    "case {case}: expected the expiration refusal, got {refusal:?}"
                );
            }
        }
    }

    /// An update that names NEITHER expiration member redefines nothing, while one that
    /// names either is read by the create's rule.
    #[test]
    fn an_update_redefines_the_expiration_only_when_it_states_one() {
        let unchanged = audit_suppression_expiration_change(None, None);
        assert!(
            matches!(unchanged, Ok(None)),
            "case neither member: expected no redefinition, got {unchanged:?}"
        );
        let indefinite = audit_suppression_expiration_change(None, Some(true));
        assert!(
            matches!(indefinite, Ok(Some(_))),
            "case the flag set: expected a redefinition, got {indefinite:?}"
        );
        let both = audit_suppression_expiration_change(Some(an_instant()), Some(true));
        assert_eq!(
            both.err(),
            Some(AuditSuppressionRefusal::UndefinedExpiration),
            "case both members: expected the expiration refusal"
        );
    }

    /// An update writes the members it states and leaves the rest of the record \u2014 and the two
    /// expiration members move together, since they are one definition.
    #[test]
    fn an_update_writes_the_members_it_states() {
        let key = AuditSuppressionKey::of(a_check(), &by_certificate("abc"));
        let mut suppression = RegisteredAuditSuppression::new(
            key,
            None,
            Some(true),
            Some("as created".to_string()),
            "a-token".to_string(),
        );

        // A description alone: the expiration definition the record holds stands.
        suppression.apply_update(None, Some("renamed".to_string()));
        assert_eq!(
            (
                suppression.description.as_deref(),
                suppression.suppress_indefinitely,
                suppression.expiration_date
            ),
            (Some("renamed"), Some(true), None),
            "case description alone: got {suppression:?}"
        );

        // An expiration alone: the description stands, and the indefinite flag the record
        // held gives way to the date, the two being one definition.
        let expiration = audit_suppression_expiration(Some(an_instant()), None)
            .expect("case expiration alone: a date alone defines an expiration");
        suppression.apply_update(Some(expiration), None);
        assert_eq!(
            (
                suppression.description.as_deref(),
                suppression.suppress_indefinitely,
                suppression.expiration_date
            ),
            (Some("renamed"), None, Some(an_instant())),
            "case expiration alone: got {suppression:?}"
        );

        // The token a suppression was created under is not a member any update states.
        assert_eq!(
            suppression.client_request_token, "a-token",
            "case the token: expected the create's token, got {suppression:?}"
        );
    }

    /// A `resourceIdentifier` is stated as the JSON object of the members the request named,
    /// in the order the model declares them, with the nested identifiers nested.
    #[test]
    fn an_identifier_is_stated_as_its_json_object() {
        let cases: Vec<(&str, ResourceIdentifier, &str)> = vec![
            (
                "one member",
                by_certificate("0123abcd"),
                r#"{"deviceCertificateId":"0123abcd"}"#,
            ),
            (
                "several members, in model order",
                ResourceIdentifier {
                    client_id: Some("gateway-1".to_string()),
                    ca_certificate_id: Some("abcdef".to_string()),
                    account: Some("000000000000".to_string()),
                    ..by_certificate("0123abcd")
                },
                r#"{"deviceCertificateId":"0123abcd","caCertificateId":"abcdef","clientId":"gateway-1","account":"000000000000"}"#,
            ),
            (
                "a nested identifier",
                ResourceIdentifier {
                    policy_version_identifier: Some(PolicyVersionIdentifier {
                        policy_name: Some("a-policy".to_string()),
                        policy_version_id: Some("2".to_string()),
                    }),
                    ..ResourceIdentifier::default()
                },
                r#"{"policyVersionIdentifier":{"policyName":"a-policy","policyVersionId":"2"}}"#,
            ),
            (
                "the other nested identifier, partly named",
                ResourceIdentifier {
                    issuer_certificate_identifier: Some(IssuerCertificateIdentifier {
                        issuer_id: Some("0a1b".to_string()),
                        ..IssuerCertificateIdentifier::default()
                    }),
                    ..ResourceIdentifier::default()
                },
                r#"{"issuerCertificateIdentifier":{"issuerId":"0a1b"}}"#,
            ),
            (
                "a value needing escaping",
                ResourceIdentifier {
                    client_id: Some("a \"quoted\" id".to_string()),
                    ..ResourceIdentifier::default()
                },
                r#"{"clientId":"a \"quoted\" id"}"#,
            ),
            ("no member", ResourceIdentifier::default(), "{}"),
        ];

        for (case, identifier, expected) in cases {
            let rendered = resource_identifier_json(&identifier);
            assert_eq!(
                rendered, expected,
                "case {case}: expected {expected}, got {rendered}"
            );
            assert!(
                ::serde_json::from_str::<::serde_json::Value>(&rendered).is_ok(),
                "case {case}: expected JSON, got {rendered}"
            );
        }
    }

    /// RULE: a suppression's listing position is injective over the identity that identifies
    /// it, so a page marker names exactly one suppression's place in the order.
    #[test]
    fn a_listing_position_identifies_one_suppression() {
        // The identities span what the pair generalises over: the check, each half of a
        // nested identifier, a member named with an EMPTY value against one not named at
        // all, and a value carrying the characters a position is built from.
        let identifiers = [
            by_certificate("abc"),
            by_certificate(""),
            ResourceIdentifier {
                ca_certificate_id: Some("abc".to_string()),
                ..ResourceIdentifier::default()
            },
            ResourceIdentifier {
                client_id: Some("a/b-c".to_string()),
                ..ResourceIdentifier::default()
            },
            ResourceIdentifier {
                policy_version_identifier: Some(PolicyVersionIdentifier {
                    policy_name: Some("a-policy".to_string()),
                    ..PolicyVersionIdentifier::default()
                }),
                ..ResourceIdentifier::default()
            },
            ResourceIdentifier {
                policy_version_identifier: Some(PolicyVersionIdentifier {
                    policy_name: Some("a-policy".to_string()),
                    policy_version_id: Some("2".to_string()),
                }),
                ..ResourceIdentifier::default()
            },
        ];
        let mut keys = Vec::new();
        for check_name in [a_check(), crate::state::AUDIT_CHECK_NAMES[1]] {
            for identifier in &identifiers {
                keys.push(AuditSuppressionKey::of(check_name, identifier));
            }
        }

        let positions: Vec<String> = keys.iter().map(AuditSuppressionKey::page_position).collect();
        for (left, left_position) in keys.iter().zip(&positions) {
            for (right, right_position) in keys.iter().zip(&positions) {
                assert_eq!(
                    left_position == right_position,
                    left == right,
                    "case {left:?} vs {right:?}: expected equal positions only for one \
                     suppression, got {left_position:?} and {right_position:?}"
                );
            }
        }
    }

    /// RULE: a listing is ordered by WHEN a suppression expires, in the direction the
    /// request names, and one that never expires comes after every dated one ascending.
    #[test]
    fn the_listing_orders_suppressions_by_when_they_expire() {
        // The rows span what the order generalises over: instants either side of the epoch,
        // two suppressions sharing an instant, and suppressions that never expire.
        let instants: [Option<i64>; 6] = [
            Some(2_000_000_000),
            None,
            Some(-1_000_000),
            Some(0),
            Some(1_000_000_000),
            None,
        ];
        let mut suppressions = BTreeMap::new();
        for (index, expiration) in instants.iter().enumerate() {
            let key = AuditSuppressionKey::of(a_check(), &by_certificate(&format!("cert-{index}")));
            suppressions.insert(
                key.clone(),
                RegisteredAuditSuppression::new(
                    key,
                    expiration.map(::aws_smithy_types::DateTime::from_secs),
                    expiration.is_none().then_some(true),
                    None,
                    format!("token-{index}"),
                ),
            );
        }

        let filter = audit_suppression_filter(None, None).expect("no filter is a filter");
        for ascending_order in [true, false] {
            let rows = audit_suppression_rows(&suppressions, &filter, ascending_order);
            assert_eq!(
                rows.len(),
                instants.len(),
                "case ascending={ascending_order}: expected every suppression, got {rows:?}"
            );
            let ordered: Vec<Option<i64>> = rows
                .iter()
                .map(|(_, suppression)| suppression.expiration_date.map(|date| date.secs()))
                .collect();
            let expected: Vec<Option<i64>> = {
                let mut sorted = instants.to_vec();
                // Never expiring is the LAST position of all, so it sorts above every dated
                // instant rather than below them.
                sorted.sort_by_key(|instant| instant.map_or((1, 0), |secs| (0, secs)));
                if !ascending_order {
                    sorted.reverse();
                }
                sorted
            };
            assert_eq!(
                ordered, expected,
                "case ascending={ascending_order}: expected {expected:?}, got {ordered:?}"
            );
        }
    }

    /// RULE: a filter half selects the suppressions whose identity carries it, canonically,
    /// and a half the request leaves out selects them all.
    #[test]
    fn a_filter_admits_the_suppressions_whose_identity_carries_it() {
        let other_check = crate::state::AUDIT_CHECK_NAMES[1];
        let key = AuditSuppressionKey::of(a_check(), &by_certificate("abc"));

        let cases: Vec<(&str, Option<&str>, Option<ResourceIdentifier>, bool)> = vec![
            ("no half at all", None, None, true),
            ("the check it carries", Some(a_check()), None, true),
            ("another check", Some(other_check), None, false),
            (
                "the resource it is about",
                None,
                Some(by_certificate("abc")),
                true,
            ),
            (
                // The identifier canonicalised: an empty nested identifier names nothing, so
                // it selects the suppression stored without one.
                "that resource spelled another way",
                None,
                Some(ResourceIdentifier {
                    policy_version_identifier: Some(PolicyVersionIdentifier::default()),
                    ..by_certificate("abc")
                }),
                true,
            ),
            (
                "another resource",
                None,
                Some(by_certificate("def")),
                false,
            ),
            (
                "both halves",
                Some(a_check()),
                Some(by_certificate("abc")),
                true,
            ),
            (
                "halves of two suppressions",
                Some(other_check),
                Some(by_certificate("abc")),
                false,
            ),
        ];

        for (case, check_name, resource_identifier, admitted) in cases {
            let filter = audit_suppression_filter(check_name, resource_identifier.as_ref())
                .unwrap_or_else(|refusal| panic!("case {case}: expected a filter, got {refusal:?}"));
            assert_eq!(
                filter.admits(&key),
                admitted,
                "case {case}: expected admitted={admitted} for {key:?}"
            );
        }
    }

    /// RULE: a filter half that could address no suppression at all is refused, by the rule
    /// the rest of the family reads that half by.
    #[test]
    fn a_filter_half_naming_nothing_is_refused() {
        let unknown_check = audit_suppression_filter(Some("NOT_AN_AUDIT_CHECK"), None);
        assert_eq!(
            unknown_check.err(),
            Some(AuditSuppressionRefusal::UnknownCheck(
                "NOT_AN_AUDIT_CHECK".to_string()
            )),
            "case unknown check: expected the family's unknown-check refusal"
        );
        let unidentified =
            audit_suppression_filter(None, Some(&ResourceIdentifier::default())).err();
        assert_eq!(
            unidentified,
            Some(AuditSuppressionRefusal::UnidentifiedResource),
            "case empty identifier: expected the family's unidentified-resource refusal"
        );
    }
}
