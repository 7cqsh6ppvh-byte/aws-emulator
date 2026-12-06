// SPDX-License-Identifier: CC0-1.0

//! AWS Certificate Manager's published default-quota catalog.

use super::*;

/// The `AWS/Usage` display name Amazon CloudWatch publishes AWS Certificate Manager's
/// call counts under, which is the `Service` dimension of every metered ACM quota.
const ACM_USAGE_SERVICE: &str = "Certificate Manager";

/// One ACM API REQUEST-RATE quota: `Rate of <api> API requests`, the most requests to
/// that one operation ACM serves per second.
///
/// ACM publishes a rate quota for each of its API operations, and every member of such
/// a row but the operation's own name and the limit is the same across the class: the
/// `QuotaName` names the operation whose requests the rate throttles, the window is one
/// second, the usage metric is that operation's `AWS/Usage` `CallCount`
/// ([`call_count_metric`]) under the service's `AWS/Usage` display name, and the
/// `Description` is the sentence the class is published with ([`api_rate_description`],
/// the one construction of that sentence in this catalog). Those are the quota's
/// PUBLISHED members, so one constructor fills them and two rows of the class cannot
/// drift apart.
///
/// The per-second LIMIT is not a fact of the class: it belongs to the one operation the
/// row is published for, so it is passed per row and a row whose own limit no source
/// available here states is left unpublished rather than filled in from a neighbour's —
/// with the one exception [`ACME_API_REQUEST_RATE`] states, where every cited row of a
/// sub-class is published at the SAME rate.
///
/// SOURCE: the recorded default-quota listing of `acm`, which this catalog's
/// `L-DD60D132` row is cited from — the row that recording matches member for member —
/// for the class's name form, its one-second window, its call-count metric, the sentence
/// above and that row's own rate.
fn acm_api_request_rate(api_name: &str, requests_per_second: f64) -> QuotaRow {
    quota(
        format!("Rate of {api_name} API requests"),
        requests_per_second,
    )
    .period(1, "SECOND")
    .metric(call_count_metric(ACM_USAGE_SERVICE, api_name))
    .describe(&api_rate_description(api_name))
}

/// One ACM request-rate quota of an operation served by a CERTIFICATE AUTHORITY of a
/// named kind: `Rate of <api> requests (<ca>)`, the most requests to that one operation
/// an ACME endpoint of that CA kind serves per second.
///
/// ACM publishes a second form of its rate class for the operations an ACME endpoint
/// serves on behalf of a certificate authority: the `QuotaName` and the published
/// sentence both name the CA the endpoint fronts beside the operation, while the rest of
/// the class is what [`acm_api_request_rate`] fills — the one-second window, the
/// operation's `AWS/Usage` `CallCount` and the countable `None` unit. Those are the
/// quota's PUBLISHED members, so one constructor fills them and two rows of the class
/// cannot drift apart.
///
/// `certificate_authority` is the CA kind AS PUBLISHED, letter for letter, because that
/// qualifier is part of the row's own name rather than something derived here: the
/// evidence behind this catalog states it capitalised on one row of the class and in
/// lower case on another, so each row passes its own.
///
/// SOURCE: the recorded default-quota listing of `acm`, which states this name form and
/// this sentence for the `RevokeCertificate` row of the class (`L-4C8B8B5F`) member for
/// member, beside its one-second window, its call count and its rate.
fn acm_ca_request_rate(
    api_name: &str,
    certificate_authority: &str,
    requests_per_second: f64,
) -> QuotaRow {
    quota(
        format!("Rate of {api_name} requests ({certificate_authority})"),
        requests_per_second,
    )
    .period(1, "SECOND")
    .metric(call_count_metric(ACM_USAGE_SERVICE, api_name))
    .describe(&format!(
        "The maximum number of {api_name} requests per second to an ACME endpoint \
         ({certificate_authority})."
    ))
}

/// The requests per second ACM publishes the rate of an ACME-endpoint operation at.
///
/// SOURCE: the recorded default-quota listing of `acm`, which states this same rate for
/// EVERY one of its ACME-endpoint rate rows the evidence behind this catalog cites
/// (`L-DD60D132`, `L-8849A1A8`, `L-A7230D7D`, the domain-validation row `L-74BB4A99`,
/// the endpoint-listing row `L-EF1F514F` and the CA-fronted rows `L-4C8B8B5F` and
/// `L-67CE8F15`, whose rates that evidence states member for member) — so it is the rate
/// that sub-class is published at rather than one row's own limit, and the cited rows of
/// it carry it alike. A rate row OUTSIDE that sub-class is not filled in from here: it
/// stays unpublished until its own rate is stated.
const ACME_API_REQUEST_RATE: f64 = 50.0;

/// AWS Certificate Manager's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `acm` service code (what `aws
/// service-quotas list-aws-default-service-quotas --service-code acm` reports, which is
/// the "Quotas" page of the AWS Certificate Manager User Guide), and the recorded
/// default-quota listing of that code for which `QuotaCode` names which operation's
/// rate and what that rate is.
///
/// Every row is published under the `L-` code AWS mints for it, in code order; the
/// domain-validation rate (`L-74BB4A99`), the endpoint-listing rate (`L-EF1F514F`) and
/// the two rates of operations an ACME endpoint serves for a certificate authority
/// (`L-4C8B8B5F`, `L-67CE8F15`) are the rows that evidence states the operation, the
/// one-second window, the call count and the rate of. The
/// certificate-COUNT quotas this catalog used to publish under descriptive stand-in codes
/// (`ACMCertificates`, `ImportedCertificates`) are reported by that recording as surplus
/// entries and it states no AWS code for either quota, so those rows are dropped rather
/// than paired with a code this catalog would be guessing at. The rest of the service's
/// rate codes name no operation this catalog can cite — ACM publishes one rate quota per
/// API operation and the code is the only thing that says which operation a row is for —
/// so they stay in the default-quota-set gap rather than being bound to an operation
/// guessed at here.
pub(in crate::state) fn acm_quotas() -> Vec<QuotaRow> {
    vec![
        // The ACME-endpoint operations' rates, each published under the code AWS mints
        // for that one operation.
        //
        // The two rows whose operation is served on behalf of a CERTIFICATE AUTHORITY
        // name that CA in the row's own name and sentence, each as the evidence states
        // it (capitalised on the first, in lower case on the second).
        acm_ca_request_rate("RevokeCertificate", "Public CA", ACME_API_REQUEST_RATE)
            .code("L-4C8B8B5F"),
        acm_api_request_rate("DescribeAcmeExternalAccountBinding", ACME_API_REQUEST_RATE)
            .code("L-535A8003"),
        acm_ca_request_rate("ChangeAccountKey", "public CA", ACME_API_REQUEST_RATE)
            .code("L-67CE8F15"),
        acm_api_request_rate("CreateAcmeDomainValidation", ACME_API_REQUEST_RATE)
            .code("L-74BB4A99"),
        acm_api_request_rate("UpdateAcmeEndpoint", ACME_API_REQUEST_RATE).code("L-8849A1A8"),
        acm_api_request_rate("CreateAcmeEndpoint", ACME_API_REQUEST_RATE).code("L-A7230D7D"),
        acm_api_request_rate("ListAcmeDomainValidations", ACME_API_REQUEST_RATE)
            .code("L-DD60D132"),
        acm_api_request_rate("ListAcmeEndpoints", ACME_API_REQUEST_RATE).code("L-EF1F514F"),
    ]
}
