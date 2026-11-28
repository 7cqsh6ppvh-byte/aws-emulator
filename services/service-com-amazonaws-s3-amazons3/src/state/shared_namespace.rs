// SPDX-License-Identifier: CC0-1.0

//! The bucket names Amazon S3's SHARED namespace already holds outside this account.
//!
//! "Amazon S3 general purpose buckets exist in a global namespace, which means that each
//! bucket name must be unique across all Amazon Web Services accounts in all the Amazon Web
//! Services Regions within a partition" (`CreateBucket`'s own documentation). So not every
//! name a caller has not created is a name this account can take: a name another account
//! already holds is one no account but that one can hold a bucket under, however the request
//! asks for it.
//!
//! [`aws_published`] carries one such family already — the world-readable buckets AWS
//! publishes sample data in, which this emulator HOLDS so that a documented read of them is
//! served. This module carries the other: names that belong to another account and whose
//! CONTENTS this emulator serves nothing of. Nothing resolves these names to a bucket, so
//! every read of one answers exactly what it answers for a name that resolves to nothing —
//! which is within what Amazon S3 itself answers for a bucket of another account a caller
//! has no permission on ("if the bucket does not exist or you do not have permission to
//! access it, the `HEAD` request returns a generic `400 Bad Request`, `403 Forbidden` or
//! `404 Not Found` code", `HeadBucket`'s own documentation). What the catalog decides is the
//! one thing it is here for: the name is NOT AVAILABLE, so every path that would claim it
//! ([`super::ComAmazonawsS3Amazons3State::create_bucket`],
//! [`super::ComAmazonawsS3Amazons3State::provision_bucket`], and so every other emulated
//! service that stands a bucket up for a resource of its own) is answered
//! [`super::BucketCreation::NameTaken`] and writes nothing.
//!
//! [`aws_published`]: super::aws_published
//!
//! The entries are the buckets AWS's own documentation points a client's reads at while
//! holding them in AWS's accounts rather than the caller's — the public datasets of the
//! Registry of Open Data on AWS, each named by the service documentation that queries it.
//! The catalog is fixed at compile time, so which names are taken is settled before the
//! first request and no call can add to it.

/// The names the shared namespace holds OUTSIDE this account, which no caller here can
/// create a bucket under.
///
/// Each entry is a bucket an AWS-published dataset lives in, named by the AWS documentation
/// that reads it:
///
/// * `amazon-reviews-pds` — the Amazon Customer Reviews Dataset, which the Amazon Athena
///   User Guide queries directly (*Querying the Amazon Customer Reviews Dataset*);
/// * `nyc-tlc` — the New York City Taxi and Limousine Commission trip records of the
///   Registry of Open Data on AWS, read by the Athena and AWS Glue documentation;
/// * `noaa-ghcn-pds` — the NOAA Global Historical Climatology Network Daily dataset of that
///   registry, which the Athena documentation reads partitioned data from;
/// * `commoncrawl` — the Common Crawl corpus of that registry;
/// * `aws-bigdata-blog` — the artifacts the AWS Big Data Blog's own walkthroughs read.
pub const BUCKETS_HELD_OUTSIDE_THE_ACCOUNT: &[&str] = &[
    "amazon-reviews-pds",
    "nyc-tlc",
    "noaa-ghcn-pds",
    "commoncrawl",
    "aws-bigdata-blog",
];

/// Whether the shared namespace holds a bucket named `name` outside this account.
///
/// One reader, so the account's own `CreateBucket`, a service provisioning a bucket for a
/// resource of its own, and any other caller that asks whether a name can be claimed cannot
/// disagree about which names are already taken.
#[must_use]
pub fn held_outside_the_account(name: &str) -> bool {
    BUCKETS_HELD_OUTSIDE_THE_ACCOUNT.contains(&name)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a name the catalog carries is held outside this account, and a name outside the
    /// catalog is not — including the names a caller's own buckets are shaped like and the
    /// near-misses of a catalogued name, since the namespace is keyed by the whole name.
    #[test]
    fn the_catalog_decides_which_names_the_shared_namespace_already_holds() {
        // Walked, so an entry added to the catalog is covered without a row here.
        for name in BUCKETS_HELD_OUTSIDE_THE_ACCOUNT {
            assert!(
                held_outside_the_account(name),
                "case {name:?}: a catalogued name is held outside the account"
            );
        }
        // Each row differs along a way a name could be close to a catalogued one: a suffix,
        // a prefix, a missing character, another separator — and a name of a shape a caller
        // creates its own buckets under.
        for name in [
            "amazon-reviews-pds-copy",
            "my-amazon-reviews-pds",
            "amazon-reviews-pd",
            "amazon.reviews.pds",
            "nyc-tlc-2026",
            "a-bucket-of-the-callers-own",
            "",
        ] {
            assert!(
                !held_outside_the_account(name),
                "case {name:?}: a name the catalog does not carry is the account's to claim"
            );
        }
    }
}
