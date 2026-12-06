// SPDX-License-Identifier: CC0-1.0

//! The AWS-managed dashboard catalog is PUBLISHED data, end to end over the wire.
//!
//! The rule under test: an AWS-managed dashboard is the service's own published resource,
//! so the catalog every account holds is the same published set — each entry reachable by
//! the ARN the catalog publishes for it, reading back that entry's published name,
//! description, `AWS_MANAGED` type, publication instants and whole widget list — and no
//! entry outside that set is served.
//!
//! The tables below are therefore written out here rather than read back from the service:
//! the entries' resource ids, names and descriptions are the published catalog's, as the
//! wire record of `ListDashboards` and `GetDashboard` on a brand-new account shows them, and
//! so are every entry's whole `WidgetId` list ([`PUBLISHED_WIDGET_IDS`]) and the panels whose
//! configuration that record spells out ([`RECORDED_PANELS`], each row carrying only what the
//! record states for that panel). Everything else asserted here is the model's own:
//! `DashboardReference` requires `arn`, `name`, `type`, `createdAt` and `updatedAt`,
//! `GetDashboard` additionally requires `widgets`, `WidgetId` is 32 hexadecimal characters and
//! `Widget$configs` carries 1..2 configurations
//! (`smithy_query(query="shape",shape="DashboardReference,Widget")`).
//!
//! Every call goes through the real router, so what these tests assert is what an SDK
//! client sees.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The grammar of the text members a panel carries, from the one place this crate states it:
// the same compiled `@pattern` a refusal quotes.
use service_com_amazonaws_bcmdashboards_awsbcmdashboardsservice::state::ConstrainedText;

use super::dashboard_lifecycle::{call, ok_call, router};
// The scaffolding this suite shares with its siblings rather than copying: the paginated
// listing walk and the `WidgetId` shape check live in the catalog suite, and the one
// statement of what this service's not-found answer looks like in the not-found suite.
use super::managed_dashboard_catalog::{every_reference, is_widget_id, AWS_MANAGED};
use super::resource_not_found::assert_not_found;

/// When the catalog was published, as seconds since the Unix epoch: the `createdAt` every
/// published entry carries, from the recorded listing.
pub(crate) const PUBLISHED_AT: f64 = 1_786_644_000.0;

/// When the catalog was last revised, as seconds since the Unix epoch: the `updatedAt` of
/// every entry revised since publication, from the recorded listing.
pub(crate) const REVISED_AT: f64 = 1_787_079_600.0;

/// The published catalog: one row per entry, as
/// `(resource id, name, description, updatedAt)`.
///
/// Source: the recorded `ListDashboards` of a brand-new account and the recorded
/// `GetDashboard` of each of these ARNs — the catalog's own ids, text and instants, which
/// every account holds alike. The `Reservations` entry has not been revised since the
/// catalog was published, so its `updatedAt` is the publication instant itself.
pub(crate) const PUBLISHED_CATALOG: [(&str, &str, &str, f64); 5] = [
    (
        "4dc5619130f2463687fc45e003e4b930",
        "Cost Overview and Trends",
        "High-level view of your AWS costs, usage trends, and forecasts",
        REVISED_AT,
    ),
    (
        "b0e4f3ab71454cf48a7d148287222f9d",
        "Compute",
        "Compute spend, efficiency, and commitment health across your compute services",
        REVISED_AT,
    ),
    (
        "d2effbcc2dfd44eeb8ebec3f6e83382a",
        "Database",
        "Database spend, efficiency, and commitment health across your database services",
        REVISED_AT,
    ),
    (
        "a8f4e2b1c3d6490ea1b7f5c8d2e94a03",
        "Reservations",
        "Reserved Instance cost, utilization, and coverage health",
        PUBLISHED_AT,
    ),
    (
        "7b3c91d4e5f2a0186c4d8e9f1a2b3c4d",
        "Savings Plans",
        "Savings Plans utilization and coverage health",
        REVISED_AT,
    ),
];

/// The whole `WidgetId` list each published entry serves, keyed by the entry's resource id,
/// from that entry's recorded detail read.
///
/// A panel's id identifies the PANEL and not its place on a dashboard, which is why an id
/// appears in two rows wherever the catalog publishes the same reading on both entries — and
/// why a row holds only the ids the record places on THAT entry: the recorded read of an
/// entry carries no panel beyond them.
pub(crate) const PUBLISHED_WIDGET_IDS: [(&str, &[&str]); 5] = [
    (
        "4dc5619130f2463687fc45e003e4b930",
        &[
            "2a7e51a22e1c00af3843c5cccb82b046",
            "35d71261755663fa7f5aa289556472ef",
            "48381c58fdf60999c778deb93fc9284a",
            "a15901be3f2d2c9f07f2c90938ca73d3",
            "a18b58807f3934dbcfebd21ad359afaa",
            "a7a5c864d98bfa0bcb1359bd4e3529f3",
            "a80cc87050b1e60b97c65e38be2876ae",
            "b8fe9c2e86f1737da142b62be6e865a8",
            "ce2a10fcd1ab3961dc32b6a3c595166c",
            "d771f500c22cacaa952f1bba40260445",
        ],
    ),
    (
        "b0e4f3ab71454cf48a7d148287222f9d",
        &[
            "0241f9abbdbd20e3d93b196f40678f0f",
            "064adb1bb9690bf0fa1c85e9876c9ae4",
            "083532331e8f5e5e1487aa7ae50c74f7",
            "0874d882ac0b7b8d1343d6f54245ce8f",
            "16d66087316cf44454a2efdc86c0e2cf",
            "176354389adbb656d157b533fd239069",
            "31d834ccdeedda0007ee07a0c2f5e811",
            "434a31f03b942d9ce04a675c01c0a6f3",
            "548b95216f045ec2f5da23067f8e3768",
            "5b409f68aa9093525bfe5195b04cb975",
            "c5465ef3f521aa1c1be28b07625cff5d",
            "da7ad4ebb647e09f893b338b1cf42ad4",
            "f8b45d4e6069b5b3ba5ff44dfb5394b0",
        ],
    ),
    (
        "d2effbcc2dfd44eeb8ebec3f6e83382a",
        &[
            "01216d7f7d6e870db27b792d5d0345a8",
            "0d5ddc308ef25720bd8562bf4bba82b6",
            "423d943a56564575c875bdd732402fba",
            "4e40df2d0f9cb3ac7abb5d3688003be8",
            "51f0badeb0ddc3d0e5a76fdc7baa53b8",
            "559f2986324410639d4c80f5beb3cd0b",
            "721eb011eeaf1e687e19d7929defc99b",
            "9cfcef554e56b7042da915140598b563",
            "c38bf72d2d4bc27a135ed376bd1fa3a4",
            "fb17570c6dda591b0e782b79fbb56440",
            "fdef4552aa22ac47727c7ed8e5de4f84",
        ],
    ),
    (
        "a8f4e2b1c3d6490ea1b7f5c8d2e94a03",
        &[
            "083532331e8f5e5e1487aa7ae50c74f7",
            "51f0badeb0ddc3d0e5a76fdc7baa53b8",
            "539c389259acdcf07bec62ac4161446e",
            "77e82a3edc9e977a00c56ba2e80842af",
            "ad7743135629887f412539aba11687a7",
            "c1cf6a66575e56af84757e176f34bf0e",
            "c5465ef3f521aa1c1be28b07625cff5d",
            "c9f6e32918eb4dac492753fcaead75d4",
            "cea32ea06a810136bfe98f419c077616",
            "dbd67a9ddce0bf151bc13d92f6d64170",
            "e405c05549af8c0591a81d7d63f10c24",
            "e5c0db177b28e60f14ff86415df385fb",
            "fb17570c6dda591b0e782b79fbb56440",
        ],
    ),
    (
        "7b3c91d4e5f2a0186c4d8e9f1a2b3c4d",
        &[
            "0e672c5eb0cd76722126002798c54ba7",
            "340ae1c358c30fe9d9971a29113bff00",
            "347680899500e906f573587c8bc9a9c6",
            "394418214c2967dbb8adc2e0974ea42a",
            "3c990530b4b45ba456c93ccf6c0258aa",
            "40d727374c54df419fc4b162a03cfbe7",
            "434a31f03b942d9ce04a675c01c0a6f3",
            "4e40df2d0f9cb3ac7abb5d3688003be8",
            "cd071457df17c5708f88c46d16a30bca",
            "e856e20f051f124e39b20bd7982f5c83",
            "fb6d2f8cf6a44118f898249f8b55c962",
        ],
    ),
];

/// The ARN the catalog publishes for the entry under `resource_id`:
/// `DashboardArn`'s modelled form with the catalog's `managed-` resource-id prefix.
pub(crate) fn published_arn(resource_id: &str) -> String {
    engine::emulator_arn(
        "bcm-dashboards",
        "",
        &format!("dashboard/managed-{resource_id}"),
    )
}

/// Every dashboard reference `ListDashboards` reports, keyed by the ARN it carries — the
/// sibling suite's page walk, indexed so a row of the published table can be looked up.
async fn listing_by_arn(router: &MultiServiceRouter) -> BTreeMap<String, Value> {
    let mut references: BTreeMap<String, Value> = BTreeMap::new();
    for item in every_reference(router, 100).await {
        let arn = item["arn"]
            .as_str()
            .unwrap_or_else(|| panic!("a reference carries an arn: {item}"))
            .to_string();
        assert!(
            references.insert(arn.clone(), item).is_none(),
            "case the whole listing: {arn} was reported twice"
        );
    }
    references
}

/// The widgets the entry under `resource_id` serves, read back through `GetDashboard`.
async fn widgets_of(router: &MultiServiceRouter, resource_id: &str) -> Vec<Value> {
    let arn = published_arn(resource_id);
    let fetched = ok_call(router, "GetDashboard", &json!({"arn": arn})).await;
    fetched["widgets"]
        .as_array()
        .unwrap_or_else(|| panic!("case entry {resource_id}: widgets is @required: {fetched}"))
        .clone()
}

/// Each published entry is listed under the ARN the catalog publishes for it, with that
/// entry's published name, description, type and publication/revision instants — one row
/// per entry.
#[tokio::test]
async fn every_published_entry_is_listed_under_its_published_arn() {
    let router = router();
    let listed = listing_by_arn(&router).await;

    for (resource_id, name, description, revised_at) in PUBLISHED_CATALOG {
        let arn = published_arn(resource_id);
        let reference = listed
            .get(&arn)
            .unwrap_or_else(|| panic!("case {name:?}: expected a reference for {arn}, got none of {:?}", listed.keys().collect::<Vec<_>>()));
        assert_eq!(
            reference["name"].as_str(),
            Some(name),
            "case {name:?}: expected the published name, got {reference}"
        );
        assert_eq!(
            reference["description"].as_str(),
            Some(description),
            "case {name:?}: expected the published description, got {reference}"
        );
        assert_eq!(
            reference["type"].as_str(),
            Some(AWS_MANAGED),
            "case {name:?}: a published entry is AWS-managed, got {reference}"
        );
        // The instants are the catalog's own, so they are the published ones exactly — not
        // whatever the clock read when this store was built.
        assert_eq!(
            reference["createdAt"].as_f64(),
            Some(PUBLISHED_AT),
            "case {name:?}: expected the publication instant {PUBLISHED_AT}, got {reference}"
        );
        assert_eq!(
            reference["updatedAt"].as_f64(),
            Some(revised_at),
            "case {name:?}: expected the revision instant {revised_at}, got {reference}"
        );
    }
}

/// The published catalog is the WHOLE managed catalog: the account's AWS-managed references
/// are exactly the published ARNs, so no unpublished entry is served either.
#[tokio::test]
async fn the_managed_catalog_holds_exactly_the_published_entries() {
    let router = router();
    let listed = listing_by_arn(&router).await;

    let served: BTreeSet<String> = listed
        .iter()
        .filter(|(_, item)| item["type"].as_str() == Some(AWS_MANAGED))
        .map(|(arn, _)| arn.clone())
        .collect();
    let published: BTreeSet<String> = PUBLISHED_CATALOG
        .into_iter()
        .map(|(resource_id, _, _, _)| published_arn(resource_id))
        .collect();
    assert_eq!(
        served, published,
        "case a fresh account: expected exactly the published catalog, got {served:?}"
    );
}

/// Every published ARN reads back through `GetDashboard`: the published scalars, and a
/// widget list whose ids are 32-hex and distinct — the detail read AWS never fails.
#[tokio::test]
async fn every_published_arn_reads_back_with_its_widgets() {
    let router = router();

    for (resource_id, name, description, revised_at) in PUBLISHED_CATALOG {
        let arn = published_arn(resource_id);
        let (status, fetched) = call(&router, "GetDashboard", &json!({"arn": arn})).await;
        assert_eq!(
            status, 200,
            "case {name:?}: a published ARN is served, got {status}: {fetched}"
        );
        assert_eq!(
            fetched["arn"].as_str(),
            Some(arn.as_str()),
            "case {name:?}: expected the requested arn back, got {fetched}"
        );
        assert_eq!(
            fetched["name"].as_str(),
            Some(name),
            "case {name:?}: expected the published name, got {fetched}"
        );
        assert_eq!(
            fetched["description"].as_str(),
            Some(description),
            "case {name:?}: expected the published description, got {fetched}"
        );
        assert_eq!(
            fetched["type"].as_str(),
            Some(AWS_MANAGED),
            "case {name:?}: a published entry is AWS-managed, got {fetched}"
        );
        assert_eq!(
            fetched["createdAt"].as_f64(),
            Some(PUBLISHED_AT),
            "case {name:?}: expected the publication instant {PUBLISHED_AT}, got {fetched}"
        );
        assert_eq!(
            fetched["updatedAt"].as_f64(),
            Some(revised_at),
            "case {name:?}: expected the revision instant {revised_at}, got {fetched}"
        );

        let widgets = fetched["widgets"]
            .as_array()
            .unwrap_or_else(|| panic!("case {name:?}: widgets is @required: {fetched}"));
        assert!(
            !widgets.is_empty() && widgets.len() <= 20,
            "case {name:?}: expected 1..20 published widgets, got {}",
            widgets.len()
        );
        // The ids of one dashboard's widgets are DISTINCT, including the ones this
        // emulator derives for a panel whose published id is not recorded.
        let mut ids: BTreeSet<&str> = BTreeSet::new();
        for widget in widgets {
            let id = widget["id"].as_str().unwrap_or("<none>");
            assert!(
                is_widget_id(id),
                "case {name:?}: every widget carries a 32-hex WidgetId, got {id:?}"
            );
            assert!(
                ids.insert(id),
                "case {name:?}: a widget id is unique in one dashboard, but {id} repeats"
            );
        }
    }
}

/// EVERY published entry serves exactly the widget ids the catalog publishes for it — one
/// row per entry, from the ten-panel overview to the thirteen-panel compute and reservation
/// entries — so no published panel is missing and no panel AWS never published on that entry
/// is served.
#[tokio::test]
async fn every_entry_serves_exactly_its_published_widget_ids() {
    let router = router();

    for (resource_id, published_ids) in PUBLISHED_WIDGET_IDS {
        let widgets = widgets_of(&router, resource_id).await;
        let served: BTreeSet<&str> = widgets
            .iter()
            .map(|widget| widget["id"].as_str().unwrap_or("<none>"))
            .collect();
        let published: BTreeSet<&str> = published_ids.iter().copied().collect();
        assert_eq!(
            served, published,
            "case entry {resource_id}: expected the published widget ids {published:?}, got \
             {served:?}"
        );
        assert_eq!(
            widgets.len(),
            published_ids.len(),
            "case entry {resource_id}: expected {} published panels, got {}",
            published_ids.len(),
            widgets.len()
        );
    }
}

/// A panel the catalog publishes on two entries is ONE panel: both reads answer the same
/// widget, member for member, so a client that followed the id from either dashboard sees
/// the same panel.
#[tokio::test]
async fn a_panel_published_on_two_entries_reads_back_identically() {
    let router = router();

    // Every panel of every entry, indexed by id, so the ids published more than once can be
    // compared across the entries publishing them.
    let mut by_id: BTreeMap<&str, Vec<(&str, Value)>> = BTreeMap::new();
    for (resource_id, published_ids) in PUBLISHED_WIDGET_IDS {
        let widgets = widgets_of(&router, resource_id).await;
        for id in published_ids {
            let panel = widgets
                .iter()
                .find(|widget| widget["id"].as_str() == Some(*id))
                .unwrap_or_else(|| {
                    panic!("case entry {resource_id}: expected the published panel {id}")
                })
                .clone();
            by_id.entry(id).or_default().push((resource_id, panel));
        }
    }

    let shared: Vec<&&str> = by_id
        .iter()
        .filter(|(_, places)| places.len() > 1)
        .map(|(id, _)| id)
        .collect();
    assert!(
        shared.len() >= 6,
        "the published catalog shares panels between entries, so the check means something: \
         got {shared:?}"
    );
    for id in shared {
        let places = &by_id[*id];
        let (first_entry, first) = &places[0];
        for (entry, panel) in &places[1..] {
            assert_eq!(
                panel, first,
                "case panel {id}: entry {entry} and entry {first_entry} publish the same id, \
                 so the panel must read alike: {panel} vs {first}"
            );
        }
    }
}

/// The three published panels of the overview entry whose configuration the record spells
/// out, each read back by its published id: the query a panel runs and the way it is drawn
/// are the published ones.
#[tokio::test]
async fn the_recorded_overview_panels_carry_their_published_configuration() {
    let router = router();
    let (resource_id, name, _, _) = PUBLISHED_CATALOG[0];
    let arn = published_arn(resource_id);
    let fetched = ok_call(&router, "GetDashboard", &json!({"arn": arn})).await;
    let widgets = fetched["widgets"]
        .as_array()
        .unwrap_or_else(|| panic!("case {name:?}: widgets is @required: {fetched}"))
        .clone();
    let widget = |id: &str| -> Value {
        widgets
            .iter()
            .find(|widget| widget["id"].as_str() == Some(id))
            .unwrap_or_else(|| panic!("case widget {id}: expected a published widget, got none"))
            .clone()
    };

    // 'Committed vs Flexible Spend': an AmortizedCost STACK graph over a MONTHLY
    // costAndUsage query grouped by the PURCHASE_TYPE dimension, over a RELATIVE
    // -P12M..P0M range.
    let committed = widget("48381c58fdf60999c778deb93fc9284a");
    assert_eq!(
        committed["title"].as_str(),
        Some("Committed vs Flexible Spend"),
        "case the committed-spend panel: expected the published title, got {committed}"
    );
    let config = &committed["configs"][0];
    let query = &config["queryParameters"]["costAndUsage"];
    assert_eq!(
        query["metrics"],
        json!(["AmortizedCost"]),
        "case the committed-spend panel: expected the AmortizedCost metric, got {config}"
    );
    assert_eq!(
        query["granularity"].as_str(),
        Some("MONTHLY"),
        "case the committed-spend panel: expected a MONTHLY query, got {config}"
    );
    assert_eq!(
        query["groupBy"],
        json!([{"key": "PURCHASE_TYPE", "type": "DIMENSION"}]),
        "case the committed-spend panel: expected a PURCHASE_TYPE grouping, got {config}"
    );
    assert_eq!(
        query["timeRange"],
        json!({
            "startTime": {"type": "RELATIVE", "value": "-P12M"},
            "endTime": {"type": "RELATIVE", "value": "P0M"}
        }),
        "case the committed-spend panel: expected the -P12M..P0M relative range, got {config}"
    );
    assert_eq!(
        config["displayConfig"]["graph"]["AmortizedCost"]["visualType"].as_str(),
        Some("STACK"),
        "case the committed-spend panel: expected an AmortizedCost STACK graph, got {config}"
    );

    // The service-level panel: an UnblendedCost STACK graph grouped by SERVICE.
    let by_service = widget("2a7e51a22e1c00af3843c5cccb82b046");
    let config = &by_service["configs"][0];
    assert_eq!(
        config["queryParameters"]["costAndUsage"]["metrics"],
        json!(["UnblendedCost"]),
        "case the by-service panel: expected the UnblendedCost metric, got {config}"
    );
    assert_eq!(
        config["queryParameters"]["costAndUsage"]["groupBy"],
        json!([{"key": "SERVICE", "type": "DIMENSION"}]),
        "case the by-service panel: expected a SERVICE grouping, got {config}"
    );
    assert_eq!(
        config["displayConfig"]["graph"]["UnblendedCost"]["visualType"].as_str(),
        Some("STACK"),
        "case the by-service panel: expected an UnblendedCost STACK graph, got {config}"
    );

    // 'Budget Health': drawn as a table rather than a graph.
    let budget = widget("d771f500c22cacaa952f1bba40260445");
    assert_eq!(
        budget["title"].as_str(),
        Some("Budget Health"),
        "case the budget panel: expected the published title, got {budget}"
    );
    assert!(
        budget["configs"][0]["displayConfig"]["table"].is_object(),
        "case the budget panel: expected a table display, got {budget}"
    );
}

/// The catalog is published data, not an account's: two independent stores answer the same
/// catalog. (That a read leaves the catalog unchanged is the sibling suite's
/// `reading_the_catalog_changes_nothing`.)
#[tokio::test]
async fn the_catalog_is_identical_in_every_store() {
    let first = router();
    let second = router();

    let one = listing_by_arn(&first).await;
    let other = listing_by_arn(&second).await;
    assert_eq!(
        one, other,
        "case two fresh stores: every account holds the same published catalog"
    );

    for (resource_id, name, _, _) in PUBLISHED_CATALOG {
        let arn = published_arn(resource_id);
        let from_first = ok_call(&first, "GetDashboard", &json!({"arn": arn})).await;
        let from_second = ok_call(&second, "GetDashboard", &json!({"arn": arn})).await;
        assert_eq!(
            from_first, from_second,
            "case {name:?}: the published entry must read alike in every store"
        );
    }
}

/// An ARN of the managed form the catalog does NOT publish resolves to nothing: the read is
/// refused as not found, so the catalog's membership is what the store holds and not the
/// ARN's spelling.
#[tokio::test]
async fn a_managed_arn_outside_the_catalog_is_still_not_found() {
    let router = router();

    // Well-formed `managed-` ARNs that name no published entry: one id the emulator's
    // earlier hand-written seed used, one all-zero id, and one that differs from a
    // published id in its last character alone.
    let published = PUBLISHED_CATALOG[0].0;
    let (head, last) = published.split_at(published.len() - 1);
    let near_miss = format!("{head}{}", if last == "f" { "e" } else { "f" });
    for resource_id in [
        "6b1f0c5d2a8e4f3b9c7d1e0a5f8b2c4d",
        "00000000000000000000000000000000",
        near_miss.as_str(),
    ] {
        let arn = published_arn(resource_id);
        let (status, body) = call(&router, "GetDashboard", &json!({"arn": arn})).await;
        assert_not_found(&format!("unpublished {resource_id}"), &arn, status, &body);
    }
}

/// The `SERVICE` dimension values the recorded compute panels narrow the bill to, as those
/// panels' own filter lists them.
const COMPUTE_SERVICES: [&str; 12] = [
    "Amazon EC2 Container Registry (ECR)",
    "Amazon Elastic Container Service for Kubernetes",
    "EC2 - Other",
    "Amazon Elastic Compute Cloud - Compute",
    "Amazon Elastic Container Service",
    "AWS Lambda",
    "AWS App Runner",
    "Amazon Lightsail",
    "Amazon Elastic Container Registry Public",
    "AWS Parallel Computing Service",
    "Amazon EKS Anywhere",
    "AWS Outposts",
];

/// The `SERVICE` dimension values the recorded database panels narrow the bill to.
const DATABASE_SERVICES: [&str; 13] = [
    "Amazon Relational Database Service",
    "Amazon DynamoDB",
    "Amazon ElastiCache",
    "Amazon OpenSearch Service",
    "Amazon Redshift",
    "Amazon MemoryDB",
    "Amazon DocumentDB (with MongoDB compatibility)",
    "Amazon Neptune",
    "Amazon Keyspaces (for Apache Cassandra)",
    "Amazon Timestream",
    "AWS Database Migration Service",
    "Aurora DSQL",
    "Oracle Database@AWS",
];

/// The `SERVICE` dimension values the recorded EC2 cost panel narrows to, and the single
/// value the recorded EC2 reservation-coverage panel narrows to.
const EC2_SERVICES: [&str; 3] = [
    "Amazon EC2 Container Registry (ECR)",
    "EC2 - Other",
    "Amazon Elastic Compute Cloud - Compute",
];
const EC2_COMPUTE_SERVICE: [&str; 1] = ["Amazon Elastic Compute Cloud - Compute"];

/// The one `SERVICE` dimension value the recorded relational-database panels narrow to, and
/// the one the recorded in-memory-cache panels narrow to.
const RDS_SERVICE: [&str; 1] = ["Amazon Relational Database Service"];
const ELASTICACHE_SERVICE: [&str; 1] = ["Amazon ElastiCache"];

/// The `SERVICE` dimension values the recorded compute Savings-Plans-coverage panel narrows
/// to, in the order that panel's own filter lists them: the compute services a Savings Plan
/// can COVER, which is a narrower list than the compute bill the entry reports
/// ([`COMPUTE_SERVICES`]).
const SAVINGS_PLANS_COMPUTE_SERVICES: [&str; 5] = [
    "Amazon Elastic Compute Cloud - Compute",
    "Amazon EC2 Container Service",
    "Amazon Elastic Container Service",
    "Amazon Elastic Container Service for Kubernetes",
    "AWS Lambda",
];

/// The `SERVICE` dimension values the recorded database Savings-Plans-coverage panel narrows
/// to, in the order that panel's own filter lists them: the eligible part of
/// [`DATABASE_SERVICES`].
const SAVINGS_PLANS_DATABASE_SERVICES: [&str; 10] = [
    "Amazon Relational Database Service",
    "Amazon DynamoDB",
    "Amazon ElastiCache",
    "Amazon OpenSearch Service",
    "Amazon DocumentDB (with MongoDB compatibility)",
    "Amazon Neptune",
    "Amazon Keyspaces (for Apache Cassandra)",
    "Amazon Timestream",
    "AWS Database Migration Service",
    "Aurora DSQL",
];

/// The one `SERVICE` dimension value the recorded Redshift panels of the reservation entry
/// narrow to, and the one the recorded SageMaker coverage panel narrows to.
const REDSHIFT_SERVICE: [&str; 1] = ["Amazon Redshift"];
const SAGEMAKER_SERVICE: [&str; 1] = ["Amazon SageMaker"];

/// The one `SAVINGS_PLANS_TYPE` dimension value each kind of Savings Plan is filed under, as
/// the recorded utilization panels of the compute and database commitments carry it, and as
/// the recorded SageMaker and EC2-Instance utilization panels of the Savings Plans entry
/// carry theirs.
const COMPUTE_SAVINGS_PLANS_TYPE: [&str; 1] = ["ComputeSavingsPlans"];
const DATABASE_SAVINGS_PLANS_TYPE: [&str; 1] = ["DatabaseSavingsPlans"];
const SAGEMAKER_SAVINGS_PLANS_TYPE: [&str; 1] = ["SageMakerSavingsPlans"];
const EC2_INSTANCE_SAVINGS_PLANS_TYPE: [&str; 1] = ["EC2InstanceSavingsPlans"];

/// The `PURCHASE_TYPE` dimension value the recorded on-demand panel narrows to.
const ON_DEMAND_PURCHASE_TYPE: [&str; 1] = ["On Demand Instances"];

/// The `height` and `horizontalOffset` every recorded panel carries.
const RECORDED_HEIGHT: i64 = 4;
const RECORDED_HORIZONTAL_OFFSET: i64 = 0;

/// Every member of the `QueryParameters` union, so a panel can be held to carrying exactly
/// the one the record shows (`smithy_query(query="shape",shape="QueryParameters")`).
const QUERY_MEMBERS: [&str; 7] = [
    "costAndUsage",
    "savingsPlansCoverage",
    "savingsPlansUtilization",
    "reservationCoverage",
    "reservationUtilization",
    "budget",
    "costEfficiency",
];

/// One panel whose configuration the wire record spells out, carrying ONLY what the record
/// states for it: a field left `None` is one the record does not disclose for that panel and
/// is not asserted here, and `absent` names the query members the record shows it without.
struct RecordedPanel {
    label: &'static str,
    /// The resource id of the entry publishing it.
    entry: &'static str,
    id: &'static str,
    title: Option<&'static str>,
    description: Option<&'static str>,
    width: Option<i64>,
    /// The `QueryParameters` union member the panel carries.
    query_member: &'static str,
    metrics: Option<&'static [&'static str]>,
    granularity: Option<&'static str>,
    /// The `Dimension`s the query groups by, empty for an ungrouped query.
    group_by: Option<&'static [&'static str]>,
    /// The relative bounds of the query's time range.
    range: Option<(&'static str, &'static str)>,
    /// The one `Dimension` the query is narrowed to, and its values.
    filter: Option<(&'static str, &'static [&'static str])>,
    absent: &'static [&'static str],
    /// `Some((series, visual type))` for a graph panel, `None` for a table panel; the visual
    /// type is `None` where the record discloses the series alone.
    graph: Option<(&'static str, Option<&'static str>)>,
}

/// The panels of the published catalog whose configuration the wire record spells out, across
/// every entry that has one: the forecast, budget, cost-efficiency, purchase-type, by-service,
/// by-region, table and unfiltered graph panels of the overview entry, the cost-per-service and
/// committed-vs-flexible panels of the compute and database entries, the compute
/// cost-by-instance-type, usage, by-platform and on-demand panels, the EC2 cost,
/// reservation-coverage and reservation-utilization panels (each commitment panel read on
/// BOTH entries that publish it), the RDS cost and reservation-coverage panels, the database
/// instance-cost, by-Region and engine-cost panels, the RDS and ElastiCache reservation
/// panels of the database entry, the compute and database Savings Plans utilization panels,
/// the total-cost, on-demand, utilization and coverage panels of the Savings Plans entry, the
/// Savings-Plans-coverage panels of the compute and database entries, the Redshift cost and
/// reservation-coverage panels of the reservation entry beside its reserved-cost panel, and
/// the SageMaker and EC2-Instance commitment panels of the Savings Plans entry.
const RECORDED_PANELS: [RecordedPanel; 46] = [
    RecordedPanel {
        label: "the overview forecast panel",
        entry: "4dc5619130f2463687fc45e003e4b930",
        id: "a18b58807f3934dbcfebd21ad359afaa",
        title: Some("Total Current And Forecasted Cost"),
        description: Some("Historical monthly unblended cost with forecasted cost."),
        width: Some(2),
        query_member: "costAndUsage",
        metrics: Some(&["UnblendedCost"]),
        granularity: Some("MONTHLY"),
        group_by: Some(&[]),
        // The only recorded range that runs PAST the current month, into the forecast.
        range: Some(("-P12M", "P4M")),
        filter: None,
        absent: &["filter"],
        graph: Some(("UnblendedCost", Some("BAR"))),
    },
    RecordedPanel {
        label: "the overview purchase-type panel",
        entry: "4dc5619130f2463687fc45e003e4b930",
        id: "48381c58fdf60999c778deb93fc9284a",
        title: Some("Committed vs Flexible Spend"),
        description: Some("Total monthly amortized cost split by purchase type."),
        width: None,
        query_member: "costAndUsage",
        metrics: Some(&["AmortizedCost"]),
        granularity: Some("MONTHLY"),
        group_by: Some(&["PURCHASE_TYPE"]),
        range: Some(("-P12M", "P0M")),
        filter: None,
        absent: &["filter"],
        graph: Some(("AmortizedCost", Some("STACK"))),
    },
    RecordedPanel {
        label: "the overview by-service panel",
        entry: "4dc5619130f2463687fc45e003e4b930",
        id: "2a7e51a22e1c00af3843c5cccb82b046",
        title: Some("Cost By Top Spending Services"),
        description: Some("Top services driving your total monthly unblended cost."),
        width: None,
        query_member: "costAndUsage",
        metrics: Some(&["UnblendedCost"]),
        granularity: Some("MONTHLY"),
        group_by: Some(&["SERVICE"]),
        range: Some(("-P12M", "P0M")),
        filter: None,
        absent: &["filter"],
        graph: Some(("UnblendedCost", Some("STACK"))),
    },
    RecordedPanel {
        // The one panel of the catalog whose query is the budgets themselves rather than a
        // cost-and-usage query, and the record shows it with no member but `filter`.
        label: "the overview budget panel",
        entry: "4dc5619130f2463687fc45e003e4b930",
        id: "d771f500c22cacaa952f1bba40260445",
        title: Some("Budget Health"),
        description: Some(
            "Visualizes your custom AWS Budgets, showing actual spend against budget limits \
             and forecasted spend.",
        ),
        width: Some(4),
        query_member: "budget",
        metrics: None,
        granularity: None,
        group_by: None,
        range: None,
        filter: None,
        absent: &["filter", "timeRange", "granularity", "metrics", "groupBy"],
        graph: None,
    },
    RecordedPanel {
        label: "the overview cost-efficiency panel",
        entry: "4dc5619130f2463687fc45e003e4b930",
        id: "a15901be3f2d2c9f07f2c90938ca73d3",
        title: Some("Overall Cost Efficiency"),
        description: Some("Monthly cost efficiency score trend across your usage."),
        width: None,
        query_member: "costEfficiency",
        metrics: None,
        granularity: Some("MONTHLY"),
        group_by: Some(&[]),
        range: Some(("-P3M", "P0M")),
        filter: None,
        absent: &["metrics", "filter"],
        graph: Some(("EfficiencyScore", Some("LINE"))),
    },
    RecordedPanel {
        label: "the overview operation table",
        entry: "4dc5619130f2463687fc45e003e4b930",
        id: "a7a5c864d98bfa0bcb1359bd4e3529f3",
        title: Some("Cost By API Operation"),
        description: Some("Total monthly unblended cost breakdown by API operation."),
        width: Some(2),
        query_member: "costAndUsage",
        metrics: Some(&["UnblendedCost"]),
        granularity: Some("MONTHLY"),
        // The grouping is the one member of this panel the record does not disclose.
        group_by: None,
        range: Some(("-P12M", "P0M")),
        filter: None,
        absent: &["filter"],
        graph: None,
    },
    RecordedPanel {
        label: "the overview service table",
        entry: "4dc5619130f2463687fc45e003e4b930",
        id: "a80cc87050b1e60b97c65e38be2876ae",
        title: Some("Cost By Service Breakdown"),
        description: Some("Tabular breakdown of monthly unblended costs by service."),
        // The second panel the overview publishes across twice the narrow span.
        width: Some(4),
        query_member: "costAndUsage",
        metrics: Some(&["UnblendedCost"]),
        granularity: Some("MONTHLY"),
        group_by: Some(&["SERVICE"]),
        range: Some(("-P12M", "P0M")),
        filter: None,
        absent: &["filter"],
        graph: None,
    },
    RecordedPanel {
        // The record shows these two drawn as a graph of UNBLENDED cost over a cost-and-usage
        // query the whole bill feeds — neither carries a filter.
        label: "the overview by-charge-type graph panel",
        entry: "4dc5619130f2463687fc45e003e4b930",
        id: "b8fe9c2e86f1737da142b62be6e865a8",
        title: None,
        description: Some("Total monthly unblended cost composition by charge type."),
        width: Some(2),
        query_member: "costAndUsage",
        metrics: None,
        granularity: Some("MONTHLY"),
        group_by: None,
        range: None,
        filter: None,
        absent: &["filter"],
        graph: Some(("UnblendedCost", None)),
    },
    RecordedPanel {
        label: "the overview by-account graph panel",
        entry: "4dc5619130f2463687fc45e003e4b930",
        id: "ce2a10fcd1ab3961dc32b6a3c595166c",
        title: None,
        description: Some(
            "Total monthly unblended cost distribution across linked accounts in your \
             organization.",
        ),
        width: Some(2),
        query_member: "costAndUsage",
        metrics: Some(&["UnblendedCost"]),
        granularity: Some("MONTHLY"),
        group_by: Some(&["LINKED_ACCOUNT"]),
        range: None,
        filter: None,
        absent: &["filter"],
        graph: Some(("UnblendedCost", Some("STACK"))),
    },
    RecordedPanel {
        // The overview panel that reads the total bill Region by Region: the record states
        // its published description.
        label: "the overview by-region panel",
        entry: "4dc5619130f2463687fc45e003e4b930",
        id: "35d71261755663fa7f5aa289556472ef",
        title: None,
        description: Some(
            "Geographic distribution of your total monthly unblended cost across AWS \
             regions.",
        ),
        width: None,
        query_member: "costAndUsage",
        metrics: Some(&["UnblendedCost"]),
        granularity: Some("MONTHLY"),
        group_by: Some(&["REGION"]),
        range: Some(("-P12M", "P0M")),
        filter: None,
        absent: &["filter"],
        graph: Some(("UnblendedCost", None)),
    },
    RecordedPanel {
        label: "the compute cost-per-service panel",
        entry: "b0e4f3ab71454cf48a7d148287222f9d",
        id: "5b409f68aa9093525bfe5195b04cb975",
        title: Some("Cost Per Compute Service"),
        description: Some("Monthly unblended cost across your top spending compute services."),
        width: Some(2),
        query_member: "costAndUsage",
        metrics: Some(&["UnblendedCost"]),
        granularity: Some("MONTHLY"),
        group_by: Some(&["SERVICE"]),
        range: Some(("-P12M", "P0M")),
        filter: Some(("SERVICE", &COMPUTE_SERVICES)),
        absent: &[],
        graph: Some(("UnblendedCost", Some("STACK"))),
    },
    RecordedPanel {
        label: "the compute committed-vs-flexible panel",
        entry: "b0e4f3ab71454cf48a7d148287222f9d",
        id: "548b95216f045ec2f5da23067f8e3768",
        title: Some("Committed vs Flexible Compute Spend"),
        description: Some("Monthly amortized compute cost split by purchase type."),
        width: None,
        query_member: "costAndUsage",
        metrics: Some(&["AmortizedCost"]),
        granularity: Some("MONTHLY"),
        group_by: Some(&["PURCHASE_TYPE"]),
        range: Some(("-P12M", "P0M")),
        filter: Some(("SERVICE", &COMPUTE_SERVICES)),
        absent: &[],
        graph: Some(("AmortizedCost", Some("STACK"))),
    },
    RecordedPanel {
        label: "the EC2 reservation-coverage panel on the compute entry",
        entry: "b0e4f3ab71454cf48a7d148287222f9d",
        id: "c5465ef3f521aa1c1be28b07625cff5d",
        title: None,
        description: Some("Shows percentage of eligible EC2 usage covered by Reserved Instances."),
        width: Some(4),
        query_member: "reservationCoverage",
        metrics: Some(&["Cost", "Hour"]),
        granularity: Some("MONTHLY"),
        group_by: Some(&[]),
        range: Some(("-P12M", "P0M")),
        filter: Some(("SERVICE", &EC2_COMPUTE_SERVICE)),
        absent: &[],
        graph: None,
    },
    RecordedPanel {
        label: "the EC2 reservation-coverage panel on the reservation entry",
        entry: "a8f4e2b1c3d6490ea1b7f5c8d2e94a03",
        id: "c5465ef3f521aa1c1be28b07625cff5d",
        title: None,
        description: Some("Shows percentage of eligible EC2 usage covered by Reserved Instances."),
        width: Some(4),
        query_member: "reservationCoverage",
        metrics: Some(&["Cost", "Hour"]),
        granularity: Some("MONTHLY"),
        group_by: Some(&[]),
        range: Some(("-P12M", "P0M")),
        filter: Some(("SERVICE", &EC2_COMPUTE_SERVICE)),
        absent: &[],
        graph: None,
    },
    RecordedPanel {
        label: "the database cost-per-service panel",
        entry: "d2effbcc2dfd44eeb8ebec3f6e83382a",
        id: "9cfcef554e56b7042da915140598b563",
        title: Some("Database Cost Per Service"),
        description: Some("Monthly unblended cost across top spending database services."),
        width: Some(2),
        query_member: "costAndUsage",
        metrics: Some(&["UnblendedCost"]),
        granularity: Some("MONTHLY"),
        group_by: Some(&["SERVICE"]),
        range: Some(("-P12M", "P0M")),
        filter: Some(("SERVICE", &DATABASE_SERVICES)),
        absent: &[],
        graph: Some(("UnblendedCost", Some("STACK"))),
    },
    RecordedPanel {
        label: "the database committed-vs-flexible panel",
        entry: "d2effbcc2dfd44eeb8ebec3f6e83382a",
        id: "01216d7f7d6e870db27b792d5d0345a8",
        title: Some("Committed vs Flexible Database Spend"),
        description: Some("Monthly amortized database cost split by purchase option."),
        width: None,
        query_member: "costAndUsage",
        metrics: Some(&["AmortizedCost"]),
        granularity: Some("MONTHLY"),
        group_by: Some(&["PURCHASE_TYPE"]),
        range: Some(("-P12M", "P0M")),
        filter: Some(("SERVICE", &DATABASE_SERVICES)),
        absent: &[],
        graph: Some(("AmortizedCost", Some("STACK"))),
    },
    RecordedPanel {
        label: "the EC2 cost-by-instance-type panel",
        entry: "a8f4e2b1c3d6490ea1b7f5c8d2e94a03",
        id: "77e82a3edc9e977a00c56ba2e80842af",
        title: Some("EC2 Cost By Instance Type"),
        description: Some("Monthly unblended EC2 cost by instance type."),
        // The recorded panel published across twice the narrow span.
        width: Some(4),
        query_member: "costAndUsage",
        metrics: Some(&["UnblendedCost"]),
        granularity: Some("MONTHLY"),
        group_by: Some(&["INSTANCE_TYPE"]),
        range: Some(("-P12M", "P0M")),
        filter: Some(("SERVICE", &EC2_SERVICES)),
        absent: &[],
        graph: Some(("UnblendedCost", Some("BAR"))),
    },
    RecordedPanel {
        label: "the Savings Plans total-cost panel",
        entry: "7b3c91d4e5f2a0186c4d8e9f1a2b3c4d",
        id: "340ae1c358c30fe9d9971a29113bff00",
        title: Some("Total Cost"),
        description: Some("Total monthly unblended cost across all services."),
        width: Some(2),
        query_member: "costAndUsage",
        metrics: Some(&["UnblendedCost"]),
        granularity: Some("MONTHLY"),
        group_by: Some(&[]),
        range: Some(("-P12M", "P0M")),
        filter: None,
        absent: &["filter"],
        graph: Some(("UnblendedCost", Some("LINE"))),
    },
    RecordedPanel {
        label: "the Savings Plans on-demand panel",
        entry: "7b3c91d4e5f2a0186c4d8e9f1a2b3c4d",
        id: "40d727374c54df419fc4b162a03cfbe7",
        title: Some("On Demand Spend By Service"),
        description: Some("Monthly unblended on-demand spend by service."),
        width: Some(2),
        query_member: "costAndUsage",
        metrics: Some(&["UnblendedCost"]),
        granularity: Some("MONTHLY"),
        group_by: Some(&["SERVICE"]),
        range: Some(("-P12M", "P0M")),
        filter: Some(("PURCHASE_TYPE", &ON_DEMAND_PURCHASE_TYPE)),
        absent: &[],
        graph: Some(("UnblendedCost", Some("STACK"))),
    },
    RecordedPanel {
        // Drawn as a BAR graph and NOT as a table, which is what the record shows for it.
        label: "the compute cost-by-instance-type panel",
        entry: "b0e4f3ab71454cf48a7d148287222f9d",
        id: "31d834ccdeedda0007ee07a0c2f5e811",
        title: Some("Compute Cost By Instance Type"),
        description: Some("Monthly unblended compute cost by instance type."),
        width: None,
        query_member: "costAndUsage",
        metrics: Some(&["UnblendedCost"]),
        granularity: Some("MONTHLY"),
        group_by: Some(&["INSTANCE_TYPE"]),
        range: Some(("-P12M", "P0M")),
        filter: Some(("SERVICE", &COMPUTE_SERVICES)),
        absent: &[],
        graph: Some(("UnblendedCost", Some("BAR"))),
    },
    RecordedPanel {
        // The record discloses how this panel is drawn and what it groups by.
        label: "the compute usage panel",
        entry: "b0e4f3ab71454cf48a7d148287222f9d",
        id: "176354389adbb656d157b533fd239069",
        title: Some("EC2 Running Hours"),
        description: Some("Monthly EC2 running hours by usage type."),
        width: None,
        query_member: "costAndUsage",
        metrics: Some(&["UsageQuantity"]),
        granularity: Some("MONTHLY"),
        group_by: Some(&["USAGE_TYPE"]),
        range: Some(("-P12M", "P0M")),
        filter: None,
        absent: &[],
        graph: Some(("UsageQuantity", Some("STACK"))),
    },
    RecordedPanel {
        label: "the EC2 reservation-utilization panel on the compute entry",
        entry: "b0e4f3ab71454cf48a7d148287222f9d",
        id: "083532331e8f5e5e1487aa7ae50c74f7",
        title: None,
        description: Some("Shows whether purchased EC2 Reserved Instances are being fully used."),
        width: Some(4),
        query_member: "reservationUtilization",
        metrics: None,
        granularity: Some("MONTHLY"),
        group_by: Some(&[]),
        range: Some(("-P12M", "P0M")),
        // The record shows this panel narrowed to the ONE EC2 compute charge.
        filter: Some(("SERVICE", &EC2_COMPUTE_SERVICE)),
        absent: &[],
        graph: None,
    },
    RecordedPanel {
        label: "the EC2 reservation-utilization panel on the reservation entry",
        entry: "a8f4e2b1c3d6490ea1b7f5c8d2e94a03",
        id: "083532331e8f5e5e1487aa7ae50c74f7",
        title: None,
        description: Some("Shows whether purchased EC2 Reserved Instances are being fully used."),
        width: Some(4),
        query_member: "reservationUtilization",
        metrics: None,
        granularity: Some("MONTHLY"),
        group_by: Some(&[]),
        range: Some(("-P12M", "P0M")),
        filter: Some(("SERVICE", &EC2_COMPUTE_SERVICE)),
        absent: &[],
        graph: None,
    },
    RecordedPanel {
        // A cost-and-usage panel on the reservation entry, not a coverage one.
        label: "the RDS cost-by-instance-type panel",
        entry: "a8f4e2b1c3d6490ea1b7f5c8d2e94a03",
        id: "c9f6e32918eb4dac492753fcaead75d4",
        title: None,
        description: None,
        width: None,
        query_member: "costAndUsage",
        metrics: Some(&["UnblendedCost"]),
        granularity: Some("MONTHLY"),
        group_by: Some(&["INSTANCE_TYPE"]),
        range: Some(("-P12M", "P0M")),
        filter: Some(("SERVICE", &RDS_SERVICE)),
        absent: &[],
        graph: Some(("UnblendedCost", Some("BAR"))),
    },
    RecordedPanel {
        label: "the database instance-cost panel",
        entry: "d2effbcc2dfd44eeb8ebec3f6e83382a",
        id: "c38bf72d2d4bc27a135ed376bd1fa3a4",
        title: Some("Database Instance Cost"),
        description: Some("Monthly unblended database cost by instance type."),
        width: None,
        query_member: "costAndUsage",
        metrics: Some(&["UnblendedCost"]),
        granularity: Some("MONTHLY"),
        group_by: Some(&["INSTANCE_TYPE"]),
        range: Some(("-P12M", "P0M")),
        filter: Some(("SERVICE", &DATABASE_SERVICES)),
        absent: &[],
        graph: Some(("UnblendedCost", Some("STACK"))),
    },
    RecordedPanel {
        label: "the database cost-by-region panel",
        entry: "d2effbcc2dfd44eeb8ebec3f6e83382a",
        id: "423d943a56564575c875bdd732402fba",
        title: None,
        description: Some("Geographic distribution of monthly unblended database cost."),
        width: None,
        query_member: "costAndUsage",
        metrics: Some(&["UnblendedCost"]),
        granularity: Some("MONTHLY"),
        group_by: Some(&["REGION"]),
        range: Some(("-P12M", "P0M")),
        filter: Some(("SERVICE", &DATABASE_SERVICES)),
        absent: &[],
        graph: Some(("UnblendedCost", Some("BAR"))),
    },
    RecordedPanel {
        label: "the Savings Plans utilization panel",
        entry: "7b3c91d4e5f2a0186c4d8e9f1a2b3c4d",
        id: "fb6d2f8cf6a44118f898249f8b55c962",
        title: Some("Savings Plans Utilization"),
        description: Some("Shows whether purchased Savings Plans are being fully used."),
        width: Some(4),
        query_member: "savingsPlansUtilization",
        metrics: None,
        granularity: Some("MONTHLY"),
        group_by: None,
        range: Some(("-P12M", "P0M")),
        filter: None,
        absent: &["filter"],
        graph: None,
    },
    RecordedPanel {
        // The record shows this one selecting the coverage query and the table display, in
        // place of a graph over a cost-and-usage query, and reporting the coverage share
        // itself: no grouping and no metric — `metrics` and `groupBy` are PRESENT and empty
        // rather than dropped.
        label: "the Savings Plans coverage panel",
        entry: "7b3c91d4e5f2a0186c4d8e9f1a2b3c4d",
        id: "cd071457df17c5708f88c46d16a30bca",
        title: Some("Savings Plans Coverage"),
        description: Some(
            "Shows percentage of eligible on-demand usage covered by Savings Plans.",
        ),
        width: Some(4),
        query_member: "savingsPlansCoverage",
        metrics: Some(&[]),
        granularity: Some("MONTHLY"),
        group_by: Some(&[]),
        range: Some(("-P12M", "P0M")),
        filter: None,
        absent: &["filter"],
        graph: None,
    },
    RecordedPanel {
        // The compute panel that splits the bill by the operating platform a usage record
        // carries: the record states its prose and that grouping.
        label: "the compute by-platform panel",
        entry: "b0e4f3ab71454cf48a7d148287222f9d",
        id: "0241f9abbdbd20e3d93b196f40678f0f",
        title: Some("Cost By Platform"),
        description: Some("Monthly unblended Linux vs Windows cost split."),
        width: None,
        query_member: "costAndUsage",
        metrics: Some(&["UnblendedCost"]),
        granularity: Some("MONTHLY"),
        group_by: Some(&["PLATFORM"]),
        range: Some(("-P12M", "P0M")),
        filter: Some(("SERVICE", &COMPUTE_SERVICES)),
        absent: &[],
        graph: Some(("UnblendedCost", Some("BAR"))),
    },
    RecordedPanel {
        label: "the compute on-demand panel",
        entry: "b0e4f3ab71454cf48a7d148287222f9d",
        id: "da7ad4ebb647e09f893b338b1cf42ad4",
        title: Some("On Demand Spend By Compute Service"),
        description: Some("Monthly unblended on-demand spend for compute services."),
        width: None,
        query_member: "costAndUsage",
        metrics: Some(&["UnblendedCost"]),
        granularity: Some("MONTHLY"),
        group_by: Some(&["SERVICE"]),
        range: Some(("-P12M", "P0M")),
        // Scoped by a compound `and` of the compute family and the on-demand purchase type,
        // which this row's single-dimension `filter` cannot state.
        filter: None,
        absent: &[],
        graph: Some(("UnblendedCost", Some("BAR"))),
    },
    RecordedPanel {
        // The database panel that reads the bill engine by engine, over the WHOLE bill: the
        // engine a charge runs is a dimension of its own, so the panel needs no service
        // filter.
        label: "the database engine-cost panel",
        entry: "d2effbcc2dfd44eeb8ebec3f6e83382a",
        id: "721eb011eeaf1e687e19d7929defc99b",
        title: Some("Database Engine Cost"),
        description: Some("Monthly unblended cost by database engine."),
        width: None,
        query_member: "costAndUsage",
        metrics: Some(&["UnblendedCost"]),
        granularity: Some("MONTHLY"),
        group_by: Some(&["DATABASE_ENGINE"]),
        range: Some(("-P12M", "P0M")),
        filter: None,
        absent: &["filter"],
        graph: None,
    },
    RecordedPanel {
        // The two commitment-utilization panels the record shows narrowed to the KIND of
        // plan they report, by the SAVINGS_PLANS_TYPE dimension, each read on the entry of
        // the spend that plan covers.
        label: "the compute Savings Plans utilization panel",
        entry: "b0e4f3ab71454cf48a7d148287222f9d",
        id: "434a31f03b942d9ce04a675c01c0a6f3",
        title: None,
        description: None,
        width: Some(4),
        query_member: "savingsPlansUtilization",
        metrics: None,
        granularity: Some("MONTHLY"),
        group_by: None,
        range: Some(("-P12M", "P0M")),
        filter: Some(("SAVINGS_PLANS_TYPE", &COMPUTE_SAVINGS_PLANS_TYPE)),
        absent: &["metrics"],
        graph: None,
    },
    RecordedPanel {
        label: "the database Savings Plans utilization panel",
        entry: "d2effbcc2dfd44eeb8ebec3f6e83382a",
        id: "4e40df2d0f9cb3ac7abb5d3688003be8",
        title: None,
        description: None,
        width: Some(4),
        query_member: "savingsPlansUtilization",
        metrics: None,
        granularity: Some("MONTHLY"),
        group_by: None,
        range: Some(("-P12M", "P0M")),
        filter: Some(("SAVINGS_PLANS_TYPE", &DATABASE_SAVINGS_PLANS_TYPE)),
        absent: &["metrics"],
        graph: None,
    },
    RecordedPanel {
        // The record shows this coverage panel's filter holding exactly ONE service value:
        // a reservation is sold for one service's usage.
        label: "the RDS reservation-coverage panel on the database entry",
        entry: "d2effbcc2dfd44eeb8ebec3f6e83382a",
        id: "51f0badeb0ddc3d0e5a76fdc7baa53b8",
        title: Some("RDS Reservation Coverage"),
        description: Some("Shows percentage of eligible RDS usage covered by Reserved Instances."),
        width: Some(4),
        query_member: "reservationCoverage",
        metrics: None,
        granularity: Some("MONTHLY"),
        group_by: Some(&[]),
        range: Some(("-P12M", "P0M")),
        filter: Some(("SERVICE", &RDS_SERVICE)),
        absent: &[],
        graph: None,
    },
    RecordedPanel {
        // The second reservable database charge the catalog publishes a coverage panel and a
        // utilization panel for, each narrowed to that one charge.
        label: "the ElastiCache reservation-coverage panel on the database entry",
        entry: "d2effbcc2dfd44eeb8ebec3f6e83382a",
        id: "fb17570c6dda591b0e782b79fbb56440",
        title: Some("ElastiCache Reservation Coverage"),
        description: Some(
            "Shows percentage of eligible ElastiCache usage covered by Reserved Instances.",
        ),
        width: Some(4),
        query_member: "reservationCoverage",
        metrics: None,
        granularity: Some("MONTHLY"),
        group_by: Some(&[]),
        range: Some(("-P12M", "P0M")),
        filter: Some(("SERVICE", &ELASTICACHE_SERVICE)),
        absent: &[],
        graph: None,
    },
    RecordedPanel {
        label: "the ElastiCache reservation-utilization panel",
        entry: "d2effbcc2dfd44eeb8ebec3f6e83382a",
        id: "559f2986324410639d4c80f5beb3cd0b",
        title: Some("ElastiCache Reservation Utilization"),
        description: Some(
            "Shows whether purchased ElastiCache Reserved Instances are being fully used.",
        ),
        width: Some(4),
        query_member: "reservationUtilization",
        metrics: None,
        granularity: Some("MONTHLY"),
        group_by: Some(&[]),
        range: Some(("-P12M", "P0M")),
        filter: Some(("SERVICE", &ELASTICACHE_SERVICE)),
        absent: &["metrics"],
        graph: None,
    },
    RecordedPanel {
        // The record discloses how this panel of the reservation entry is drawn: a BAR graph
        // of unblended cost, like the entry's other recorded cost panels.
        label: "the reservation entry's EC2 by-region panel",
        entry: "a8f4e2b1c3d6490ea1b7f5c8d2e94a03",
        id: "539c389259acdcf07bec62ac4161446e",
        title: None,
        description: None,
        width: Some(4),
        query_member: "costAndUsage",
        metrics: Some(&["UnblendedCost"]),
        granularity: Some("MONTHLY"),
        group_by: None,
        range: Some(("-P12M", "P0M")),
        filter: None,
        absent: &[],
        graph: Some(("UnblendedCost", Some("BAR"))),
    },
    RecordedPanel {
        // The coverage panel of the compute entry: the record states its published title, the
        // `savingsPlansCoverage` query it runs with an EMPTY metrics list, and the compute
        // services a Savings Plan can cover, in the published order.
        label: "the compute Savings Plans coverage panel",
        entry: "b0e4f3ab71454cf48a7d148287222f9d",
        id: "16d66087316cf44454a2efdc86c0e2cf",
        title: Some("Compute Savings Plans Coverage"),
        description: None,
        width: Some(4),
        query_member: "savingsPlansCoverage",
        metrics: Some(&[]),
        granularity: Some("MONTHLY"),
        group_by: Some(&[]),
        range: Some(("-P12M", "P0M")),
        filter: Some(("SERVICE", &SAVINGS_PLANS_COMPUTE_SERVICES)),
        absent: &[],
        graph: None,
    },
    RecordedPanel {
        // The same reading on the database entry, narrowed to the database services a
        // Savings Plan can cover rather than to every database service the entry reports.
        label: "the database Savings Plans coverage panel",
        entry: "d2effbcc2dfd44eeb8ebec3f6e83382a",
        id: "0d5ddc308ef25720bd8562bf4bba82b6",
        title: Some("Database Savings Plans Coverage"),
        description: None,
        width: Some(4),
        query_member: "savingsPlansCoverage",
        metrics: Some(&[]),
        granularity: Some("MONTHLY"),
        group_by: Some(&[]),
        range: Some(("-P12M", "P0M")),
        filter: Some(("SERVICE", &SAVINGS_PLANS_DATABASE_SERVICES)),
        absent: &[],
        graph: None,
    },
    RecordedPanel {
        // The data-warehouse cost panel of the reservation entry, published under the id
        // below: the record states its title, description, grouping and the one `SERVICE`
        // value it is narrowed to.
        label: "the Redshift cost-by-instance-type panel",
        entry: "a8f4e2b1c3d6490ea1b7f5c8d2e94a03",
        id: "e5c0db177b28e60f14ff86415df385fb",
        title: Some("Redshift Cost By Instance Type"),
        description: Some("Monthly unblended Redshift cost by instance type."),
        width: Some(4),
        query_member: "costAndUsage",
        metrics: Some(&["UnblendedCost"]),
        granularity: Some("MONTHLY"),
        group_by: Some(&["INSTANCE_TYPE"]),
        range: Some(("-P12M", "P0M")),
        filter: Some(("SERVICE", &REDSHIFT_SERVICE)),
        absent: &[],
        graph: Some(("UnblendedCost", Some("BAR"))),
    },
    RecordedPanel {
        // The data-warehouse coverage panel of the same entry: a reservation is sold for one
        // charge, so this one is narrowed to that charge alone.
        label: "the Redshift reservation-coverage panel",
        entry: "a8f4e2b1c3d6490ea1b7f5c8d2e94a03",
        id: "e405c05549af8c0591a81d7d63f10c24",
        title: Some("Redshift Reservation Coverage"),
        description: Some(
            "Shows percentage of eligible Redshift usage covered by Reserved Instances.",
        ),
        width: Some(4),
        query_member: "reservationCoverage",
        metrics: None,
        granularity: Some("MONTHLY"),
        group_by: Some(&[]),
        range: Some(("-P12M", "P0M")),
        filter: Some(("SERVICE", &REDSHIFT_SERVICE)),
        absent: &[],
        graph: None,
    },
    RecordedPanel {
        // The panel reporting what the reservations themselves cost: the record discloses
        // that it is drawn as a BAR graph of unblended cost and that it states its scope as a
        // `SERVICE` filter, so the values it names are not asserted here.
        label: "the reservation entry's reserved-cost panel",
        entry: "a8f4e2b1c3d6490ea1b7f5c8d2e94a03",
        id: "c1cf6a66575e56af84757e176f34bf0e",
        title: None,
        description: None,
        width: Some(4),
        query_member: "costAndUsage",
        metrics: Some(&["UnblendedCost"]),
        granularity: Some("MONTHLY"),
        group_by: None,
        range: Some(("-P12M", "P0M")),
        filter: None,
        absent: &[],
        graph: Some(("UnblendedCost", Some("BAR"))),
    },
    RecordedPanel {
        // The SageMaker commitment panels of the Savings Plans entry, each under the id the
        // catalog publishes it as: a utilization panel is narrowed to the KIND of plan it
        // reports, and the coverage panel beside it to the usage that plan applies to.
        label: "the SageMaker Savings Plans utilization panel",
        entry: "7b3c91d4e5f2a0186c4d8e9f1a2b3c4d",
        id: "3c990530b4b45ba456c93ccf6c0258aa",
        title: Some("SageMaker Savings Plans Utilization"),
        description: Some(
            "Shows whether purchased SageMaker Savings Plans are being fully used.",
        ),
        width: Some(4),
        query_member: "savingsPlansUtilization",
        metrics: None,
        granularity: Some("MONTHLY"),
        group_by: None,
        range: Some(("-P12M", "P0M")),
        filter: Some(("SAVINGS_PLANS_TYPE", &SAGEMAKER_SAVINGS_PLANS_TYPE)),
        absent: &["metrics"],
        graph: None,
    },
    RecordedPanel {
        label: "the EC2-Instance Savings Plans utilization panel",
        entry: "7b3c91d4e5f2a0186c4d8e9f1a2b3c4d",
        id: "394418214c2967dbb8adc2e0974ea42a",
        title: Some("EC2 Instance Savings Plans Utilization"),
        description: None,
        width: Some(4),
        query_member: "savingsPlansUtilization",
        metrics: None,
        granularity: Some("MONTHLY"),
        group_by: None,
        range: Some(("-P12M", "P0M")),
        filter: Some(("SAVINGS_PLANS_TYPE", &EC2_INSTANCE_SAVINGS_PLANS_TYPE)),
        absent: &["metrics"],
        graph: None,
    },
    RecordedPanel {
        label: "the SageMaker Savings Plans coverage panel",
        entry: "7b3c91d4e5f2a0186c4d8e9f1a2b3c4d",
        id: "0e672c5eb0cd76722126002798c54ba7",
        title: Some("SageMaker Savings Plans Coverage"),
        description: Some(
            "Shows percentage of eligible SageMaker on-demand usage covered by Savings Plans.",
        ),
        width: Some(4),
        query_member: "savingsPlansCoverage",
        metrics: Some(&[]),
        granularity: Some("MONTHLY"),
        group_by: Some(&[]),
        range: Some(("-P12M", "P0M")),
        filter: Some(("SERVICE", &SAGEMAKER_SERVICE)),
        absent: &[],
        graph: None,
    },
    RecordedPanel {
        // The EC2 coverage panel is published under the other id of that pair, narrowed to
        // the EC2 compute charge.
        label: "the EC2 Savings Plans coverage panel",
        entry: "7b3c91d4e5f2a0186c4d8e9f1a2b3c4d",
        id: "e856e20f051f124e39b20bd7982f5c83",
        title: Some("EC2 Savings Plans Coverage"),
        description: None,
        width: Some(4),
        query_member: "savingsPlansCoverage",
        metrics: Some(&[]),
        granularity: Some("MONTHLY"),
        group_by: Some(&[]),
        range: Some(("-P12M", "P0M")),
        filter: Some(("SERVICE", &EC2_COMPUTE_SERVICE)),
        absent: &[],
        graph: None,
    },
];

/// Every panel whose configuration the record spells out carries exactly that configuration:
/// its published prose and layout, the `QueryParameters` member it runs (and NO other member
/// of the union), that query's metrics, granularity, grouping, range and filter, and whether
/// it is drawn as a graph of one series or as a table.
#[tokio::test]
async fn every_recorded_panel_carries_its_published_configuration() {
    let router = router();

    for case in RECORDED_PANELS {
        let label = case.label;
        let widgets = widgets_of(&router, case.entry).await;
        let panel = widgets
            .iter()
            .find(|widget| widget["id"].as_str() == Some(case.id))
            .unwrap_or_else(|| {
                panic!("case {label}: expected the published panel {}, got none", case.id)
            })
            .clone();

        if let Some(title) = case.title {
            assert_eq!(
                panel["title"].as_str(),
                Some(title),
                "case {label}: expected the published title, got {panel}"
            );
        }
        if let Some(description) = case.description {
            assert_eq!(
                panel["description"].as_str(),
                Some(description),
                "case {label}: expected the published description, got {panel}"
            );
        }
        if let Some(width) = case.width {
            assert_eq!(
                panel["width"].as_i64(),
                Some(width),
                "case {label}: expected the published width {width}, got {panel}"
            );
        }
        assert_eq!(
            panel["height"].as_i64(),
            Some(RECORDED_HEIGHT),
            "case {label}: expected the published height {RECORDED_HEIGHT}, got {panel}"
        );
        assert_eq!(
            panel["horizontalOffset"].as_i64(),
            Some(RECORDED_HORIZONTAL_OFFSET),
            "case {label}: expected the published offset {RECORDED_HORIZONTAL_OFFSET}, got \
             {panel}"
        );

        let configs = panel["configs"]
            .as_array()
            .unwrap_or_else(|| panic!("case {label}: configs is @required: {panel}"));
        assert_eq!(
            configs.len(),
            1,
            "case {label}: expected the one published configuration, got {panel}"
        );
        let config = &configs[0];

        // The union carries exactly the member the record shows.
        let parameters = &config["queryParameters"];
        assert!(
            parameters[case.query_member].is_object(),
            "case {label}: expected a {} query, got {config}",
            case.query_member
        );
        for member in QUERY_MEMBERS {
            if member == case.query_member {
                continue;
            }
            assert!(
                parameters[member].is_null(),
                "case {label}: a queryParameters union carries one member, but {member} is \
                 set too: {config}"
            );
        }
        let query = &parameters[case.query_member];

        if let Some(metrics) = case.metrics {
            assert_eq!(
                query["metrics"],
                json!(metrics),
                "case {label}: expected the published metrics {metrics:?}, got {config}"
            );
        }
        if let Some(granularity) = case.granularity {
            assert_eq!(
                query["granularity"].as_str(),
                Some(granularity),
                "case {label}: expected a {granularity} query, got {config}"
            );
        }
        if let Some(group_by) = case.group_by {
            let expected: Vec<Value> = group_by
                .iter()
                .map(|key| json!({"key": key, "type": "DIMENSION"}))
                .collect();
            assert_eq!(
                query["groupBy"],
                json!(expected),
                "case {label}: expected the published grouping {group_by:?}, got {config}"
            );
        }
        if let Some((start, end)) = case.range {
            assert_eq!(
                query["timeRange"],
                json!({
                    "startTime": {"type": "RELATIVE", "value": start},
                    "endTime": {"type": "RELATIVE", "value": end}
                }),
                "case {label}: expected the {start}..{end} relative range, got {config}"
            );
        }
        if let Some((dimension, values)) = case.filter {
            assert_eq!(
                query["filter"]["dimensions"]["key"].as_str(),
                Some(dimension),
                "case {label}: expected a {dimension} filter, got {config}"
            );
            assert_eq!(
                query["filter"]["dimensions"]["values"],
                json!(values),
                "case {label}: expected the published filter values {values:?}, got {config}"
            );
        }
        for member in case.absent {
            assert!(
                query[*member].is_null(),
                "case {label}: the published panel carries no {member}, got {config}"
            );
        }

        match case.graph {
            Some((series, visual_type)) => {
                assert!(
                    config["displayConfig"]["graph"][series].is_object(),
                    "case {label}: expected a graph of {series}, got {config}"
                );
                if let Some(visual_type) = visual_type {
                    assert_eq!(
                        config["displayConfig"]["graph"][series]["visualType"].as_str(),
                        Some(visual_type),
                        "case {label}: expected a {visual_type} graph, got {config}"
                    );
                }
                assert!(
                    config["displayConfig"]["table"].is_null(),
                    "case {label}: a graph panel is not drawn as a table too, got {config}"
                );
            }
            None => {
                assert!(
                    config["displayConfig"]["table"].is_object(),
                    "case {label}: expected a table display, got {config}"
                );
                assert!(
                    config["displayConfig"]["graph"].is_null(),
                    "case {label}: a table panel is not drawn as a graph too, got {config}"
                );
            }
        }
    }
}

/// EVERY panel of EVERY published entry — not only the ones whose configuration the record
/// spells out — carries text the model admits and exactly one member of each union it
/// carries: one `QueryParameters` member, so a client deserialising a panel's query reads the
/// query the panel runs, and one `DisplayConfig` member, so it is drawn either as a graph or
/// as a table and never as both.
///
/// The text is judged by the crate's own grammar for the member
/// (`state::ConstrainedText::WidgetTitle` / `Description`, which compiles the modelled
/// `@pattern` the service publishes) beside the modelled `@length`, so this check cannot
/// drift from the expression a refusal quotes.
#[tokio::test]
async fn every_published_panel_carries_modelled_text_and_one_member_per_union() {
    let router = router();

    let mut panels = 0_usize;
    for (resource_id, _) in PUBLISHED_WIDGET_IDS {
        for panel in widgets_of(&router, resource_id).await {
            let id = panel["id"].as_str().unwrap_or("<none>");
            let case = format!("entry {resource_id} panel {id}");
            panels += 1;

            let title = panel["title"].as_str().unwrap_or("");
            assert!(
                (2..=50).contains(&title.chars().count())
                    && ConstrainedText::WidgetTitle.admits(title),
                "case {case}: expected a title inside WidgetTitle's 2..50 length and matching \
                 {}, got {title:?}",
                ConstrainedText::WidgetTitle.pattern()
            );
            let description = panel["description"].as_str().unwrap_or("");
            assert!(
                (1..=200).contains(&description.chars().count())
                    && ConstrainedText::Description.admits(description),
                "case {case}: expected a description inside Description's 1..200 length and \
                 matching {}, got {description:?}",
                ConstrainedText::Description.pattern()
            );

            let configs = panel["configs"]
                .as_array()
                .unwrap_or_else(|| panic!("case {case}: configs is @required: {panel}"));
            for config in configs {
                let parameters = &config["queryParameters"];
                let members: Vec<&str> = QUERY_MEMBERS
                    .into_iter()
                    .filter(|member| !parameters[member].is_null())
                    .collect();
                assert_eq!(
                    members.len(),
                    1,
                    "case {case}: a queryParameters union carries exactly one member, got \
                     {members:?} in {config}"
                );
                let display = &config["displayConfig"];
                let drawn: Vec<&str> = ["graph", "table"]
                    .into_iter()
                    .filter(|member| !display[member].is_null())
                    .collect();
                assert_eq!(
                    drawn.len(),
                    1,
                    "case {case}: a displayConfig union carries exactly one member, got \
                     {drawn:?} in {config}"
                );
            }
        }
    }
    // The catalog's whole panel population: ten overview panels, thirteen compute, eleven
    // database, thirteen reservation and eleven Savings Plans ones.
    let published: usize = PUBLISHED_WIDGET_IDS
        .iter()
        .map(|(_, ids)| ids.len())
        .sum();
    assert_eq!(
        panels, published,
        "case the whole catalog: expected one panel per published id ({published}), got {panels}"
    );
}

/// Every kind of Savings Plan the catalog publishes a utilization panel for, as the
/// `SAVINGS_PLANS_TYPE` dimension files it: the compute and database kinds the record spells
/// out, and the EC2-instance and SageMaker kinds the Savings Plans entry publishes beside
/// them. `SAVINGS_PLANS_TYPE` is one of `Dimension`'s own values
/// (`smithy_query(query="shape",shape="Dimension")`); which plan kinds exist is not modelled.
const PUBLISHED_SAVINGS_PLANS_TYPES: [&str; 4] = [
    "ComputeSavingsPlans",
    "EC2InstanceSavingsPlans",
    "SageMakerSavingsPlans",
    "DatabaseSavingsPlans",
];

/// Every panel of every published entry, as `(entry resource id, panel)` — the whole catalog
/// read back over the wire, for the checks that hold of EVERY panel of a kind rather than of
/// one recorded panel.
async fn every_published_panel(router: &MultiServiceRouter) -> Vec<(&'static str, Value)> {
    let mut panels = Vec::new();
    for (resource_id, _) in PUBLISHED_WIDGET_IDS {
        for panel in widgets_of(router, resource_id).await {
            panels.push((resource_id, panel));
        }
    }
    panels
}

/// The one configuration of `panel`, and the label a failure names it by.
fn configs_of(entry: &str, panel: &Value) -> (String, Vec<Value>) {
    let id = panel["id"].as_str().unwrap_or("<none>");
    let case = format!("entry {entry} panel {id}");
    let configs = panel["configs"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case}: configs is @required: {panel}"))
        .clone();
    (case, configs)
}

/// The values of a query's one-dimension filter, or `None` where it carries no filter.
fn filter_values(query: &Value) -> Option<(String, Vec<String>)> {
    let dimensions = &query["filter"]["dimensions"];
    if dimensions.is_null() {
        return None;
    }
    let key = dimensions["key"].as_str().unwrap_or("<none>").to_string();
    let values = dimensions["values"]
        .as_array()
        .map(|values| {
            values
                .iter()
                .map(|value| value.as_str().unwrap_or("<none>").to_string())
                .collect()
        })
        .unwrap_or_default();
    Some((key, values))
}

/// A coverage panel reports the SHARE of the eligible usage a commitment covers, which is the
/// one reading its query answers: every `savingsPlansCoverage` panel of the catalog — not
/// only the recorded one — reports no metric and no grouping, whichever entry publishes it and
/// whatever usage it is narrowed to. Both members are PRESENT and EMPTY rather than absent, as
/// the recorded coverage panels read back: a consumer of `metrics` reads an empty list, not
/// the null a dropped key would give it.
#[tokio::test]
async fn every_savings_plans_coverage_panel_reports_the_covered_share_itself() {
    let router = router();

    let mut coverage_panels = 0_usize;
    for (entry, panel) in every_published_panel(&router).await {
        let (case, configs) = configs_of(entry, &panel);
        for config in configs {
            let query = &config["queryParameters"]["savingsPlansCoverage"];
            if query.is_null() {
                continue;
            }
            coverage_panels += 1;
            assert_eq!(
                query["metrics"],
                json!([]),
                "case {case}: a coverage panel reports the covered share itself, so it \
                 carries the empty metrics list rather than a metric or no member at all, got \
                 {}",
                query["metrics"]
            );
            let grouping = query["groupBy"].as_array().cloned().unwrap_or_default();
            assert!(
                grouping.is_empty(),
                "case {case}: a coverage panel carries no grouping, got {grouping:?}"
            );
        }
    }
    // The compute, database and Savings Plans entries each publish at least one, so the walk
    // above spans more than the one panel the record spells out.
    assert!(
        coverage_panels >= 5,
        "case the whole catalog: expected the published coverage panels, got {coverage_panels}"
    );
}

/// A commitment panel is scoped to the COMMITMENT it reports, not to the service family of
/// the dashboard publishing it: a `savingsPlansUtilization` panel is narrowed by the
/// `SAVINGS_PLANS_TYPE` dimension to the one kind of plan it reports (or carries no filter at
/// all, for the panel that reports every plan the account holds), and a reservation panel is
/// narrowed by `SERVICE` to the single charge its reservations are sold for.
#[tokio::test]
async fn every_commitment_panel_is_scoped_to_the_commitment_it_reports() {
    let router = router();

    let mut plan_panels = 0_usize;
    let mut unfiltered_plan_panels = 0_usize;
    let mut reservation_panels = 0_usize;
    for (entry, panel) in every_published_panel(&router).await {
        let (case, configs) = configs_of(entry, &panel);
        for config in configs {
            let parameters = &config["queryParameters"];

            let plans = &parameters["savingsPlansUtilization"];
            if !plans.is_null() {
                plan_panels += 1;
                // The account-wide panel reports every plan, so it is narrowed to none.
                match filter_values(plans) {
                    None => unfiltered_plan_panels += 1,
                    Some((key, values)) => {
                        assert_eq!(
                            key, "SAVINGS_PLANS_TYPE",
                            "case {case}: a utilization panel is narrowed to a kind of plan, \
                             got a {key} filter"
                        );
                        assert_eq!(
                            values.len(),
                            1,
                            "case {case}: a utilization panel reports ONE kind of plan, got \
                             {values:?}"
                        );
                        assert!(
                            PUBLISHED_SAVINGS_PLANS_TYPES.contains(&values[0].as_str()),
                            "case {case}: expected one of the published plan kinds \
                             {PUBLISHED_SAVINGS_PLANS_TYPES:?}, got {:?}",
                            values[0]
                        );
                    }
                }
            }

            for member in ["reservationCoverage", "reservationUtilization"] {
                let reservations = &parameters[member];
                if reservations.is_null() {
                    continue;
                }
                reservation_panels += 1;
                let (key, values) = filter_values(reservations).unwrap_or_else(|| {
                    panic!(
                        "case {case}: a {member} panel is narrowed to the charge its \
                         reservations are sold for, got no filter"
                    )
                });
                assert_eq!(
                    key, "SERVICE",
                    "case {case}: a {member} panel is narrowed by SERVICE, got a {key} filter"
                );
                assert_eq!(
                    values.len(),
                    1,
                    "case {case}: a reservation is sold for ONE service's usage, so a \
                     {member} panel names exactly one, got {values:?}"
                );
            }
        }
    }
    // Four entries publish commitment panels, several of them more than one, so both walks
    // span the catalog rather than a single recorded panel. Exactly ONE utilization panel
    // is unfiltered — the recorded account-wide one — so dropping a plan-kind filter cannot
    // pass this check by taking the unfiltered branch.
    assert!(
        plan_panels >= 6 && reservation_panels >= 10,
        "case the whole catalog: expected the published commitment panels, got \
         {plan_panels} Savings Plans and {reservation_panels} reservation panels"
    );
    assert_eq!(
        unfiltered_plan_panels, 1,
        "case the whole catalog: only the account-wide utilization panel reports every plan \
         the account holds, got {unfiltered_plan_panels} unfiltered of {plan_panels}"
    );
}

/// Every charge a Savings Plan can cover, across the whole published catalog: the compute and
/// database services the recorded coverage panels of those entries name, the machine-learning
/// charge the recorded SageMaker coverage panel names, and the EC2 compute charge.
///
/// A commitment covers part of the bill, not all of it, which is why these lists are narrower
/// than the service families the entries publishing them report ([`COMPUTE_SERVICES`],
/// [`DATABASE_SERVICES`]).
const SAVINGS_PLANS_ELIGIBLE_SERVICES: [&[&str]; 4] = [
    &SAVINGS_PLANS_COMPUTE_SERVICES,
    &SAVINGS_PLANS_DATABASE_SERVICES,
    &SAGEMAKER_SERVICE,
    &EC2_COMPUTE_SERVICE,
];

/// A `savingsPlansCoverage` panel is scoped to the usage the commitment it reports can COVER,
/// not to the family of services the dashboard publishing it covers: every such panel of the
/// catalog is narrowed by the `SERVICE` dimension to Savings-Plans-eligible charges alone (or,
/// for the one account-wide panel, to nothing at all), so no coverage figure is computed over
/// usage a Savings Plan cannot apply to.
#[tokio::test]
async fn every_savings_plans_coverage_panel_is_narrowed_to_eligible_usage() {
    let router = router();

    let eligible: BTreeSet<&str> = SAVINGS_PLANS_ELIGIBLE_SERVICES
        .iter()
        .flat_map(|services| services.iter().copied())
        .collect();

    let mut filtered = 0_usize;
    let mut unfiltered = 0_usize;
    for (entry, panel) in every_published_panel(&router).await {
        let (case, configs) = configs_of(entry, &panel);
        for config in configs {
            let query = &config["queryParameters"]["savingsPlansCoverage"];
            if query.is_null() {
                continue;
            }
            match filter_values(query) {
                None => unfiltered += 1,
                Some((key, values)) => {
                    filtered += 1;
                    assert_eq!(
                        key, "SERVICE",
                        "case {case}: a coverage panel is narrowed to the usage its \
                         commitment covers, got a {key} filter"
                    );
                    assert!(
                        !values.is_empty(),
                        "case {case}: expected the covered charges, got an empty filter"
                    );
                    for value in &values {
                        assert!(
                            eligible.contains(value.as_str()),
                            "case {case}: expected a Savings-Plans-eligible charge from \
                             {eligible:?}, got {value:?} in {values:?}"
                        );
                    }
                }
            }
        }
    }
    // The compute, database and Savings Plans entries publish them, so the walk spans more
    // than the one panel the record spells out, and exactly one — the account-wide panel the
    // record spells out — is unfiltered, so dropping a scope cannot pass by that branch.
    assert!(
        filtered >= 4,
        "case the whole catalog: expected the published scoped coverage panels, got {filtered}"
    );
    assert_eq!(
        unfiltered, 1,
        "case the whole catalog: only the account-wide coverage panel reports every eligible \
         charge, got {unfiltered} unfiltered of {}",
        filtered + unfiltered
    );
}

/// The reservation entry reports the bill of the charges reservations are sold for, so every
/// `costAndUsage` panel it publishes states its scope as a `SERVICE` filter — the panel
/// reporting what the reservations themselves cost included — rather than as a reading of the
/// whole bill or of a purchase type.
#[tokio::test]
async fn every_cost_panel_of_the_reservation_entry_is_scoped_by_service() {
    let router = router();

    // The reservation entry's resource id, from the published catalog above.
    let entry = PUBLISHED_CATALOG[3].0;
    let mut cost_panels = 0_usize;
    for panel in widgets_of(&router, entry).await {
        let (case, configs) = configs_of(entry, &panel);
        for config in configs {
            let query = &config["queryParameters"]["costAndUsage"];
            if query.is_null() {
                continue;
            }
            cost_panels += 1;
            let (key, values) = filter_values(query).unwrap_or_else(|| {
                panic!(
                    "case {case}: a cost panel of the reservation entry is narrowed to the \
                     charges reservations are sold for, got no filter"
                )
            });
            assert_eq!(
                key, "SERVICE",
                "case {case}: expected a SERVICE filter, got a {key} one naming {values:?}"
            );
            assert!(
                !values.is_empty(),
                "case {case}: expected the charges this panel reports, got an empty filter"
            );
        }
    }
    // The entry publishes its EC2, RDS and Redshift cost panels beside its by-Region,
    // by-tenancy and reserved-cost ones, so this walk spans every kind of cost panel it has.
    assert!(
        cost_panels >= 6,
        "case the reservation entry: expected its published cost panels, got {cost_panels}"
    );
}
