// SPDX-License-Identifier: CC0-1.0

//! Every instance class the document engine's own table publishes is ORDERABLE: the option
//! report offers it, and a create of a cluster member in it is accepted and reads back in it.
//!
//! The rule under test: `DescribeOrderableDBInstanceOptions` reports, for an engine whose own
//! control plane publishes an instance-class table, one option per (engine version, instance
//! class, storage type) that table offers — "the options that are available for an instance",
//! with `DBInstanceClass` "the instance class for an instance" — and what the report offers is
//! what `CreateDBInstance` accepts, since the report is what a client pre-flights a create
//! against. A family that table names is therefore published for every size it names, and a
//! class outside it is published for none.
//!
//! The rows below span the NVMe-backed memory-optimised family the catalog publishes beside
//! the other memory-optimised families of this engine: the size the issue that prompted this
//! suite cited, and sizes it did not (the smallest and the largest the family publishes), plus
//! a control class from another family of the same engine and two classes this engine is not
//! offered in at all — one a size its family does not publish, one a family of another control
//! plane's list.
//!
//! An SDK DocumentDB client signs `rds`, so its catalog reads and creates land on the Amazon
//! RDS view of the one shared front door, while a request addressed by the DocumentDB routing
//! key lands on the DocumentDB view; both views read the one shared class table, so every row
//! is driven through both.
//!
//! Assembling the router costs stack (see `boot_serve.rs`), so it is built — and the requests
//! driven — on an explicitly sized thread.

use std::sync::Arc;

use aws_emulator_router::{build_router, InMemoryEngine};

/// Keep this at or above `boot_serve.rs`'s stack: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The awsQuery API version every view of this front door shares.
const API_VERSION: &str = "2014-10-31";

/// The region every request below is signed for.
const REGION: &str = "us-west-2";

/// The engine whose own class table this suite is about, as its `Engine` member publishes it
/// ("Valid values: docdb").
const DOCUMENT_ENGINE: &str = "docdb";

/// The release the option rows are read for: the version a cluster created without an
/// `EngineVersion` runs, which the engine's catalog designates as its default.
const DOCUMENT_VERSION: &str = "5.0.0";

/// The storage types an option of this engine is offered with, in the order its own
/// `CreateDBCluster$StorageType` publishes them ("standard | iopt1"): a class is offered once
/// per type, because the type is part of what an order picks.
const STORAGE_TYPES: [&str; 2] = ["standard", "iopt1"];

/// One class read against the engine's published table, and whether that table offers it.
///
/// Source: the "Amazon DocumentDB instance classes" section of the Amazon DocumentDB Developer
/// Guide, which the emulator holds in `service_common::docdb_engine_catalog::INSTANCE_FAMILIES`
/// — the two burstable `medium` classes, the Intel memory-optimised `r5` line up to
/// `24xlarge`, and the Graviton `r6g`, `r6gd` and `r7g` lines up to `16xlarge`. `db.r6i.large`
/// is a class of this door's own Aurora list, which this engine is not offered in; and no
/// family of this engine publishes a `32xlarge` size.
const CLASS_ROWS: &[(&str, bool)] = &[
    ("db.r6gd.12xlarge", true),
    ("db.r6gd.large", true),
    ("db.r6gd.16xlarge", true),
    ("db.r6g.16xlarge", true),
    ("db.t3.medium", true),
    ("db.r6gd.32xlarge", false),
    ("db.r6i.large", false),
];

/// The class a cluster member is created in, to prove the published table and the create agree:
/// one of the NVMe-backed classes, which no create of this engine could name before the table
/// published the family.
const ORDERED_CLASS: &str = "db.r6gd.4xlarge";

/// POST one awsQuery action to the router under `signing_name`'s routing key and hand back the
/// status and the body.
fn call(
    router: &smithy_server_runtime::MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    signing_name: &str,
    action: &str,
    params: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={API_VERSION}");
    for (name, value) in params {
        body.push_str(&format!("&{name}={value}"));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("http://localhost/")
        .header("content-type", "application/x-www-form-urlencoded")
        .header("host", "localhost")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 \
                 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
                 SignedHeaders=host, Signature=not-verified"
            ),
        )
        .body(bytes::Bytes::from(body))
        .expect("a well-formed request");
    let response = runtime.block_on(router.dispatch(request));
    let status = response.status().as_u16();
    let body = String::from_utf8_lossy(response.body()).to_string();
    (status, body)
}

/// [`call`], asserting the call was answered 200 and handing back the body.
fn ok(
    router: &smithy_server_runtime::MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    signing_name: &str,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    let (status, body) = call(router, runtime, signing_name, action, params);
    assert_eq!(
        status, 200,
        "case {case:?} {signing_name:?} {action}: expected 200, got {status} with {body}"
    );
    body
}

/// Every text carried by `<tag>` elements of `xml`, in document order.
fn texts(xml: &str, tag: &str) -> Vec<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let mut found = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find(&open) {
        let after = &rest[start + open.len()..];
        let Some(end) = after.find(&close) else { break };
        found.push(after[..end].to_string());
        rest = &after[end + close.len()..];
    }
    found
}

#[test]
fn every_class_the_document_engines_table_publishes_is_orderable() {
    std::thread::Builder::new()
        .name("rds-document-orderable".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(engine);
            router.set_request_authentication(false);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a current-thread runtime");

            for key in ["rds", DOCUMENT_ENGINE] {
                for (class, offered) in CLASS_ROWS {
                    let case = format!("{class} via {key}");
                    let body = ok(
                        &router,
                        &runtime,
                        &case,
                        key,
                        "DescribeOrderableDBInstanceOptions",
                        &[
                            ("Engine", DOCUMENT_ENGINE),
                            ("EngineVersion", DOCUMENT_VERSION),
                            ("DBInstanceClass", class),
                        ],
                    );
                    let named = texts(&body, "DBInstanceClass");
                    // A class the table offers is published once per storage type the engine is
                    // ordered with; one it does not offer is published for no type at all.
                    let expected: Vec<String> = match offered {
                        true => STORAGE_TYPES.iter().map(|_| (*class).to_string()).collect(),
                        false => Vec::new(),
                    };
                    assert_eq!(
                        named, expected,
                        "case {case:?}: expected {expected:?}, got {named:?}"
                    );
                    if !offered {
                        continue;
                    }
                    // What such an option reports about the order it describes: the engine and
                    // the release it is orderable with, the engine's licence setting, a VPC
                    // offering, and the storage types in their published order.
                    let reported = (
                        texts(&body, "Engine"),
                        texts(&body, "EngineVersion"),
                        texts(&body, "LicenseModel"),
                        texts(&body, "StorageType"),
                    );
                    let per_option = |value: &str| {
                        STORAGE_TYPES
                            .iter()
                            .map(|_| value.to_string())
                            .collect::<Vec<_>>()
                    };
                    assert_eq!(
                        reported,
                        (
                            per_option(DOCUMENT_ENGINE),
                            per_option(DOCUMENT_VERSION),
                            per_option("na"),
                            STORAGE_TYPES
                                .iter()
                                .map(|storage_type| (*storage_type).to_string())
                                .collect::<Vec<_>>(),
                        ),
                        "case {case:?}: expected the engine's published option members, got \
                         {reported:?}"
                    );
                }

                // The whole report of one release, read for its ORDER: the options of a
                // release are published grouped by instance class, so the NVMe-backed family
                // is published as a block of its own between the two Graviton lines it sits
                // between — a client that pages or indexes into the report reads the option
                // metadata of the class at that position.
                let case = format!("the whole report via {key}");
                let whole = ok(
                    &router,
                    &runtime,
                    &case,
                    key,
                    "DescribeOrderableDBInstanceOptions",
                    &[
                        ("Engine", DOCUMENT_ENGINE),
                        ("EngineVersion", DOCUMENT_VERSION),
                        ("MaxRecords", "100"),
                    ],
                );
                let published = texts(&whole, "DBInstanceClass");
                let position = |family: &str, last: bool| {
                    let mut found = published
                        .iter()
                        .enumerate()
                        .filter(|(_, class)| class.starts_with(&format!("db.{family}.")))
                        .map(|(index, _)| index);
                    match last {
                        true => found.next_back(),
                        false => found.next(),
                    }
                };
                let order = (
                    position("r6g", true),
                    position("r6gd", false),
                    position("r6gd", true),
                    position("r7g", false),
                );
                let (last_r6g, first_r6gd, last_r6gd, first_r7g) = order;
                assert!(
                    [last_r6g, first_r6gd, last_r6gd, first_r7g]
                        .iter()
                        .all(Option::is_some)
                        && last_r6g < first_r6gd
                        && last_r6gd < first_r7g,
                    "case {case:?}: expected the NVMe family between the two Graviton lines, \
                     got {order:?} in {published:?}"
                );

                // The report is what a client pre-flights a create against, so a class it
                // offers is a class a member can be ordered in — read back through the
                // describe, not only off the create's own answer.
                let cluster = format!("orderable-{key}");
                let instance = format!("orderable-{key}-member");
                let case = format!("{ORDERED_CLASS} ordered via {key}");
                ok(
                    &router,
                    &runtime,
                    &case,
                    key,
                    "CreateDBCluster",
                    &[
                        ("DBClusterIdentifier", &cluster),
                        ("Engine", DOCUMENT_ENGINE),
                        ("MasterUsername", "docdbroot"),
                        ("MasterUserPassword", "a-secret-no-one-reads"),
                    ],
                );
                let created = ok(
                    &router,
                    &runtime,
                    &case,
                    key,
                    "CreateDBInstance",
                    &[
                        ("DBInstanceIdentifier", &instance),
                        ("DBInstanceClass", ORDERED_CLASS),
                        ("Engine", DOCUMENT_ENGINE),
                        ("DBClusterIdentifier", &cluster),
                    ],
                );
                let minted = texts(&created, "DBInstanceClass");
                assert_eq!(
                    minted,
                    vec![ORDERED_CLASS.to_string()],
                    "case {case:?}: the create answers the class it was given, got {minted:?}"
                );
                let described = ok(
                    &router,
                    &runtime,
                    &case,
                    key,
                    "DescribeDBInstances",
                    &[("DBInstanceIdentifier", &instance)],
                );
                let stored = texts(&described, "DBInstanceClass");
                assert_eq!(
                    stored,
                    vec![ORDERED_CLASS.to_string()],
                    "case {case:?}: the stored member is the class it was ordered in, got \
                     {stored:?}"
                );
            }
        })
        .expect("the orderable-class thread starts")
        .join()
        .expect("the orderable-class thread finishes");
}
