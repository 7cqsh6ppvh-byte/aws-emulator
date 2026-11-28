// SPDX-License-Identifier: CC0-1.0

//! The data-catalog integration a domain is configured with, as every reader reports it.
//!
//! RULE: an option container a domain's create or update carries is PERSISTED on the domain
//! and reported back from that one stored value — whole and member for member — by every
//! descriptor of the domain: `DomainStatus` reports the container itself and `DomainConfig`
//! reports it wrapped in its own `*Status` beside that option's revision, a later update
//! REPLACES the stored container and bumps that revision, and a domain no call configured the
//! option on reports no container for it at all.
//!
//! `smithy_query(query="shape",shape="com.amazonaws.opensearch#CatalogOptions,com.amazonaws.opensearch#CatalogOptionsStatus")`
//! declares `CatalogOptions` with a required `Enabled` ("whether the domain publishes data to
//! the catalog") and an optional `Catalog` ("the catalog that the domain publishes to", a
//! union whose one member is a service-managed Amazon S3 Tables catalog), and declares
//! `CatalogOptionsStatus` as that container beside an `OptionStatus` — so a client that reads
//! its catalog integration back must see the one it configured, or drift detection and
//! idempotent reconciliation have nothing to compare.
//!
//! The table spans the containers the class admits: publication on with an encrypted
//! service-managed catalog, on with encryption off, on naming the catalog with no encryption
//! settings at all, on naming no catalog, off, and no container at all.
//!
//! Every case drives the real wire path — a `restJson1` HTTP request through the
//! multi-service router into the mounted service — so what is asserted is what a client
//! sees. The harness is this crate's one test harness ([`super::domain_lifecycle`]).

use serde_json::{json, Value};

use super::domain_lifecycle::{settled_domain, Emulator};

/// One catalog integration to round-trip: the `CatalogOptions` a request carries, and the
/// domain it is configured on.
struct Row {
    case: &'static str,
    domain: &'static str,
    /// The container the request carries, or `None` for a request that carries none.
    catalog: Option<Value>,
}

/// The table. The key ARN below is a value the member carries, not one the service resolves:
/// `S3TablesEncryptionConfiguration$KmsKeyArn` is reported as the caller supplied it.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "publication on, with an encrypted service-managed catalog",
            domain: "cat-encrypted",
            catalog: Some(json!({
                "Enabled": true,
                "Catalog": {
                    "ServiceManagedS3Tables": {
                        "EncryptionConfiguration": {
                            "Enabled": true,
                            "KmsKeyArn":
                                "arn:aws:kms:us-east-1:123456789012:key/\
                                 11111111-2222-3333-4444-555555555555",
                        },
                    },
                },
            })),
        },
        Row {
            case: "publication on, with encryption switched off",
            domain: "cat-unencrypted",
            catalog: Some(json!({
                "Enabled": true,
                "Catalog": {
                    "ServiceManagedS3Tables": { "EncryptionConfiguration": { "Enabled": false } },
                },
            })),
        },
        Row {
            case: "publication on, naming the catalog with no encryption settings",
            domain: "cat-bare-catalog",
            catalog: Some(json!({
                "Enabled": true,
                "Catalog": { "ServiceManagedS3Tables": {} },
            })),
        },
        Row {
            case: "publication on, naming no catalog",
            domain: "cat-no-catalog",
            catalog: Some(json!({ "Enabled": true })),
        },
        Row {
            case: "publication off",
            domain: "cat-off",
            catalog: Some(json!({ "Enabled": false })),
        },
        Row {
            case: "no CatalogOptions at all",
            domain: "cat-absent",
            catalog: None,
        },
    ]
}

/// A `CreateDomain` body for `name`, carrying `catalog` when the row has one.
fn create_body(name: &str, catalog: Option<&Value>) -> Value {
    let mut body = json!({
        "DomainName": name,
        "EBSOptions": { "EBSEnabled": true, "VolumeType": "gp3", "VolumeSize": 10 },
    });
    if let Some(catalog) = catalog {
        body["CatalogOptions"] = catalog.clone();
    }
    body
}

/// RULE (the create half): the catalog integration a create asked for is persisted and
/// reported back whole by every reader of the stored domain, and a create that asked for none
/// leaves the domain reporting no container.
#[tokio::test]
async fn the_catalog_options_a_create_asks_for_round_trip_through_every_reader() {
    let emulator = Emulator::new();

    for row in rows() {
        let case = row.case;
        let created = emulator
            .create(create_body(row.domain, row.catalog.as_ref()))
            .await;
        assert_eq!(
            created.status, 200,
            "case {case:?}: expected 200 from CreateDomain, got {} with {:?}",
            created.status, created.body
        );
        let described = emulator.describe(row.domain).await;
        assert_eq!(
            described.status, 200,
            "case {case:?}: expected 200 from DescribeDomain, got {} with {:?}",
            described.status, described.body
        );
        let config = emulator.describe_config(row.domain).await;
        assert_eq!(
            config.status, 200,
            "case {case:?}: expected 200 from DescribeDomainConfig, got {} with {:?}",
            config.status, config.body
        );

        // The two descriptors of the domain report the container itself, and the
        // configuration reports it inside its own `*Status`.
        let status_readers = [
            (
                "CreateDomain",
                created.body["DomainStatus"]["CatalogOptions"].clone(),
            ),
            (
                "DescribeDomain",
                described.body["DomainStatus"]["CatalogOptions"].clone(),
            ),
            (
                "DescribeDomainConfig",
                config.body["DomainConfig"]["CatalogOptions"]["Options"].clone(),
            ),
        ];
        match &row.catalog {
            Some(requested) => {
                for (reader, reported) in &status_readers {
                    assert_eq!(
                        reported, requested,
                        "case {case:?} ({reader}): expected the configured CatalogOptions \
                         {requested:?}, got {reported:?}"
                    );
                }
                // An option the domain holds a value for carries its own revision, which is
                // what a later update bumps.
                let version = config.body["DomainConfig"]["CatalogOptions"]["Status"]
                    ["UpdateVersion"]
                    .as_u64();
                assert!(
                    version.is_some_and(|version| version >= 1),
                    "case {case:?} (DescribeDomainConfig): expected the option's own revision, \
                     got {:?}",
                    config.body["DomainConfig"]["CatalogOptions"]["Status"]
                );
            }
            None => {
                for (reader, reported) in &status_readers {
                    assert_eq!(
                        reported,
                        &Value::Null,
                        "case {case:?} ({reader}): a domain configured with no catalog reports \
                         no container, got {reported:?}"
                    );
                }
                assert_eq!(
                    config.body["DomainConfig"]["CatalogOptions"],
                    Value::Null,
                    "case {case:?} (DescribeDomainConfig): expected no CatalogOptions container \
                     at all, got {:?}",
                    config.body["DomainConfig"]["CatalogOptions"]
                );
            }
        }
    }
}

/// RULE (the update half): an `UpdateDomainConfig` that names the option REPLACES the stored
/// container, every reader reports the new one, and the option's own revision rises with each
/// change.
#[tokio::test]
async fn an_update_replaces_the_stored_catalog_options_for_every_reader() {
    let emulator = Emulator::new();
    let name = "cat-updated";

    let created = emulator.create(create_body(name, None)).await;
    assert_eq!(
        created.status, 200,
        "case the domain under update: expected 200 from CreateDomain, got {} with {:?}",
        created.status, created.body
    );

    let mut previous_version = 0;
    for row in rows() {
        let Some(requested) = row.catalog else {
            // A request that names no container asks for no change of this option, which the
            // create half covers; the update half is about the containers it does name.
            continue;
        };
        let case = row.case;
        // The service applies one change of a domain at a time, so each update starts from a
        // settled domain — the condition a client polls for, never a fixed wait.
        settled_domain(&emulator, name).await;

        let updated = emulator
            .update_config(name, json!({ "CatalogOptions": requested.clone() }))
            .await;
        assert_eq!(
            updated.status, 200,
            "case {case:?}: expected 200 from UpdateDomainConfig, got {} with {:?}",
            updated.status, updated.body
        );
        let described = emulator.describe(name).await;
        let config = emulator.describe_config(name).await;

        for (reader, reported) in [
            (
                "UpdateDomainConfig",
                updated.body["DomainConfig"]["CatalogOptions"]["Options"].clone(),
            ),
            (
                "DescribeDomain",
                described.body["DomainStatus"]["CatalogOptions"].clone(),
            ),
            (
                "DescribeDomainConfig",
                config.body["DomainConfig"]["CatalogOptions"]["Options"].clone(),
            ),
        ] {
            assert_eq!(
                reported, requested,
                "case {case:?} ({reader}): expected the container the update set \
                 {requested:?}, got {reported:?}"
            );
        }

        // Each change of the option is a revision of its own, so a caller diffing the
        // configuration can tell one from the next.
        let version = config.body["DomainConfig"]["CatalogOptions"]["Status"]["UpdateVersion"]
            .as_u64()
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected the option's own revision, got {:?}",
                    config.body["DomainConfig"]["CatalogOptions"]["Status"]
                )
            });
        assert!(
            version > previous_version,
            "case {case:?}: expected a revision above the previous {previous_version}, got \
             {version}"
        );
        previous_version = version;
    }
}
