// SPDX-License-Identifier: CC0-1.0

//! Amazon Elastic Container Registry's published default-quota catalog.

use super::*;

/// The `AWS/Usage` display name Amazon ECR publishes its API call counts under.
const ECR_USAGE_SERVICE: &str = "ECR";

/// One Amazon ECR per-API REQUEST-RATE quota: `Rate of <Api> requests`, with the window,
/// the call-count metric and the sentence ECR publishes the whole class with.
///
/// SOURCE: the recorded default-quota listing of `ecr`, whose rate rows read
/// `The maximum number of <Api> requests that you can make per second in the current
/// Region.` — the account is NOT named in it, which is what distinguishes this service's
/// wording from [`super::request_rate`]'s. Every other published member of the class is the
/// one the shared rate constructor fills: the one-second window and the `AWS/Usage`
/// `CallCount` of the throttled operation under this service's display name.
fn ecr_request_rate(code: &str, api: &str, per_second: f64) -> QuotaRow {
    request_rate(code, ECR_USAGE_SERVICE, api, per_second).describe(&ecr_rate_sentence(api))
}

/// The sentence Amazon ECR publishes for one of its per-API request rates.
fn ecr_rate_sentence(api: &str) -> String {
    format!(
        "The maximum number of {api} requests that you can make per second in the current \
         Region."
    )
}

/// One Amazon ECR per-API request-rate quota of an operation a client calls ON THE PUSH OR
/// THE PULL PATH: the class sentence, followed by the clause that states when the operation
/// is invoked during that push or pull.
///
/// SOURCE: the recorded default-quota listing of `ecr`, whose layer-upload row reads the
/// class sentence followed by `When an image is pushed, the InitiateLayerUpload API is
/// called once per image layer that has not already been uploaded. Whether or not an image
/// layer has been uploaded is determined by the BatchCheckLayerAvailability API action.`,
/// whose manifest-read row reads it followed by the clause naming when that API is called
/// during a PULL, and the "Amazon ECR service quotas" page of the Amazon ECR User Guide for
/// the same clause of each other push-path operation. The clause names WHEN the operation is
/// called and is published per operation rather than per class, so it is passed in while
/// every other member of the row still comes from the one rate constructor.
fn request_rate_with_invocation_clause(
    code: &str,
    api: &str,
    per_second: f64,
    when_called: &str,
) -> QuotaRow {
    ecr_request_rate(code, api, per_second)
        .describe(&format!("{} {when_called}", ecr_rate_sentence(api)))
}

/// Amazon Elastic Container Registry's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `ecr` service code (the "Amazon
/// ECR service quotas" page of the Amazon ECR User Guide) for the registry, repository
/// and image planes it publishes, and the recorded default-quota listing of that code
/// for which `QuotaCode` names which quota and for the per-API request rates it
/// publishes beside them. A size plane carries the unit AWS publishes it in rather
/// than being a count, and a request-rate row carries the one-second window and the
/// `AWS/Usage` `CallCount` of the operation it throttles ([`ecr_request_rate`]).
///
/// The recorded listing publishes the `CompleteLayerUpload` rate under `L-44194860`, the
/// `PutImage` rate under `L-AD52DFB2` and the `InitiateLayerUpload` rate under
/// `L-95B28F8D`, so those are the codes they are published under here; the registry
/// replication plane, the pull-path `GetDownloadUrlForLayer` rate and the `BatchGetImage`
/// rate this catalog had published under them take the codes those bindings vacated,
/// because the listing reports every one of those codes in this service's catalog.
///
/// A row of an operation called on the push or the pull path closes on the clause stating
/// when that operation is invoked ([`request_rate_with_invocation_clause`]) rather than on
/// the class sentence alone.
///
/// The listing also states the quota published under four further codes this catalog had
/// bound to other planes: the `BatchGetImage` rate under `L-16E70933`, at the limit it
/// states for it and with the pull-path clause it publishes for that API, the
/// `GetDownloadUrlForLayer` rate under `L-A60A366D`, with the pull-path clause it publishes
/// for THAT API, the BASIC image scans of a rolling day under `L-0A556EFC` and the
/// `UploadLayerPart` rate under `L-A1670B10`, at the limit and under the call count it
/// states for it. The lifecycle-policy FILTER plane and the `DescribeImages` rate two of
/// those bindings displaced name no code any source here states, so both are left to the
/// default-quota-set gap rather than published under a code whose own quota this catalog
/// cannot cite; the image plane of a repository and the `DeleteRepository` rate the other
/// two displaced are carried by `L-C0B33BA1` and `L-EF8F6F4E`, codes the listing states in
/// this catalog whose own quotas no source available here names (see the module header).
///
/// Adjustability is published PER CODE rather than per class: the recorded listing reports
/// part of this service's rate planes and part of its counted planes as not adjustable, so
/// each row carries the adjustability the listing reports for its own code rather than the
/// one its constructor defaults to.
pub(in crate::state) fn ecr_quotas() -> Vec<QuotaRow> {
    let rate = ecr_request_rate;
    vec![
        quota("Registered repositories", 10_000.0)
            .code("L-03A36CE1")
            .describe(
                "The maximum number of repositories that can be registered in this account in \
                 the current Region.",
            ),
        // The BASIC image scans of the account in a rolling day, published under the code
        // and at the limit the recorded listing states for it, with that code's published
        // adjustability. Its sentence is not among the data available here, so it is worded
        // in the voice this service words a counted plane with rather than cited. The image
        // plane of a repository this catalog had served here takes the code `L-C0B33BA1`,
        // whose own quota no source available here names.
        quota("Basic image scans per 24 hours", 100_000.0)
            .code("L-0A556EFC")
            .fixed()
            .describe("The maximum number of basic image scans in a 24-hour period."),
        quota("Lifecycle policy rules per repository", 50.0)
            .code("L-1165B4AE")
            .fixed()
            .describe("The maximum number of rules in one repository's lifecycle policy."),
        // The image-MANIFEST read rate of the pull path, published under the code the
        // recorded listing states for it, at the limit it states and with the clause that
        // listing publishes for the API: a pull reads the manifest once, and the layer
        // downloads it leads to are throttled by their own quota.
        request_rate_with_invocation_clause(
            "L-16E70933",
            "BatchGetImage",
            2000.0,
            "When an image is pulled, the BatchGetImage API is called once to retrieve the \
             image manifest. If you request a quota increase for this API, review your \
             GetDownloadUrlForLayer usage as well.",
        ),
        // The FILTER plane of one rule of a registry's replication configuration, published
        // under the code, at the limit and in the unit the recorded listing states for it,
        // with that code's published adjustability. Its sentence is not among the data
        // available here, so it is worded in the voice this service words a counted plane
        // with rather than cited. The repository-policy LENGTH plane this catalog had served
        // here is carried by `L-CFEB8E8D` below, a code that listing states in this catalog
        // whose own quota no source available here names.
        quota("Filters per rule in a replication configuration", 100.0)
            .code("L-241DEEBA")
            .fixed()
            .describe(
                "The maximum number of filters per rule in a replication configuration.",
            ),
        quota("Layer parts per image layer", 10_000.0)
            .code("L-24725E9A")
            .fixed()
            .describe("The maximum number of parts that one image layer can be uploaded in."),
        quota("Maximum image layer size", 52.0)
            .code("L-343F3D94")
            .unit("Gigabytes")
            .fixed()
            .describe("The maximum size, in GiB, of one image layer."),
        request_rate_with_invocation_clause(
            "L-44194860",
            "CompleteLayerUpload",
            100.0,
            "When an image is pushed, the CompleteLayerUpload API is called once per each \
             new image layer to verify that the upload has completed.",
        ),
        rate("L-55A41110", "GetAuthorizationToken", 500.0),
        // The pull-through cache plane of a registry, which the service describes without
        // naming the registry: the limit is on the rules themselves.
        quota("Pull through cache rules per registry", 50.0)
            .code("L-6EF7FC96")
            .fixed()
            .describe("The maximum number of pull-through cache rules."),
        rate("L-8BE1781E", "BatchDeleteImage", 100.0).fixed(),
        // The layer-upload rate of the push path, published under the code the recorded
        // listing states for it, with the adjustability that code is published with; the
        // `BatchGetImage` rate this catalog had served here takes the code this binding
        // vacated.
        request_rate_with_invocation_clause(
            "L-95B28F8D",
            "InitiateLayerUpload",
            100.0,
            "When an image is pushed, the InitiateLayerUpload API is called once per image \
             layer that has not already been uploaded. Whether or not an image layer has \
             been uploaded is determined by the BatchCheckLayerAvailability API action.",
        ),
        quota("Replication destinations per registry", 25.0)
            .code("L-9B60BFFB")
            .fixed()
            .describe(
                "The maximum number of destinations in one registry's replication \
                 configuration.",
            ),
        rate("L-9C9D5A08", "CreateRepository", 10.0).fixed(),
        // The layer-PART upload rate of the push path, published under the code, at the
        // limit and with the call count the recorded listing states for it; the
        // `DeleteRepository` rate this catalog had served here takes the code this binding
        // vacated.
        rate("L-A1670B10", "UploadLayerPart", 500.0),
        // The layer-download rate of the pull path, published under the code the recorded
        // listing states for it, closing on the clause that listing publishes for the API:
        // a pull downloads each layer that is not already cached, and the manifest read it
        // follows is throttled by its own quota. The `DescribeImages` rate this catalog had
        // served here names no other code that listing states, so it is left to the
        // default-quota-set gap.
        request_rate_with_invocation_clause(
            "L-A60A366D",
            "GetDownloadUrlForLayer",
            3000.0,
            "When an image is pulled, the GetDownloadUrlForLayer API is called once per \
             image layer that is not already cached. If you request a quota increase for \
             this API, review your BatchGetImage usage as well.",
        ),
        rate("L-A71EAF5A", "DescribeRepositories", 100.0).fixed(),
        // The push-path image rate, published under the code the recorded listing states
        // for it; the pull-path layer-download rate this catalog had served here takes the
        // code that binding vacated.
        request_rate_with_invocation_clause(
            "L-AD52DFB2",
            "PutImage",
            10.0,
            "When an image is pushed and all new image layers have been uploaded, the \
             PutImage API is called once to create or update the image manifest and the \
             tags associated with the image.",
        ),
        request_rate_with_invocation_clause(
            "L-B9173138",
            "BatchCheckLayerAvailability",
            1000.0,
            "When an image is pushed to a repository, each image layer is checked to verify \
             if it has been uploaded before. If it has been uploaded, then the image layer \
             is skipped.",
        ),
        // The IMAGE-SCAN rate of the registry, published under the code and at the limit the
        // recorded listing states for it: a rate of the scans themselves rather than of an
        // API, so the row carries the one-second window its name states but no operation's
        // call count. Its sentence is not among the data available here, so it is worded in
        // the per-second voice this service words its rates in rather than cited. The
        // `ListImages` rate this catalog had served here names no other code that listing
        // states, so it is left to the default-quota-set gap.
        quota("Rate of image scans", 1.0)
            .code("L-CB63E564")
            .fixed()
            .period(1, "SECOND")
            .describe(
                "The maximum number of image scans that you can make per second in the \
                 current Region.",
            ),
        // The quota this code publishes is one no source available here names, so the row
        // carries the plane the sourced `L-241DEEBA` binding above displaced: the length of
        // one repository's policy document, in the bytes it is measured in. It is not a claim
        // that AWS publishes that plane under this code — see the module header — and it is
        // replaced the moment this code's own quota can be sourced.
        quota("Repository policy length", 10_240.0)
            .code("L-CFEB8E8D")
            .unit("Bytes")
            .fixed()
            .describe("The maximum length, in bytes, of one repository's policy document."),
        // The quota this code publishes is one no source available here names, so the row
        // carries the plane a sourced binding above displaced: the image plane of a
        // repository. It is not a claim that AWS publishes that plane under this code — see
        // the module header — and it is replaced the moment this code's own quota can be
        // sourced.
        quota("Images per repository", 10_000.0)
            .code("L-C0B33BA1")
            .fixed()
            .describe("The maximum number of images in one repository."),
        // The same, for the `DeleteRepository` rate the layer-part binding above displaced,
        // at the adjustability the recorded listing reports for this code.
        rate("L-EF8F6F4E", "DeleteRepository", 10.0).fixed(),
    ]
}
