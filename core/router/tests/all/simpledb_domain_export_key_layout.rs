// SPDX-License-Identifier: CC0-1.0

//! The export-key-LAYOUT inputs that cannot be expressed as rows of the listing suite's
//! table.
//!
//! RULE: a domain export writes every artifact it produces into one key space composed of
//! the caller's `s3KeyPrefix` reproduced verbatim as its root ("The prefix string to be
//! used to generate the S3 object keys for export artifacts",
//! `smithy_query(query="operation",operation="StartDomainExport")`), then the
//! service-fixed segment, then the export's own id — the last segment of the minted
//! `exportArn` — then the exported domain's name, holding the manifest summary, the
//! manifest file naming the data objects, and those data objects.
//!
//! `all/simpledb_export_artifacts_are_located_by_listing.rs` walks that rule over a table
//! of prefix forms, domain-name forms and domain sizes, and owns the harness both suites
//! drive ([`Row`] and the helpers beside it). The two cases here are the ones that cannot
//! be rows of it:
//!
//! * a prefix carrying a SPACE, which the layout still reproduces verbatim — a key a
//!   prefix-scoped listing cannot name in its request URI, so the whole bucket is listed
//!   and every fetch of it goes percent-encoded;
//! * TWO exports sharing one bucket and one prefix, where the only thing telling their key
//!   spaces apart is the export id and the domain name the layout carries, so what each
//!   space holds has to be read back out of one listing of the whole bucket rather than
//!   from a listing scoped to either space.

use serde_json::Value;

// `query_wire` owns the URI-path encoder a key carrying a byte no URI conveys literally has
// to travel through, and the listing suite beside this one owns the row and the helpers both
// drive, so neither is written twice.
use crate::query_wire::path_encode;
use crate::simpledb_domain_export_writes_its_items_to_s3::{
    emulator, given_bucket, listed_keys, s3, BUCKET,
};
use crate::simpledb_export_artifacts_are_located_by_listing::{
    exported_key_space, Row, MANIFEST_FILE, MANIFEST_SUMMARY,
};

/// A prefix carrying a space is reproduced verbatim too: nothing about it is trimmed,
/// escaped or normalised, so the artifacts are keyed exactly where the layout says.
#[tokio::test]
async fn a_prefix_carrying_a_space_is_the_verbatim_root_of_the_key_space() {
    let router = emulator();
    given_bucket(&router).await;
    let row = Row {
        case: "a prefix carrying a space and dots",
        domain: "layout-spaced-domain",
        items: &[("row-1", "owner", "a")],
        prefix: Some("my dumps/v1.2"),
    };
    let case = row.case;
    let space = exported_key_space(&router, &row, "token-spaced").await;

    let keys = listed_keys(&router, case, "").await;
    let manifest_file_key = format!("{space}{MANIFEST_FILE}");
    for artifact in [format!("{space}{MANIFEST_SUMMARY}"), manifest_file_key.clone()] {
        assert!(
            keys.contains(&artifact),
            "case {case:?}: the export writes {artifact:?}, got {keys:?}"
        );
    }

    let (status, listing) = s3(
        &router,
        "GET",
        &format!("/{BUCKET}/{}", path_encode(&manifest_file_key)),
        &[],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the manifest file must be readable, got {status} with {listing:?}"
    );
    let named: Vec<String> = serde_json::from_str::<Vec<Value>>(&listing)
        .unwrap_or_else(|error| panic!("case {case:?}: {listing:?}: {error}"))
        .iter()
        .filter_map(|entry| {
            entry
                .get("dataFileS3Key")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .collect();
    assert!(
        !named.is_empty(),
        "case {case:?}: the manifest file enumerates the data objects, got {listing:?}"
    );
    for key in &named {
        assert!(
            key.starts_with(&space) && keys.contains(key),
            "case {case:?}: the data object {key:?} must be an object of {space:?}, got {keys:?}"
        );
        let (status, body) =
            s3(&router, "GET", &format!("/{BUCKET}/{}", path_encode(key)), &[]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: the data object {key:?} must be readable, got {status} with {body:?}"
        );
        let records: Vec<Value> = serde_json::from_str(&body)
            .unwrap_or_else(|error| panic!("case {case:?}: {key:?} is not JSON: {error}: {body}"));
        assert!(
            records
                .iter()
                .any(|record| record["itemName"] == serde_json::json!(row.items[0].0)),
            "case {case:?}: the data object {key:?} carries the domain's item {:?}, got {body}",
            row.items[0].0
        );
    }
}

/// Two exports into ONE bucket under ONE prefix: each fills its OWN key space, told apart by
/// the export id and the domain name the layout carries — so neither export's artifacts can
/// overwrite or be mistaken for the other's.
#[tokio::test]
async fn two_exports_into_one_prefix_each_hold_only_their_own_objects() {
    let router = emulator();
    given_bucket(&router).await;
    let rows = [
        Row {
            case: "the export of the first domain of one prefix",
            domain: "layout-shared-a",
            items: &[("row-a", "owner", "a")],
            prefix: Some("tokens"),
        },
        Row {
            case: "the export of the second domain of one prefix",
            domain: "layout-shared-b",
            items: &[("row-b", "owner", "b")],
            prefix: Some("tokens"),
        },
    ];

    let mut spaces: Vec<String> = Vec::new();
    for (round, row) in rows.iter().enumerate() {
        spaces.push(exported_key_space(&router, row, &format!("shared-token-{round}")).await);
    }

    // ONE listing of the whole bucket, which is what both exports wrote into, so what each
    // space holds is read rather than assumed from a listing scoped to that space.
    let everything = listed_keys(&router, "two exports into one prefix", "").await;
    for (row, space) in rows.iter().zip(&spaces) {
        let case = row.case;
        let held: Vec<&String> = everything
            .iter()
            .filter(|key| key.starts_with(space))
            .collect();
        for artifact in [MANIFEST_SUMMARY, MANIFEST_FILE] {
            let expected = format!("{space}{artifact}");
            assert!(
                held.contains(&&expected),
                "case {case:?}: {expected:?} must be an object of the bucket, got {everything:?}"
            );
        }
        // The item of the OTHER export is in the other space, never in this one: the data
        // this space holds is this domain's own.
        let sibling_item = rows
            .iter()
            .find(|other| other.domain != row.domain)
            .map(|other| other.items[0].0)
            .expect("the table holds two domains");
        let mut data_objects = 0;
        for key in &held {
            // The DATA objects of this space are the ones inside its data segment;
            // everything beside that segment DESCRIBES the export (its marker, its two
            // manifests and their checksums) and carries no items.
            if !key.starts_with(&format!("{space}data/")) {
                continue;
            }
            data_objects += 1;
            let (status, body) = s3(&router, "GET", &format!("/{BUCKET}/{key}"), &[]).await;
            assert_eq!(
                status, 200,
                "case {case:?}: the data object {key:?} must be readable, got {status} with \
                 {body:?}"
            );
            let records: Vec<Value> = serde_json::from_str(&body).unwrap_or_else(|error| {
                panic!("case {case:?}: {key:?} is not JSON: {error}: {body}")
            });
            let names: Vec<&str> = records
                .iter()
                .filter_map(|record| record["itemName"].as_str())
                .collect();
            assert!(
                names.contains(&row.items[0].0) && !names.contains(&sibling_item),
                "case {case:?}: the data object {key:?} carries this domain's item {:?} and \
                 not the other export's {sibling_item:?}, got {names:?}",
                row.items[0].0
            );
        }
        assert_eq!(
            data_objects, 1,
            "case {case:?}: this export's space holds its own data object, got {held:?}"
        );
    }
    assert_ne!(
        spaces[0], spaces[1],
        "case two exports into one prefix: each export has its own key space, got {spaces:?}"
    );
}
