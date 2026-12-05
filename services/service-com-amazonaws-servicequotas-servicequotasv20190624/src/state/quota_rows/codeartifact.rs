// SPDX-License-Identifier: CC0-1.0

//! AWS CodeArtifact's published default-quota catalog.

use super::*;

/// One CodeArtifact API request-rate quota: the requests per second the service accepts
/// for one operation.
///
/// CodeArtifact publishes a row of this class per throttled operation under the name
/// `<Api> requests per second`, and every member but the operation's own name and the value
/// is the same across the class — the window is one second and the `Description` is the
/// sentence of the class with the operation named in it — so one constructor fills them and
/// two rows of the class cannot drift apart.
///
/// SOURCE: the recorded default-quota listing of `codeartifact` for the name form, the
/// one-second window and the sentence, which states the CALLS that can be made to the
/// operation rather than describing the account.
fn requests_per_second(code: &str, api_name: &str, per_second: f64) -> QuotaRow {
    quota(format!("{api_name} requests per second"), per_second)
        .code(code)
        .period(1, "SECOND")
        .describe(&format!(
            "The maximum number of calls that can be made to {api_name} per second."
        ))
}

/// AWS CodeArtifact's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `codeartifact` service code (what
/// `aws service-quotas list-aws-default-service-quotas --service-code codeartifact`
/// reports, which is the "Quotas in CodeArtifact" page of the CodeArtifact User Guide), and
/// the recorded default-quota listing of that code for which `QuotaCode` names which quota,
/// for the `<Api> requests per second` wording of its rate rows and for each row's
/// adjustability. Every row carries the `L-` code AWS publishes the quota under.
///
/// The recorded listing names the code of the `CopyPackageVersions` rate (`L-308A4050`), of
/// the account's READ rate (`L-F39CF68A`), of the single-token request rate (`L-37894301`)
/// and of the `GetAuthorizationToken` rate (`L-0B362111`), so those rows are published
/// under those codes; the per-operation rates and the planes those bindings displaced are
/// left with no code of their own and are published under no row.
///
/// It also names the operation two further codes throttle and the rate each is published at:
/// `L-3072382D` is the `ListPackageVersionAssets` rate (200 calls a second) and `L-6C12FB34`
/// the `GetPackageVersionAsset` rate (50 a second). The `GetPackageVersionAsset` rate this
/// catalog had published under `L-3072382D` is therefore published under `L-6C12FB34`, and
/// the `DescribePackageVersion` rate that displaced names no code any source available here
/// states, so it is published under no row rather than under another operation's code.
pub(in crate::state) fn codeartifact_quotas() -> Vec<QuotaRow> {
    vec![
        // The `GetAuthorizationToken` rate, which the recorded listing publishes under THIS
        // code: the operation's own per-second throttle, named as the rate class names it
        // but worded with the sentence that listing states for this row, which counts the
        // tokens RETRIEVED rather than the calls made.
        quota("GetAuthorizationToken requests per second", 40.0)
            .code("L-0B362111")
            .period(1, "SECOND")
            .describe("The maximum number of authorization tokens retrieved per second."),
        // The `ListPackageVersionAssets` rate, which the recorded listing publishes under
        // THIS code at its own published figure.
        requests_per_second("L-3072382D", "ListPackageVersionAssets", 200.0),
        requests_per_second("L-308A4050", "CopyPackageVersions", 5.0),
        // The rate one AUTHENTICATION TOKEN may be used at: a per-second ceiling on the
        // requests made with a single token, which the recorded listing publishes as one an
        // account cannot have raised.
        quota("Requests per second using a single authentication token", 1200.0)
            .code("L-37894301")
            .fixed()
            .period(1, "SECOND")
            .describe(
                "The maximum number of requests per second using a single authentication \
                 token.",
            ),
        requests_per_second("L-3E27C79F", "PublishPackageVersion", 10.0),
        quota("Assets per package version", 350.0)
            .code("L-5B2BD2E1")
            .fixed()
            .describe("The maximum number of assets per package version."),
        quota("Upstream repositories searched", 25.0)
            .code("L-5D176989")
            .fixed()
            .describe(
                "The maximum number of upstream repositories searched when resolving a \
                 package.",
            ),
        requests_per_second("L-6010CAF9", "ListPackages", 200.0),
        // The `GetPackageVersionAsset` rate, which the recorded listing publishes under THIS
        // code at its own published figure. The `DescribePackageVersion` rate this code had
        // carried names no code any source available here states, so it is published under
        // no row (see the module header).
        requests_per_second("L-6C12FB34", "GetPackageVersionAsset", 50.0),
        quota("Repositories per domain", 1000.0)
            .code("L-86608C96")
            .describe("The maximum number of repositories that can be created per domain."),
        // The ACCOUNT's write-request rate: a per-second ceiling on the writes one account
        // may make, rather than a throttle of one operation, so it is published under its
        // own name and sentence.
        quota("Write requests per second from a single AWS account", 100.0)
            .code("L-A649E766")
            .period(1, "SECOND")
            .describe(
                "The maximum number of write requests from one AWS account per second.",
            ),
        quota("Asset file size", 5.0)
            .code("L-AA0DC56D")
            .unit("Gigabytes")
            .describe("The maximum file size per asset."),
        // The ANONYMOUS request rate: a per-second ceiling on requests that carry no
        // authentication token, counted per source IP address rather than per account, and
        // published as one a client cannot have raised.
        quota("Requests without authentication token per IP address", 600.0)
            .code("L-BD902DFC")
            .fixed()
            .period(1, "SECOND")
            .describe(
                "The maximum number of requests per second without an authentication token \
                 from a single IP address.",
            ),
        requests_per_second("L-CBBCDF5C", "ListPackageVersions", 200.0),
        quota("Direct upstreams per repository", 10.0)
            .code("L-D42B1EF2")
            .fixed()
            .describe(
                "The maximum number of direct upstream repositories per repository.",
            ),
        quota("Domains per AWS account", 10.0)
            .code("L-DD7208D3")
            .describe("The maximum number of domains that can be created per AWS account."),
        // The ACCOUNT's read-request rate, published beside its write one (`L-A649E766`) in
        // the same voice and over the same one-second window.
        quota("Read requests per second from a single AWS account", 800.0)
            .code("L-F39CF68A")
            .period(1, "SECOND")
            .describe(
                "The maximum number of read requests from one AWS account per second.",
            ),
    ]
}
