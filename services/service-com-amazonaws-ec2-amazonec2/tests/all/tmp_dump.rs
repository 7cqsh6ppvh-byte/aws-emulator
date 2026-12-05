// SPDX-License-Identifier: CC0-1.0

//! `DescribeInstanceTypes` is a REPORT of the catalog, so reading a row cannot change what a
//! later caller sees: the rows this fix tabulates must come back identical on a second read.
//!
//! The rule under test: an instance type is a fact of the catalog rather than a resource a
//! caller creates, so two calls that name one type serve the same row — every member of it,
//! byte for byte — whichever other type was read in between.

use super::ec2_query::{self, described_instance_type, element};

/// The Region the catalog is read for.
const REGION: &str = "us-west-2";

/// Rule: a repeated read of one instance type serves the same row, and reading another type in
/// between changes neither of them.
#[tokio::test]
async fn reading_a_catalog_row_twice_serves_the_same_row() {
    let (router, _engine) = ec2_query::emulator();

    // Rows: one size of each family whose published figures this fix tabulates, and a size of
    // each that holds a whole host, so a row read between two reads of another is one of a
    // different family.
    let types = [
        "c8gb.medium",
        "c8gb.48xlarge",
        "d3.8xlarge",
        "d3en.12xlarge",
        "x2iezn.2xlarge",
        "x2iezn.metal",
    ];
    let mut first = Vec::new();
    for instance_type in types {
        let body = described_instance_type(instance_type, &router, REGION, instance_type).await;
        first.push(reported_row(instance_type, &body));
    }
    for (index, instance_type) in types.iter().enumerate() {
        let body = described_instance_type(instance_type, &router, REGION, instance_type).await;
        let again = reported_row(instance_type, &body);
        assert_eq!(
            again, first[index],
            "case {instance_type:?}: a second read must serve the row the first one did, got \
             {again} after {}",
            first[index]
        );
    }
}

/// The reported row of one call, without the envelope's own per-call request id: the row is what
/// a second read must repeat, and the id of a request is that request's.
fn reported_row(case: &str, body: &str) -> String {
    element(body, "instanceTypeSet")
        .unwrap_or_else(|| panic!("case {case:?}: no instanceTypeSet reported, got {body}"))
}
