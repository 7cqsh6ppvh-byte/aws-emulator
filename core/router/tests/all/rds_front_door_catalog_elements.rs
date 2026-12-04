// SPDX-License-Identifier: CC0-1.0

//! The front-door catalog elements an SDK DocumentDB client really reads, through the
//! assembled router.
//!
//! An SDK DocumentDB client signs `rds` — the one signing name the three views of this
//! Query front door share — so its catalog reads resolve to the Amazon RDS view of that
//! door, while a request addressed by the DocumentDB routing key lands on the DocumentDB
//! view. The rule under test is therefore about the view the door's own signing name
//! resolves to: a record of its published engine-version and orderable-option catalogs
//! carries, for the document engine, the capability elements the recorded wire of such a
//! read carries on every record — `MinorEngineVersion`, `SupportsRDSProxy` and
//! `SupportsCluster` on an engine-version record, `MajorEngineVersion`,
//! `MinorEngineVersion` and `SupportsSnapshotUpgrade` on each of its upgrade targets, and
//! `SupportsOptimizedReads`, `SupportsOptimizedWrites` and `RequiresCustomProcessorFeatures`
//! on an orderable option — with the engine-fixed values the one shared engine catalog holds
//! (`service_common::docdb_engine_catalog`).
//!
//! The rows span every published release of that engine and an option of each instance
//! family it is offered in, so no element is read on one record alone. The peer view's own
//! records are read in the same run, for the one fact that distinguishes them: that view
//! projects the member set ITS model declares, which is pinned by
//! `rds_front_door_shared_catalogs.rs`, so these elements are not expected there.
//!
//! Assembling the router costs stack (see `boot_serve.rs`), so it is built — and the
//! requests driven — on an explicitly sized thread.

use std::sync::Arc;

use aws_emulator_router::{build_router, InMemoryEngine};

/// Keep this at or above `boot_serve.rs`'s stack: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The awsQuery API version every view of this front door shares.
const API_VERSION: &str = "2014-10-31";

/// The region every request below is signed for.
const REGION: &str = "us-west-2";

/// The engine whose own control plane publishes the capability catalog these elements are
/// read from, as its `Engine` member spells it.
const DOCUMENT_ENGINE: &str = "docdb";

/// The signing name every AWS SDK client of this front door sends, DocumentDB's included,
/// and so the routing key its catalog reads resolve to.
const SHARED_SIGNING_NAME: &str = "rds";

/// The elements the front door publishes on an engine-version record of that engine, each
/// with the value the engine's capability set holds.
const VERSION_ELEMENTS: [(&str, &str); 2] =
    [("SupportsRDSProxy", "false"), ("SupportsCluster", "false")];

/// The element published on each upgrade target of such a record.
const TARGET_ELEMENTS: [(&str, &str); 1] = [("SupportsSnapshotUpgrade", "false")];

/// The elements published on an orderable option of that engine.
const OPTION_ELEMENTS: [(&str, &str); 3] = [
    ("SupportsOptimizedReads", "false"),
    ("SupportsOptimizedWrites", "false"),
    ("RequiresCustomProcessorFeatures", "false"),
];

/// One instance class per family the document engine is offered in, so an option is read in
/// each of them rather than in one.
const OPTION_CLASSES: [&str; 6] = [
    "db.r5.large",
    "db.r6g.8xlarge",
    "db.r6gd.16xlarge",
    "db.r7g.xlarge",
    "db.t3.medium",
    "db.r5.24xlarge",
];

/// POST one awsQuery action to the router under `signing_name`'s routing key and hand back
/// the body.
fn call(
    router: &smithy_server_runtime::MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    signing_name: &str,
    action: &str,
    params: &[(&str, &str)],
) -> String {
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
    assert_eq!(
        status, 200,
        "case {signing_name:?} {action}: a catalog read is answered 200, got {status} with \
         {body}"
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

/// The `<tag>…</tag>` subtrees of `xml`, in document order. The reports below nest no tag
/// inside another of the same name, so the first closing tag ends the subtree.
fn subtrees(xml: &str, tag: &str) -> Vec<String> {
    let open = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut found = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find(&open) {
        let after = &rest[start..];
        let Some(end) = after.find(&close) else { break };
        found.push(after[..end + close.len()].to_string());
        rest = &after[end + close.len()..];
    }
    found
}

/// The first text `<tag>` carries in `subtree`, or `None` when it carries none.
fn element(subtree: &str, tag: &str) -> Option<String> {
    texts(subtree, tag).into_iter().next()
}

/// `record` with its `<tag>…</tag>` subtree cut out, so a record's OWN elements are read
/// without the ones of a record nested inside it: an engine-version record carries its
/// upgrade targets, and a target reports two of the same element names.
fn without(record: &str, tag: &str) -> String {
    let close = format!("</{tag}>");
    match (record.find(&format!("<{tag}")), record.find(&close)) {
        (Some(start), Some(end)) => {
            format!("{}{}", &record[..start], &record[end + close.len()..])
        }
        _ => record.to_string(),
    }
}

#[test]
fn the_view_an_sdk_document_client_reaches_publishes_the_front_door_catalog_elements() {
    std::thread::Builder::new()
        .name("rds-front-door-catalog-elements".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(engine);
            router.set_request_authentication(false);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a current-thread runtime");

            // ---------------------------------------------------------------
            // The engine-version catalog, and the upgrade targets inside it
            // ---------------------------------------------------------------
            let body = call(
                &router,
                &runtime,
                SHARED_SIGNING_NAME,
                "DescribeDBEngineVersions",
                &[("Engine", DOCUMENT_ENGINE), ("MaxRecords", "100")],
            );
            let records = subtrees(&body, "DBEngineVersion");
            assert!(
                records.len() > 1,
                "the front door publishes several releases of this engine, got {} in {body}",
                records.len()
            );
            let mut targets_read = 0usize;
            for record in &records {
                // The record's own elements, read with its upgrade-target list cut out: a
                // target reports two of the same element names.
                let own = without(record, "ValidUpgradeTarget");
                let version = element(&own, "EngineVersion").expect("a record names its release");
                let case = format!("{DOCUMENT_ENGINE} {version}");
                // The release's own minor component, read off the release number itself.
                let minor = version
                    .rsplit('.')
                    .next()
                    .expect("a release carries a minor component");
                let reported = element(&own, "MinorEngineVersion");
                assert_eq!(
                    reported,
                    Some(minor.to_string()),
                    "case {case:?}: expected MinorEngineVersion {minor:?}, got {reported:?} \
                     in {record}"
                );
                for (name, value) in VERSION_ELEMENTS {
                    let reported = element(&own, name);
                    assert_eq!(
                        reported,
                        Some(value.to_string()),
                        "case {case:?}: expected {name} {value:?}, got {reported:?} in \
                         {record}"
                    );
                }
                for target in subtrees(record, "UpgradeTarget") {
                    let onto = element(&target, "EngineVersion")
                        .expect("a target names the release it leads to");
                    let case = format!("{case} -> {onto}");
                    // A target's two version components are the TARGET's own.
                    let (line, minor) = onto
                        .rsplit_once('.')
                        .expect("a release carries a line and a minor component");
                    let reported = (
                        element(&target, "MajorEngineVersion"),
                        element(&target, "MinorEngineVersion"),
                    );
                    assert_eq!(
                        reported,
                        (Some(line.to_string()), Some(minor.to_string())),
                        "case {case:?}: a target reports its own release components, got \
                         {reported:?} in {target}"
                    );
                    for (name, value) in TARGET_ELEMENTS {
                        let reported = element(&target, name);
                        assert_eq!(
                            reported,
                            Some(value.to_string()),
                            "case {case:?}: expected {name} {value:?}, got {reported:?} \
                             in {target}"
                        );
                    }
                    targets_read += 1;
                }
            }
            assert!(
                targets_read > 0,
                "the published releases have upgrade paths, so some target must have been \
                 read, read {targets_read}"
            );

            // ---------------------------------------------------------------
            // The orderable-option catalog
            // ---------------------------------------------------------------
            for class in OPTION_CLASSES {
                let body = call(
                    &router,
                    &runtime,
                    SHARED_SIGNING_NAME,
                    "DescribeOrderableDBInstanceOptions",
                    &[
                        ("Engine", DOCUMENT_ENGINE),
                        ("DBInstanceClass", class),
                        ("MaxRecords", "100"),
                    ],
                );
                let options = subtrees(&body, "OrderableDBInstanceOption");
                assert!(
                    !options.is_empty(),
                    "case {class:?}: this engine is offered on that class, so the report \
                     must carry its options, got {body}"
                );
                for option in &options {
                    let storage = element(option, "StorageType").unwrap_or_default();
                    let case = format!("{DOCUMENT_ENGINE} {class} {storage}");
                    for (name, value) in OPTION_ELEMENTS {
                        let reported = element(option, name);
                        assert_eq!(
                            reported,
                            Some(value.to_string()),
                            "case {case:?}: expected {name} {value:?}, got {reported:?} \
                             in {option}"
                        );
                    }
                }
            }

            // ---------------------------------------------------------------
            // The peer view, for the one fact that distinguishes it
            // ---------------------------------------------------------------
            let body = call(
                &router,
                &runtime,
                DOCUMENT_ENGINE,
                "DescribeOrderableDBInstanceOptions",
                &[
                    ("Engine", DOCUMENT_ENGINE),
                    ("DBInstanceClass", OPTION_CLASSES[0]),
                ],
            );
            let options = subtrees(&body, "OrderableDBInstanceOption");
            assert!(
                !options.is_empty(),
                "the DocumentDB view answers this read too, got {body}"
            );
            for option in &options {
                for (name, _) in OPTION_ELEMENTS {
                    let reported = element(option, name);
                    assert_eq!(
                        reported, None,
                        "the DocumentDB view projects the member set its own model declares, \
                         so {name} is not reported there, got {reported:?} in {option}"
                    );
                }
            }
        })
        .expect("the catalog-element thread starts")
        .join()
        .expect("the catalog-element thread finishes");
}
