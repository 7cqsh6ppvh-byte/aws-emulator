// SPDX-License-Identifier: CC0-1.0

//! A service-affiliated private CA: which Amazon Web Services service it belongs to, and
//! which of that service's resources it issues certificates for.
//!
//! "Specifies whether the CA issues general-purpose certificates ... or certificates that
//! only an affiliated Amazon Web Services service can issue. ... For `SERVICE_AFFILIATED`,
//! you must also specify `ServiceAffiliation`."
//! (`CreateCertificateAuthorityRequest$UsageMode` docs.) The affiliation is therefore part of
//! what a CA IS, fixed when it is created — "you can't change the service affiliation after
//! you create the CA" (`CreateCertificateAuthorityRequest$ServiceAffiliation`) — and it is
//! what makes the association operations apply to the CA at all.
//!
//! An association pairs that CA with one resource: "associates an Amazon Web Services
//! resource with a service-affiliated private certificate authority (CA), authorizing the
//! affiliated Amazon Web Services service to use the CA to issue certificates for that
//! resource. The association is identified by the private CA and the Amazon Resource Name
//! (ARN) of the associated resource."
//! (`CreateCertificateAuthorityAssociation` docs.) So an association lives ON the CA it is an
//! association of, keyed by the resource's ARN, and goes away with that CA.

use super::*;

/// The `CertificateAuthorityUsageMode` member of a CA only its affiliated service issues
/// from (`ops::types::CERTIFICATE_AUTHORITY_USAGE_MODE_VALUES` is the whole enum): "only the
/// Amazon Web Services service that the CA is affiliated with can issue certificates from it,
/// on behalf of its resources." (`CertificateAuthorityUsageMode$SERVICE_AFFILIATED`.)
pub const USAGE_MODE_SERVICE_AFFILIATED: &str = "SERVICE_AFFILIATED";

/// What Amazon Web Services Private CA answers when a create names a `ServiceAffiliation`
/// for a CA that is not service-affiliated: the affiliation belongs to that usage mode alone
/// ("specify this parameter when you set `UsageMode` to `SERVICE_AFFILIATED`",
/// `CreateCertificateAuthorityRequest$ServiceAffiliation`), and a CA of another mode reports
/// none ("present only when the CA is service-affiliated",
/// `CertificateAuthority$ServiceAffiliation`).
///
/// Names the two members and the value that ties them, and nothing of the request's own.
pub const SERVICE_AFFILIATION_WITHOUT_THE_MODE_MESSAGE: &str =
    "ServiceAffiliation can be specified only when UsageMode is SERVICE_AFFILIATED.";

/// Why the usage mode and the service affiliation a create names cannot hold together, or
/// `None` when they can.
///
/// Two rules, one each way, both from the members' own documentation: the service-affiliated
/// usage mode needs an affiliation ("for `SERVICE_AFFILIATED`, you must also specify
/// `ServiceAffiliation`"), and an affiliation needs that usage mode ("specify this parameter
/// when you set `UsageMode` to `SERVICE_AFFILIATED`"). The member the request is MISSING is a
/// member whose necessity another member's value decides, which the model cannot mark
/// `@required` — so the fault says which member it is and the caller words it the way the
/// request-validation stage words such a fault ([`crate::service::missing_member_refusal`]);
/// an affiliation stated where it cannot apply is a combination of values that cannot hold,
/// which is a semantic argument fault.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceAffiliationFault {
    /// The usage mode is the service-affiliated one and the request named no affiliation.
    MissingAffiliation,
    /// The request named an affiliation under another usage mode.
    AffiliationWithoutTheMode,
}

/// The wire name of the member a [`ServiceAffiliationFault::MissingAffiliation`] is about,
/// which is what a caller repairing the request looks for in its own payload — spelled as
/// the request-validation stage spells a member path ([`CRL_BUCKET_MEMBER`] is the same
/// choice for the CRL bucket).
pub const SERVICE_AFFILIATION_MEMBER: &str = "serviceAffiliation";

/// Why `usage_mode` and `affiliation` cannot hold together
/// ([`ServiceAffiliationFault`]), or `None` when they can.
///
/// `usage_mode` is the value the request named, or `None` when it named none — in which case
/// the CA takes the default mode ([`DEFAULT_USAGE_MODE`]), which is not the service-affiliated
/// one.
pub fn service_affiliation_fault(
    usage_mode: Option<&str>,
    affiliation: Option<&ServiceAffiliation>,
) -> Option<ServiceAffiliationFault> {
    let service_affiliated = usage_mode == Some(USAGE_MODE_SERVICE_AFFILIATED);
    match (service_affiliated, affiliation.is_some()) {
        (true, false) => Some(ServiceAffiliationFault::MissingAffiliation),
        (false, true) => Some(ServiceAffiliationFault::AffiliationWithoutTheMode),
        _ => None,
    }
}

/// One Amazon Web Services resource associated with a service-affiliated private CA.
///
/// Identified, as Amazon Web Services Private CA identifies it, by the CA it is held on
/// together with the resource's ARN: those two are what `CreateCertificateAuthorityAssociation`
/// keys an association by and what `DeleteCertificateAuthorityAssociation` names to remove
/// one.
#[derive(Debug, Clone)]
pub struct AssociationRecord {
    /// "The Amazon Resource Name (ARN) of the Amazon Web Services resource associated with
    /// the private CA." (`Association$AssociatedResourceArn`.)
    pub associated_resource_arn: String,
    /// "The date and time at which the association was created."
    /// (`Association$CreatedAt`.)
    pub created_at: SystemTime,
}

impl AssociationRecord {
    /// The modelled `Association` structure, read off this record.
    pub fn to_wire(&self, certificate_authority_arn: &str) -> Association {
        Association {
            certificate_authority_arn: Some(certificate_authority_arn.to_string()),
            associated_resource_arn: Some(self.associated_resource_arn.clone()),
            created_at: Some(to_date_time(self.created_at)),
        }
    }
}

/// Most resources ONE private CA is associated with at once.
///
/// A BOUND: an association is held in memory for the life of the process, so without a
/// ceiling a caller naming a fresh resource per call could grow the store without limit. An
/// association past it is refused with the message [`association_quota_message`] states.
pub const MAX_ASSOCIATIONS_PER_CA: usize = 100;

/// What Amazon Web Services Private CA answers when a CA is already associated with as many
/// resources as it can be, naming the quota that was exceeded.
pub fn association_quota_message() -> String {
    format!(
        "the quota of {MAX_ASSOCIATIONS_PER_CA} associated resources for one certificate \
         authority has been exceeded"
    )
}

/// What Amazon Web Services Private CA answers when a resource is asked to be associated with
/// a CA that is not service-affiliated: an association authorizes "the affiliated Amazon Web
/// Services service to use the CA to issue certificates for that resource"
/// (`CreateCertificateAuthorityAssociation` docs), which a CA with no affiliated service has
/// nobody to authorize.
///
/// One sentence about the CA, carrying no ARN or other value out of the request or the store.
pub const NOT_SERVICE_AFFILIATED_MESSAGE: &str =
    "The certificate authority is not service-affiliated, so no Amazon Web Services resource \
     can be associated with it.";

/// What Amazon Web Services Private CA answers when the resource a request names is already
/// associated with ANOTHER private CA: a resource's certificates are issued by the one CA its
/// affiliated service uses for it, so associating it with a second CA conflicts with the
/// association in force.
///
/// Re-associating a resource with the CA it is ALREADY associated with is not this refusal —
/// "this operation is idempotent; associating a resource that is already associated with the
/// private CA succeeds" (`CreateCertificateAuthorityAssociation` docs).
pub const RESOURCE_ASSOCIATED_ELSEWHERE_MESSAGE: &str =
    "The Amazon Web Services resource is already associated with another certificate \
     authority.";

impl CertificateAuthorityRecord {
    /// Whether this CA is service-affiliated, which is what the association operations apply
    /// to: the usage mode and the affiliation are set together when the CA is created
    /// ([`service_affiliation_fault`]), so the affiliation it reports is what says so.
    pub fn is_service_affiliated(&self) -> bool {
        self.usage_mode == USAGE_MODE_SERVICE_AFFILIATED
    }

    /// The association this CA holds for `associated_resource_arn`, when it holds one.
    pub fn association(&self, associated_resource_arn: &str) -> Option<&AssociationRecord> {
        self.associations
            .iter()
            .find(|association| association.associated_resource_arn == associated_resource_arn)
    }

    /// Every resource associated with this CA, in the one order a page of them is cut and
    /// resumed in: by the associated resource's ARN.
    ///
    /// A resource is associated with a CA at most once, so its ARN is a stable TOTAL order
    /// over the set: the position a `NextToken` names is the same on every call, whatever
    /// order the associations were made in and whether or not the one the token names is
    /// still there.
    pub fn associations_in_order(&self) -> Vec<&AssociationRecord> {
        let mut ordered: Vec<&AssociationRecord> = self.associations.iter().collect();
        ordered.sort_by(|left, right| {
            left.associated_resource_arn
                .cmp(&right.associated_resource_arn)
        });
        ordered
    }
}

/// The private CA, other than the one `certificate_authority_arn` names, that
/// `associated_resource_arn` is already associated with — when another one is.
pub fn associated_elsewhere(
    state: &ComAmazonawsAcmpcaAcmprivatecaState,
    certificate_authority_arn: &str,
    associated_resource_arn: &str,
) -> Option<String> {
    state
        .certificate_authorities
        .iter()
        .find(|(arn, record)| {
            arn.as_str() != certificate_authority_arn
                && record.association(associated_resource_arn).is_some()
        })
        .map(|(arn, _)| arn.clone())
}
