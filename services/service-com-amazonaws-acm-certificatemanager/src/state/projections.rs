// SPDX-License-Identifier: CC0-1.0

//! How a stored record is PROJECTED onto the shapes this service's responses carry.
//!
//! One function per modelled projection — a certificate as `CertificateDetail`, as a
//! `CertificateSummary` and as a search result, an ACME endpoint, domain validation,
//! external account binding and account as their own detail and summary shapes — so the
//! members a response reports are decided in one place for every operation that reports
//! them. Each reads the record and writes nothing.

use super::*;

/// A stored certificate as `DescribeCertificate`'s `CertificateDetail`.
///
/// Every member the certificate's own state decides is reported: the X.509 identity
/// ACM fixed when it accepted the request (`Subject`, `Issuer`,
/// `SignatureAlgorithm`), the key-usage extension lists (empty, as lists, while the
/// certificate is still pending) and the full `Options`. Members that come into
/// existence only with the certificate itself (`Serial`, `IssuedAt`, `NotBefore` /
/// `NotAfter`) stay absent until the record carries them.
pub fn certificate_detail(cert: &Certificate, in_use_by: Vec<String>) -> CertificateDetail {
    CertificateDetail {
        certificate_arn: Some(cert.arn.clone()),
        domain_name: Some(cert.domain_name.clone()),
        subject_alternative_names: Some(cert.subject_alternative_names.clone()),
        managed_by: cert.managed_by.clone(),
        domain_validation_options: domain_validation_options(cert),
        // "The time at which the certificate was requested"
        // (`CertificateDetail$CreatedAt` doc): the instant the record was created,
        // which every stored certificate carries — for one a client imported, the
        // instant the import brought it into ACM.
        created_at: Some(to_date_time(cert.created_at)),
        issued_at: cert.issued_at.map(to_date_time),
        imported_at: cert.imported_at.map(to_date_time),
        // The serial the signing authority assigned, which only a record holding a
        // signed certificate carries.
        serial: cert.serial.clone(),
        status: Some(cert.status.clone()),
        not_before: cert.not_before.map(to_date_time),
        not_after: cert.not_after.map(to_date_time),
        key_algorithm: Some(reported_key_algorithm(&cert.key_algorithm)),
        subject: cert.subject.clone(),
        issuer: cert.issuer.clone(),
        signature_algorithm: cert.signature_algorithm.clone(),
        // "A list of ARNs for the Amazon Web Services resources that are using the
        // certificate" (`CertificateDetail$InUseBy` doc): those resources live in the
        // stores of the services that own them, so the list is the shared association
        // directory's answer for this certificate
        // ([`certificate_association_directory`]) and never a fact this service holds a
        // second copy of.
        in_use_by: Some(in_use_by),
        // The X.509 key-usage extensions the certificate carries. A pending
        // certificate has none yet, which is the EMPTY list, not a missing member.
        key_usages: Some(
            cert.key_usages
                .iter()
                .map(|name| KeyUsage {
                    name: Some(name.clone()),
                })
                .collect(),
        ),
        // Each purpose the extension asserts, as the {name, identifier} pair ACM
        // publishes it as: "each object specifies a purpose for which the certificate
        // public key can be used and consists of a name and an object identifier (OID)"
        // (`CertificateDetail$ExtendedKeyUsages` doc).
        extended_key_usages: Some(
            cert.extended_key_usages
                .iter()
                .map(|usage| ExtendedKeyUsage {
                    name: Some(usage.name.clone()),
                    oid: Some(usage.oid.clone()),
                })
                .collect(),
        ),
        r#type: Some(cert.cert_type.clone()),
        certificate_authority_arn: cert.certificate_authority_arn.clone(),
        renewal_summary: renewal_summary(cert),
        renewal_eligibility: Some(cert.renewal_eligibility().to_string()),
        // "This value exists only when the certificate status is FAILED"
        // (`CertificateDetail$FailureReason` doc), which is what the record stores.
        failure_reason: cert.failure_reason.clone(),
        // Both "exist only when the certificate status is REVOKED"
        // (`CertificateDetail$RevokedAt` / `$RevocationReason` docs), and the record
        // only ever carries them together with that status.
        revoked_at: cert.revoked_at.map(to_date_time),
        revocation_reason: cert.revocation_reason.clone(),
        options: Some(certificate_options(cert)),
        certificate_key_pair_origin: Some(cert.key_pair_origin.clone()),
        // Both "exist only for Amazon N2 certificates"
        // (`CertificateDetail$RootHierarchyType` / `$CertificateUsage` docs), and the
        // record carries each exactly for such a certificate.
        root_hierarchy_type: cert.root_hierarchy_type.clone(),
        certificate_usage: cert.certificate_usage.clone(),
        ..CertificateDetail::default()
    }
}

/// A stored certificate as `ListCertificates`' `CertificateSummary`.
///
/// `SubjectAlternativeNameSummaries` carries at most [`SUMMARY_SAN_LIMIT`] names and
/// `HasAdditionalSubjectAlternativeNames` says whether the certificate has more, as
/// that member's doc defines.
pub fn certificate_summary(cert: &Certificate, in_use: bool) -> CertificateSummary {
    let total_sans = cert.subject_alternative_names.len();
    let shown = total_sans.min(SUMMARY_SAN_LIMIT);
    CertificateSummary {
        certificate_arn: Some(cert.arn.clone()),
        domain_name: Some(cert.domain_name.clone()),
        subject_alternative_name_summaries: Some(
            cert.subject_alternative_names[..shown].to_vec(),
        ),
        has_additional_subject_alternative_names: Some(total_sans > shown),
        status: Some(cert.status.clone()),
        r#type: Some(cert.cert_type.clone()),
        // The summary states the algorithm exactly as the certificate's DETAIL does
        // ([`reported_key_algorithm`]): both report the same member of the same
        // certificate, so one certificate cannot carry two key algorithms depending on
        // which reader is asked. The enum's underscored spelling is what the
        // `Includes.keyTypes` filter is written in, not what a report states.
        key_algorithm: Some(reported_key_algorithm(&cert.key_algorithm)),
        // The X.509 key-usage extension names of an issued certificate; absent while
        // the record carries none.
        key_usages: (!cert.key_usages.is_empty()).then(|| cert.key_usages.clone()),
        extended_key_usages: (!cert.extended_key_usages.is_empty())
            .then(|| extended_key_usage_names(&cert.extended_key_usages)),
        export_option: Some(export_option(cert)),
        // Whether any resource reported by `CertificateDetail$InUseBy` references this
        // certificate, which the shared association directory is what knows.
        in_use: Some(in_use),
        exported: Some(cert.exported),
        renewal_eligibility: Some(cert.renewal_eligibility().to_string()),
        not_before: cert.not_before.map(to_date_time),
        not_after: cert.not_after.map(to_date_time),
        // As on `CertificateDetail`: `CreatedAt` is the instant the record was
        // created, reported for every certificate.
        created_at: Some(to_date_time(cert.created_at)),
        issued_at: cert.issued_at.map(to_date_time),
        imported_at: cert.imported_at.map(to_date_time),
        // Present only for a revoked certificate, as on `CertificateDetail`.
        revoked_at: cert.revoked_at.map(to_date_time),
        managed_by: cert.managed_by.clone(),
        certificate_key_pair_origin: Some(cert.key_pair_origin.clone()),
        // As on `CertificateDetail`: both "exist only for Amazon N2 certificates"
        // (`CertificateSummary$RootHierarchyType` / `$CertificateUsage` docs), so one
        // certificate's summary and its detail report the same two members or neither.
        root_hierarchy_type: cert.root_hierarchy_type.clone(),
        certificate_usage: cert.certificate_usage.clone(),
    }
}

/// The `ExtendedKeyUsageName` of each stored key purpose, for the two projections that
/// report the names alone (`CertificateSummary$ExtendedKeyUsages`,
/// `X509Attributes$ExtendedKeyUsages`, both lists of `ExtendedKeyUsageName`).
fn extended_key_usage_names(usages: &[ExtendedKeyUsageRecord]) -> Vec<String> {
    usages.iter().map(|usage| usage.name.clone()).collect()
}

/// The managed renewal a certificate carries as the modelled `RenewalSummary`, or
/// `None` for one no renewal was ever started for — the member "exists only when the
/// certificate type is AMAZON_ISSUED" (`CertificateDetail$RenewalSummary` doc) and a
/// renewal is what brings it into existence.
///
/// `DomainValidationOptions` is the validation of each name "as it pertains to ACM's
/// managed renewal" (`RenewalSummary$DomainValidationOptions` doc), which is the
/// certificate's own validation records: a renewal re-proves the names the certificate
/// covers, and those are the records that hold their evidence.
pub fn renewal_summary(cert: &Certificate) -> Option<RenewalSummary> {
    cert.renewal.as_ref().map(|renewal| RenewalSummary {
        renewal_status: renewal.status.clone(),
        domain_validation_options: cert.domain_validations.iter().map(domain_validation).collect(),
        // "The reason that a renewal request was unsuccessful"
        // (`RenewalSummary$RenewalStatusReason` doc): the `FailureReason` the issuing
        // authority's refusal of the re-issuance is recorded under once the renewal has
        // completed, and absent while it is still owed or when it succeeded.
        renewal_status_reason: renewal.status_reason.clone(),
        updated_at: to_date_time(renewal.updated_at),
    })
}

/// A stored ACME endpoint as `DescribeAcmeEndpoint`'s `AcmeEndpoint`.
///
/// `FailureReason` exists only for an endpoint that failed
/// (`AcmeEndpoint$FailureReason` doc), which is what the record stores, and
/// `CertificateTags` is reported only when the endpoint carries tags to apply to the
/// certificates it issues — a create that named none leaves the member absent rather
/// than reporting an empty list (`TagList` has a minimum length of 1, so an empty list
/// is not a value the member can take).
///
/// `EndpointUrl` is the address the ACME surface of this endpoint is published at for the
/// CALLER being answered ([`acme_published_endpoint_url`]): an ACME client is configured
/// with that exact URL and dials it, so it names the endpoint this caller reached rather
/// than an address only a client that resolves AWS's own hostnames could reach.
pub fn acme_endpoint_detail(
    endpoint: &AcmeEndpointRecord,
    local_endpoint: Option<&str>,
) -> AcmeEndpoint {
    AcmeEndpoint {
        acme_endpoint_arn: Some(endpoint.arn.clone()),
        endpoint_url: Some(acme_published_endpoint_url(endpoint, local_endpoint)),
        status: Some(endpoint.status.clone()),
        failure_reason: endpoint.failure_reason.clone(),
        authorization_behavior: Some(endpoint.authorization_behavior.clone()),
        contact: Some(endpoint.contact.clone()),
        certificate_authority: Some(endpoint.certificate_authority.clone()),
        certificate_tags: (!endpoint.certificate_tags.is_empty())
            .then(|| tag_list(&endpoint.certificate_tags)),
        created_at: Some(to_date_time(endpoint.created_at)),
        updated_at: Some(to_date_time(endpoint.updated_at)),
    }
}

/// The URL this endpoint's ACME directory is published at for a caller that reached
/// `local_endpoint`: the stored published URL ([`AcmeEndpointRecord::endpoint_url`]) for
/// a caller that resolves AWS's own hostnames, and the same resource of the same endpoint
/// on the endpoint THIS caller reached for one that reached this emulator directly
/// ([`acme_endpoint_url_at`]).
///
/// Both are derived from the endpoint's own ARN — the Region and the id it carries — so
/// the two addresses name one endpoint and neither carries anything the caller sent.
pub fn acme_published_endpoint_url(
    endpoint: &AcmeEndpointRecord,
    local_endpoint: Option<&str>,
) -> String {
    let (Some(local), Some(region), Some(endpoint_id)) = (
        local_endpoint,
        acm_arn_region(&endpoint.arn),
        acme_endpoint_id_from_arn(&endpoint.arn),
    ) else {
        return endpoint.endpoint_url.clone();
    };
    acme_endpoint_url_at(Some(local), region, endpoint_id)
}

/// A stored ACME endpoint as `ListAcmeEndpoints`' `AcmeEndpointSummary`.
///
/// `AcmeEndpointSummary` declares exactly the members `AcmeEndpoint` does, so one
/// endpoint is reported identically whether it is read one at a time or listed: the
/// summary is projected from the same record, member for member, through
/// [`acme_endpoint_detail`] — including the two members that are present only when the
/// record carries them (`FailureReason`, `CertificateTags`) and the `EndpointUrl` minted
/// at the address the caller reached.
pub fn acme_endpoint_summary(
    endpoint: &AcmeEndpointRecord,
    local_endpoint: Option<&str>,
) -> AcmeEndpointSummary {
    let detail = acme_endpoint_detail(endpoint, local_endpoint);
    AcmeEndpointSummary {
        acme_endpoint_arn: detail.acme_endpoint_arn,
        endpoint_url: detail.endpoint_url,
        status: detail.status,
        failure_reason: detail.failure_reason,
        authorization_behavior: detail.authorization_behavior,
        contact: detail.contact,
        certificate_authority: detail.certificate_authority,
        certificate_tags: detail.certificate_tags,
        created_at: detail.created_at,
        updated_at: detail.updated_at,
    }
}

/// A stored ACME domain validation as `DescribeAcmeDomainValidation`'s
/// `AcmeDomainValidation`.
///
/// Every member is read off the record: `PrevalidationDetails` reports the scope and
/// hosted zone the create configured BESIDE the resource record the service minted
/// ([`acme_prevalidation_resource_record`]), which is the one member of the three the
/// caller cannot have sent. `FailureDetails` exists only for a validation that failed
/// ("details about the failure, if the validation failed",
/// `AcmeDomainValidation$FailureDetails` doc), which is what the record stores.
pub fn acme_domain_validation_detail(
    validation: &AcmeDomainValidationRecord,
) -> AcmeDomainValidation {
    AcmeDomainValidation {
        acme_domain_validation_arn: Some(validation.arn.clone()),
        acme_endpoint_arn: Some(validation.acme_endpoint_arn.clone()),
        domain_name: Some(validation.domain_name.clone()),
        prevalidation_type: Some(validation.prevalidation_type.clone()),
        prevalidation_details: Some(PrevalidationDetails::DnsPrevalidation(
            DnsPrevalidationDetails {
                domain_scope: validation.domain_scope.clone(),
                hosted_zone_id: validation.hosted_zone_id.clone(),
                resource_record: validation.resource_record.clone(),
            },
        )),
        status: Some(validation.status.clone()),
        failure_details: validation.failure_details.clone(),
        created_at: Some(to_date_time(validation.created_at)),
        updated_at: Some(to_date_time(validation.updated_at)),
    }
}

/// A stored ACME domain validation as `ListAcmeDomainValidations`'
/// `AcmeDomainValidationSummary`.
///
/// `AcmeDomainValidationSummary` declares exactly the members `AcmeDomainValidation`
/// does, so one validation is reported identically whether it is read one at a time or
/// listed: the summary is projected from the same record, member for member, through
/// [`acme_domain_validation_detail`] — including `FailureDetails`, which is present only
/// for a validation that failed.
pub fn acme_domain_validation_summary(
    validation: &AcmeDomainValidationRecord,
) -> AcmeDomainValidationSummary {
    let detail = acme_domain_validation_detail(validation);
    AcmeDomainValidationSummary {
        acme_domain_validation_arn: detail.acme_domain_validation_arn,
        acme_endpoint_arn: detail.acme_endpoint_arn,
        domain_name: detail.domain_name,
        prevalidation_type: detail.prevalidation_type,
        prevalidation_details: detail.prevalidation_details,
        status: detail.status,
        failure_details: detail.failure_details,
        created_at: detail.created_at,
        updated_at: detail.updated_at,
    }
}

/// A stored ACME external account binding as
/// `DescribeAcmeExternalAccountBinding`'s `AcmeExternalAccountBinding`.
///
/// Every member is read off the record. The three instant members exist only for a
/// binding that has reached them: `ExpiresAt` for one the create gave an `Expiration`,
/// `RevokedAt` only "the time at which the external account binding was revoked"
/// (`AcmeExternalAccountBinding$RevokedAt` doc) and `LastUsedAt` only once an ACME client
/// has registered with the binding's credentials ("the time at which the external
/// account binding was last used", `$LastUsedAt` doc). The credentials themselves are
/// NOT members of this shape: `GetAcmeExternalAccountBindingCredentials` is the operation
/// that reports them.
pub fn acme_external_account_binding_detail(
    binding: &AcmeExternalAccountBindingRecord,
) -> AcmeExternalAccountBinding {
    AcmeExternalAccountBinding {
        acme_external_account_binding_arn: Some(binding.arn.clone()),
        acme_endpoint_arn: Some(binding.acme_endpoint_arn.clone()),
        role_arn: Some(binding.role_arn.clone()),
        expires_at: binding.expires_at.map(to_date_time),
        revoked_at: binding.revoked_at.map(to_date_time),
        last_used_at: binding.last_used_at.map(to_date_time),
        created_at: Some(to_date_time(binding.created_at)),
        updated_at: Some(to_date_time(binding.updated_at)),
    }
}

/// A stored ACME external account binding as `ListAcmeExternalAccountBindings`'
/// `AcmeExternalAccountBindingSummary`.
///
/// `AcmeExternalAccountBindingSummary` declares exactly the members
/// `AcmeExternalAccountBinding` does, so one binding is reported identically whether it
/// is read one at a time or listed: the summary is projected from the same record, member
/// for member, through [`acme_external_account_binding_detail`] — including the three
/// instant members that exist only for a binding that has reached them. The credentials
/// are no members of this shape either, so listing reports no secret.
pub fn acme_external_account_binding_summary(
    binding: &AcmeExternalAccountBindingRecord,
) -> AcmeExternalAccountBindingSummary {
    let detail = acme_external_account_binding_detail(binding);
    AcmeExternalAccountBindingSummary {
        acme_external_account_binding_arn: detail.acme_external_account_binding_arn,
        acme_endpoint_arn: detail.acme_endpoint_arn,
        role_arn: detail.role_arn,
        expires_at: detail.expires_at,
        revoked_at: detail.revoked_at,
        last_used_at: detail.last_used_at,
        created_at: detail.created_at,
        updated_at: detail.updated_at,
    }
}

/// A stored ACME account as `ListAcmeAccounts`' `AcmeAccountSummary`.
///
/// Every member is read off the record: the summary and `DescribeAcmeAccount`'s
/// `AcmeAccount` carry the same members, so both project this one record and cannot
/// disagree. `AcmeExternalAccountBindingArn` is present only for an account that
/// registered against a binding, and `Contacts` only for one that registered contact
/// information — "the contact information for the ACME account"
/// (`AcmeAccountSummary$Contacts` doc), which an endpoint whose `Contact` is
/// `NOT_REQUIRED` need not have.
pub fn acme_account_summary(account: &AcmeAccountRecord) -> AcmeAccountSummary {
    AcmeAccountSummary {
        account_url: Some(account.account_url.clone()),
        public_key_thumbprint: Some(account.public_key_thumbprint.clone()),
        status: Some(account.status.clone()),
        created_at: Some(to_date_time(account.created_at)),
        acme_external_account_binding_arn: account.acme_external_account_binding_arn.clone(),
        contacts: (!account.contacts.is_empty()).then(|| account.contacts.clone()),
    }
}

/// A stored ACME account as `DescribeAcmeAccount`'s `AcmeAccount`.
///
/// `AcmeAccount` declares exactly the members `AcmeAccountSummary` does, so one account is
/// reported identically whether it is described one at a time or listed: the detail is
/// projected from the same record, member for member, through [`acme_account_summary`].
pub fn acme_account_detail(account: &AcmeAccountRecord) -> AcmeAccount {
    let summary = acme_account_summary(account);
    AcmeAccount {
        account_url: summary.account_url,
        public_key_thumbprint: summary.public_key_thumbprint,
        status: summary.status,
        created_at: summary.created_at,
        acme_external_account_binding_arn: summary.acme_external_account_binding_arn,
        contacts: summary.contacts,
    }
}

/// The `ResourceNotFoundException` message for an ACME account URL no stored record
/// answers to on the endpoint the request named.
///
/// Worded like every other lookup miss in this service
/// ([`acme_endpoint_not_found_message`]): one complete sentence naming what the request
/// asked for, terminated by a period.
pub fn acme_account_not_found_message(account_url: &str) -> String {
    format!("Could not find ACME account {account_url}.")
}

/// A stored certificate as `SearchCertificates`' `CertificateSearchResult`: the same
/// record `certificate_detail` and `certificate_summary` project, split into the
/// X.509 attributes and the ACM metadata that operation's filters select on.
///
/// Every member here is the value the FILTER on that member compares, so a
/// certificate a filter kept reports the value that kept it — a client that
/// re-reads the attribute it filtered on sees what it asked for, and this
/// projection and the filter cannot drift into two vocabularies for one attribute.
///
/// Members that belong to something this service never does stay absent, and are the
/// members the search filters correspondingly keep nothing on:
///
/// * `X509Attributes.Issuer` is the issuing CA's distinguished NAME, which no stored
///   record holds — the detail's own `Issuer` member is a plain CA name, which
///   [`issuer_name`] does report. `SerialNumber` is the serial the signing authority
///   assigned, reported for a record that carries one (an imported certificate's own
///   X.509 serial) and absent for one this emulator never signed.
/// * `AcmCertificateMetadata.RenewalStatus` belongs to a renewal ACM has started,
///   which `RenewCertificate` is what starts, and the ACME members to a certificate
///   obtained through an ACME endpoint, which no stored record carries. `ImportedAt` is
///   reported for an imported certificate,
///   `RevokedAt` for a revoked one, and each is absent exactly when the record carries
///   nothing for it, which "exists only when the certificate status is REVOKED"
///   (`CertificateDetail$RevokedAt` doc) and "only when the certificate type is
///   IMPORTED" (`$ImportedAt` doc) demand.
pub fn certificate_search_result(cert: &Certificate, in_use: bool) -> CertificateSearchResult {
    CertificateSearchResult {
        certificate_arn: Some(cert.arn.clone()),
        x509_attributes: Some(X509Attributes {
            // The subject common name of an ACM certificate is the domain name the
            // certificate was requested for.
            subject: Some(DistinguishedName {
                common_name: Some(cert.domain_name.clone()),
                ..DistinguishedName::default()
            }),
            // The name set the certificate covers, each as the DNS name it is.
            subject_alternative_names: Some(
                cert.subject_alternative_names
                    .iter()
                    .map(|name| GeneralName::DnsName(name.clone()))
                    .collect(),
            ),
            // A search result reports each attribute as the value the FILTER on that
            // attribute selects on, so a certificate a filter kept reports the value
            // that kept it: `X509AttributeFilter.KeyAlgorithm` compares the stored
            // `KeyAlgorithm` in the model enum's spelling (`EC_prime256v1`), which is
            // therefore the spelling reported here. The certificate's own REPORTS of
            // the algorithm — its detail and its listing summary — state the X.509
            // descriptor spelling instead (see [`reported_key_algorithm`]), which no
            // filter is written in.
            key_algorithm: Some(cert.key_algorithm.clone()),
            // The X.509 key-usage extensions of an issued certificate; absent while
            // the record carries none.
            key_usages: (!cert.key_usages.is_empty()).then(|| cert.key_usages.clone()),
            extended_key_usages: (!cert.extended_key_usages.is_empty())
                .then(|| extended_key_usage_names(&cert.extended_key_usages)),
            not_before: cert.not_before.map(to_date_time),
            not_after: cert.not_after.map(to_date_time),
            serial_number: cert.serial.clone(),
            ..X509Attributes::default()
        }),
        certificate_metadata: Some(CertificateMetadata::AcmCertificateMetadata(
            AcmCertificateMetadata {
                // As on `CertificateDetail`, and the member this operation's default
                // `SortBy` of `CREATED_AT` orders a page by, so a client can read the
                // value the page was ordered on.
                created_at: Some(to_date_time(cert.created_at)),
                exported: Some(cert.exported),
                in_use: Some(in_use),
                issued_at: cert.issued_at.map(to_date_time),
                imported_at: cert.imported_at.map(to_date_time),
                // The revocation instant, which exists only beside the `REVOKED`
                // status the same record carries.
                revoked_at: cert.revoked_at.map(to_date_time),
                renewal_eligibility: Some(cert.renewal_eligibility().to_string()),
                // The status of the managed renewal this certificate carries, for one a
                // renewal was started for; absent for every other record, which is what
                // the matching filter then keeps nothing on.
                renewal_status: cert.renewal.as_ref().map(|renewal| renewal.status.clone()),
                status: Some(cert.status.clone()),
                r#type: Some(cert.cert_type.clone()),
                export_option: Some(export_option(cert)),
                managed_by: cert.managed_by.clone(),
                validation_method: cert.validation_method.clone(),
                certificate_key_pair_origin: Some(cert.key_pair_origin.clone()),
                // The root hierarchy an Amazon N2 certificate was issued from, which
                // is the value the matching filter selects on, beside the Extended Key
                // Usage profile that certificate carries; both are absent for every
                // other record, which is what the root-hierarchy filter then keeps
                // nothing on.
                root_hierarchy_type: cert.root_hierarchy_type.clone(),
                certificate_usage: cert.certificate_usage.clone(),
                ..AcmCertificateMetadata::default()
            },
        )),
    }
}
