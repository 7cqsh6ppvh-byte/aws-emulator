// SPDX-License-Identifier: CC0-1.0

//! Amazon S3's published default-quota catalog.

use super::*;

/// Amazon S3's published default-quota catalog.
///
/// SOURCE: AWS's published Service Quotas data for the `s3` service code (the "Amazon
/// S3 quotas" section of the Amazon S3 User Guide), and the recorded default-quota
/// listing of that code for which `QuotaCode` names which quota, for the units its
/// measured planes are published in and for the one-second window its transfer rate is
/// published over. The rest of the service's published catalog names no quota this
/// catalog can cite under the remaining codes that listing reports, so those rows are
/// left to the default-quota-set gap rather than published under a guessed binding
/// (see [`super::descriptive_quota_code`]).
///
/// That listing does state three further quotas of this service: the PART plane of one
/// multipart upload (`L-DEBF781C`, with the sentence it states for it), the MINIMUM size a
/// part of such an upload may have (`L-CD1053C4`, published in megabytes) and the TAG plane
/// of one resource (`L-6AF88990`), so those are published here under those codes. The
/// sentence the last two are published with is not among the data available here, so each
/// is worded in this service's own voice rather than cited, and each is published as NOT
/// adjustable: both are properties of the multipart-upload and tagging APIs rather than
/// account allowances.
pub(in crate::state) fn s3_quotas() -> Vec<QuotaRow> {
    vec![
        // The lifecycle-rule plane of a bucket, which AWS publishes as fixed: its
        // sentence names the configuration the rules are specified for, as the
        // replication-rule row below does.
        quota("Lifecycle rules", 1000.0)
            .code("L-146D5F0C")
            .fixed()
            .describe(
                "The maximum number of rules you can specify for an Amazon S3 lifecycle \
                 configuration",
            ),
        // The retrieval-request plane, published as a rate per second and as NOT
        // adjustable: its name, value, adjustability and sentence are the recorded
        // listing's, and that sentence counts the requests of the WHOLE ACCOUNT rather
        // than of one storage class.
        quota("S3 Glacier: Retrieval request rate per second.", 1000.0)
            .code("L-1923B91D")
            .fixed()
            .describe(
                "The maximum number of retrieval requests per second allowed per account.",
            ),
        quota("Replication Destinations", 28.0)
            .code("L-1A9B467F")
            .describe(
                "The number of destination S3 buckets you can add for each source S3 bucket \
                 across all replication rules.",
            ),
        // A quota published as a RATE of data moved rather than as a count, so it
        // carries the one-second window AWS publishes it over.
        quota("Replication transfer rate", 1.0)
            .code("L-349AD9CA")
            .unit("Gigabits")
            .period(1, "SECOND")
            .describe(
                "The maximum Replication Time Control transfer rate that you can replicate \
                 from the source region in this account.",
            ),
        // The TAG plane of one resource, published under the code the recorded listing
        // states for it, at the fifty tags the Amazon S3 User Guide publishes for a
        // resource's tag set and as not adjustable.
        quota("Tags per resource", 50.0)
            .code("L-6AF88990")
            .fixed()
            .describe("The number of tags that you can add to an Amazon S3 resource"),
        // The POLICY-size plane of a bucket, measured in kilobytes and published as NOT
        // adjustable: how large a bucket policy document may be is a property of the
        // service. The recorded listing publishes its sentence with the kilobytes named
        // in it, as the size plane below names its own unit.
        quota("Bucket policy", 20.0)
            .code("L-748707F3")
            .unit("Kilobytes")
            .fixed()
            .describe(
                "The maximum size (in KB) of a bucket policy for an Amazon S3 bucket",
            ),
        // The DIRECTORY-bucket plane of the account, which the recorded listing
        // publishes under this code at its published default, with the sentence it states
        // for it: the buckets that may be CREATED IN an account.
        quota("Directory buckets", 100.0)
            .code("L-775A314D")
            .describe(
                "The number of Amazon S3 directory buckets that you can create in an account",
            ),
        // A plane measured in the SIZE of one object rather than in a count of them,
        // and a HARD limit of the service: AWS publishes it as not adjustable, so no
        // increase can be asked for it.
        quota("Object size", 48.828125)
            .code("L-89BABEE8")
            .unit("Terabytes")
            .fixed()
            .describe("The maximum size (in TB) of an Amazon S3 object"),
        // The object-size plane of a CONSOLE upload, measured in gigabytes: the console
        // uploads one object in a single operation, so its ceiling is far below the
        // service's own object-size limit above. The recorded listing publishes it as NOT
        // adjustable — it is a property of the console's upload path — and words its
        // sentence with the gigabytes named in it.
        quota("Object size (Console upload)", 160.0)
            .code("L-9CD4D118")
            .unit("Gigabytes")
            .fixed()
            .describe(
                "The maximum size (in GB) of an Amazon S3 object that you can upload using \
                 the console",
            ),
        // The replication-rule plane of a bucket, which AWS publishes as not
        // adjustable.
        quota("Replication rules", 1000.0)
            .code("L-B461D596")
            .fixed()
            .describe(
                "The maximum number of rules you can specify in an Amazon S3 Replication \
                 configuration",
            ),
        // The MINIMUM size a part of a multipart upload may have, published under the code
        // the recorded listing states for it, in the megabytes it states and as not
        // adjustable.
        quota("Minimum part size", 5.0)
            .code("L-CD1053C4")
            .unit("Megabytes")
            .fixed()
            .describe(
                "The minimum size (in MB) of a part in an Amazon S3 Multipart upload",
            ),
        quota("General purpose buckets", 10_000.0)
            .code("L-DC2B2D3D")
            .describe("The maximum number of general purpose buckets."),
        // The PART plane of ONE multipart upload, published under the code, the limit and
        // the sentence the recorded listing states for it.
        quota("Parts", 10_000.0).code("L-DEBF781C").describe(
            "The maximum number of Amazon S3 object parts per Multipart upload",
        ),
        // The ACCESS-POINT plane of the account, which the recorded listing publishes
        // under this code at its published default and with the sentence it states for it:
        // the access points that may be created per region IN an account.
        quota("Access Points", 10_000.0)
            .code("L-FAABEEBA")
            .describe(
                "The number of Amazon S3 Access Points that you can create per region in an \
                 account",
            ),
    ]
}
