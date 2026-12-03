// SPDX-License-Identifier: CC0-1.0

//! The ONE activation instant an Amazon Personalize filter has, read by both planes that
//! answer for it — driven through the assembled router, with the control plane and the
//! inference plane mounted on one engine exactly as `core/router/src/lib.rs` mounts them.
//!
//! RULE under test: **a filter is applied by the inference plane exactly when the control
//! plane reports it `ACTIVE`, and a request naming it before then is refused with
//! `<arn> does not exist or is not active yet.`** `CreateFilter` answers before it has
//! necessarily reported the filter ACTIVE, and `filterArn`'s own documentation warns
//! "When using this parameter, be sure the filter resource is `ACTIVE`." — so the
//! instant the create stores is the instant the inference registry is handed, and
//! `DescribeFilter$status` and the answer a `GetRecommendations` naming that filter gets
//! can never disagree.
//!
//! Two crates have to agree for that to hold (the control plane mints the filter and
//! owns its status; the inference plane applies it), so the suite lives here rather than
//! in either of them. The pending side of the boundary is pinned by the runtime crate's
//! own `pending_resource_activation.rs`, which registers the instant directly; what these
//! rows pin is that no filter is ever applied by one plane while the other still calls it
//! outstanding — whichever status the create leaves behind.
//!
//! The rows span what the rule generalises over: the shape of the expression (an entity
//! clause, an interaction clause, two clauses), which request member names the filter
//! (`filterArn` and a promotion's own `filterArn`), and a filter ARN the control plane
//! never minted at all.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_personalizeruntime_amazonpersonalizeruntime as runtime;
use runtime::state::{self as registry, Campaign, Item, RecipeType};

/// The Region every request is signed for, and every minted ARN is scoped to.
const REGION: &str = "us-east-1";
/// The account id every emulated ARN carries.
const ACCOUNT: &str = ::engine::EMULATOR_ACCOUNT_ID;

/// `GetRecommendations`: `POST /recommendations`.
const RECOMMENDATIONS: &str = "/recommendations";

/// The status the control plane reports for a resource whose create is complete. Source:
/// the progression Amazon Personalize documents for every create of the service,
/// "CREATE PENDING > CREATE IN_PROGRESS > ACTIVE".
const STATUS_ACTIVE: &str = "ACTIVE";

/// How long a poll waits for the control plane to report ACTIVE. Generous rather than
/// tight: it is only the point at which the create is declared never to have completed.
const PATIENCE: Duration = Duration::from_secs(60);
/// How often a poll asks again.
const LOOK: Duration = Duration::from_millis(20);

/// The Items-dataset column the seeded catalog carries.
const COLUMN_GENRE: &str = "GENRE";
/// The `GENRE` values it cycles through, so a clause over the column selects a known
/// subset.
const GENRES: [&str; 4] = ["Comedy", "Drama", "Action", "Documentary"];
/// How many entries the seeded catalog holds.
const CATALOG_SIZE: usize = 8;

/// The message the inference plane answers a filter reference it cannot resolve to an
/// ACTIVE filter with. Written out here rather than read off either crate, so the wording
/// cannot drift in one place only.
fn unresolvable_message(arn: &str) -> String {
    format!("{arn} does not exist or is not active yet.")
}

/// The control plane and the inference plane over ONE shared engine.
struct Emulator {
    engine: Arc<::engine::InMemoryEngine>,
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<::engine::InMemoryEngine> = Arc::new(::engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Signatures are verified by the emulator, never by a service; this suite is about
        // behaviour, so it signs with a fixed scope and verifies nothing.
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_personalize_amazonpersonalize::EmulatedService::new(Arc::clone(
                &engine,
            )),
        );
        router.register_service(runtime::EmulatedService::new(Arc::clone(&engine)));
        Self { engine, router }
    }

    /// One `awsJson1_1` control-plane call (`POST /` with `X-Amz-Target`).
    async fn control(&self, operation: &str, body: &Value) -> (u16, Value) {
        let host = format!("personalize.{REGION}.amazonaws.com");
        let request = ::http::Request::builder()
            .method("POST")
            .uri(format!("https://{host}/"))
            .header("host", host)
            .header("content-type", "application/x-amz-json-1.1")
            .header("x-amz-target", format!("AmazonPersonalize.{operation}"))
            .header("authorization", authorization())
            .body(Bytes::from(body.to_string()))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let payload = response.into_body();
        let parsed = if payload.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&payload).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// A control-plane call that must succeed.
    async fn control_ok(&self, case: &str, operation: &str, body: &Value) -> Value {
        let (status, parsed) = self.control(operation, body).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected {operation} to answer 200, got {status} with {parsed}"
        );
        parsed
    }

    /// One `restJson1` inference call.
    async fn infer(&self, route: &str, body: &Value) -> (u16, Value) {
        let host = format!("personalize-runtime.{REGION}.amazonaws.com");
        let request = ::http::Request::builder()
            .method("POST")
            .uri(format!("https://{host}{route}"))
            .header("host", host)
            .header("content-type", "application/json")
            .header("authorization", authorization())
            .body(Bytes::from(body.to_string()))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed: Value = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
        (status, parsed)
    }

    /// The status `DescribeFilter` reports for `arn`.
    async fn filter_status(&self, case: &str, arn: &str) -> String {
        self.control_ok(case, "DescribeFilter", &json!({"filterArn": arn}))
            .await["filter"]["status"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    /// Read `DescribeFilter` until it reports ACTIVE. Waits for the CONDITION, never for
    /// a span.
    async fn await_active_filter(&self, case: &str, arn: &str) {
        let deadline = Instant::now() + PATIENCE;
        loop {
            let reported = self.filter_status(case, arn).await;
            if reported == STATUS_ACTIVE {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: DescribeFilter never reported {STATUS_ACTIVE} for {arn}, \
                 last {reported:?}"
            );
            ::tokio::time::sleep(LOOK).await;
        }
    }
}

/// A SigV4 `Authorization` header scoped to the signing name both services claim
/// (`personalize`) — the routing signal the router reads first.
fn authorization() -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/personalize/aws4_request, \
         SignedHeaders=host, Signature=0"
    )
}

/// The `message` member of a refusal body.
fn error_message(body: &Value) -> String {
    body.get("message")
        .or_else(|| body.get("Message"))
        .and_then(Value::as_str)
        .unwrap_or("<no message>")
        .to_string()
}

/// The `__type` of a refusal body, without its namespace.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or("<no __type>")
        .rsplit(['#', '/'])
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The campaign the inference rows recommend from: minted by the control plane in real
/// life, registered through its seam here, because the subject of this suite is the
/// FILTER and a campaign of its own would need the whole training chain.
fn campaign_arn() -> String {
    format!("arn:aws:personalize:{REGION}:{ACCOUNT}:campaign/filter-activation")
}

/// The ARN `CreateFilter` mints for `name`.
fn filter_arn(name: &str) -> String {
    format!("arn:aws:personalize:{REGION}:{ACCOUNT}:filter/{name}")
}

/// A deterministic Items catalog whose `GENRE` cycles.
fn items() -> Vec<Item> {
    (0..CATALOG_SIZE)
        .map(|index| {
            Item::new(format!("item-{index}"), (CATALOG_SIZE - index) as f64)
                .with_attribute(COLUMN_GENRE, GENRES[index % GENRES.len()])
        })
        .collect()
}

/// An Avro record schema for an `Interactions` dataset, declaring exactly the fields that
/// dataset type requires. Source: the required-field sets the control plane checks a
/// schema document against (`REQUIRED_SCHEMA_FIELDS` in its `src/state.rs`), spelled the
/// way an interactions schema spells a column.
fn interactions_schema() -> String {
    json!({
        "type": "record",
        "name": "Interactions",
        "namespace": "com.amazonaws.personalize.schema",
        "fields": [
            {"name": "USER_ID", "type": "string"},
            {"name": "ITEM_ID", "type": "string"},
            {"name": "TIMESTAMP", "type": "long"},
        ],
        "version": "1.0",
    })
    .to_string()
}

/// An emulator with a dataset group whose event tracker gives it the interaction records
/// `CreateFilter` requires, and a campaign the inference rows can resolve. Answers the
/// dataset group's ARN.
async fn seeded(case: &str) -> (Emulator, String) {
    let emulator = Emulator::new();
    let group = emulator
        .control_ok(case, "CreateDatasetGroup", &json!({"name": "filter-activation"}))
        .await["datasetGroupArn"]
        .as_str()
        .expect("a datasetGroupArn")
        .to_string();
    let schema = emulator
        .control_ok(
            case,
            "CreateSchema",
            &json!({"name": "filter-activation", "schema": interactions_schema()}),
        )
        .await["schemaArn"]
        .as_str()
        .expect("a schemaArn")
        .to_string();
    emulator
        .control_ok(
            case,
            "CreateDataset",
            &json!({
                "name": "filter-activation",
                "datasetGroupArn": group,
                "datasetType": "Interactions",
                "schemaArn": schema,
            }),
        )
        .await;
    emulator
        .control_ok(
            case,
            "CreateEventTracker",
            &json!({"name": "filter-activation", "datasetGroupArn": group}),
        )
        .await;
    assert!(
        registry::register_campaign(
            &*emulator.engine,
            Campaign::new(
                campaign_arn(),
                "filter-activation",
                RecipeType::UserPersonalization,
                items()
            )
        ),
        "case {case:?}: the campaign seam must register the campaign the rows recommend from"
    );
    (emulator, group)
}

/// The expressions the rows create filters with: an entity clause, an interaction clause
/// and a two-clause expression. None carries a `$placeholder`, so a request naming one
/// binds nothing and only the filter's activation decides the answer.
const EXPRESSIONS: &[(&str, &str)] = &[
    (
        "an Items clause",
        "EXCLUDE ItemID WHERE Items.GENRE IN (\"Comedy\")",
    ),
    (
        "an Interactions clause",
        "EXCLUDE ItemID WHERE Interactions.EVENT_TYPE IN (\"purchase\")",
    ),
    (
        "two Items clauses",
        "INCLUDE ItemID WHERE Items.GENRE IN (\"Drama\") AND Items.GENRE NOT IN (\"Comedy\")",
    ),
];

/// The request members that name a filter, as request bodies over `arn`.
fn requests(arn: &str) -> Vec<(&'static str, Value)> {
    vec![
        (
            "filterArn",
            json!({
                "campaignArn": campaign_arn(),
                "userId": "user-1",
                "numResults": 5,
                "filterArn": arn,
            }),
        ),
        (
            "promotions[0].filterArn",
            json!({
                "campaignArn": campaign_arn(),
                "userId": "user-1",
                "numResults": 5,
                "promotions": [{
                    "name": "promo",
                    "percentPromotedItems": 50,
                    "filterArn": arn,
                }],
            }),
        ),
    ]
}

#[tokio::test]
async fn a_created_filter_is_applied_exactly_when_the_control_plane_reports_it_active() {
    let case = "a filter created over the wire";
    let (emulator, group) = seeded(case).await;

    for (index, (shape, expression)) in EXPRESSIONS.iter().enumerate() {
        let name = format!("activation-{index}");
        let created = emulator
            .control_ok(
                shape,
                "CreateFilter",
                &json!({
                    "name": name,
                    "datasetGroupArn": group,
                    "filterExpression": expression,
                }),
            )
            .await;
        let arn = created["filterArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {shape:?}: expected a filterArn, got {created}"))
            .to_string();
        assert_eq!(
            arn,
            filter_arn(&name),
            "case {shape:?}: expected the minted filter ARN, got {created}"
        );

        // Whatever status the create left behind, the two planes must agree about it. The
        // status is read on BOTH sides of the inference call: a filter already ACTIVE
        // before the call must be applied, one still not ACTIVE after it must be refused,
        // and only an activation that fell due DURING the call leaves either answer
        // correct — so no row turns on how fast the host ran between two requests.
        for (member, body) in requests(&arn) {
            let before = emulator.filter_status(shape, &arn).await;
            let (status, answered) = emulator.infer(RECOMMENDATIONS, &body).await;
            let after = emulator.filter_status(shape, &arn).await;
            let refusal = (400, unresolvable_message(&arn));
            let answer = (status, error_message(&answered));
            if before == STATUS_ACTIVE {
                assert_eq!(
                    status, 200,
                    "case {shape:?} {member}: a filter the control plane reported \
                     {STATUS_ACTIVE} before the call must be applied, got {status} with \
                     {answered}"
                );
            } else if after != STATUS_ACTIVE {
                assert_eq!(
                    answer, refusal,
                    "case {shape:?} {member}: a filter the control plane still reports \
                     {after:?} must be refused as not active yet, got {status} with \
                     {answered}"
                );
            } else {
                assert!(
                    status == 200 || answer == refusal,
                    "case {shape:?} {member}: a filter whose activation fell due during \
                     the call must be either applied or refused as not active yet, got \
                     {status} with {answered}"
                );
            }
        }

        // Once the control plane does report ACTIVE, every member naming the filter is
        // served — the refusal above, if there was one, is a state the create leaves and
        // the clock clears, not a filter the inference plane never sees.
        emulator.await_active_filter(shape, &arn).await;
        for (member, body) in requests(&arn) {
            let (status, answered) = emulator.infer(RECOMMENDATIONS, &body).await;
            assert_eq!(
                status, 200,
                "case {shape:?} {member}: an {STATUS_ACTIVE} filter must be applied, got \
                 {status} with {answered}"
            );
        }
    }
}

#[tokio::test]
async fn an_active_filter_selects_the_entries_its_expression_names() {
    // The filter is not merely accepted: what comes back is what its expression selects,
    // read out of the catalog the campaign recommends from.
    let case = "an ACTIVE filter's own selection";
    let (emulator, group) = seeded(case).await;
    let expression = "EXCLUDE ItemID WHERE Items.GENRE IN (\"Comedy\")";
    let arn = emulator
        .control_ok(
            case,
            "CreateFilter",
            &json!({
                "name": "activation-selection",
                "datasetGroupArn": group,
                "filterExpression": expression,
            }),
        )
        .await["filterArn"]
        .as_str()
        .expect("a filterArn")
        .to_string();
    emulator.await_active_filter(case, &arn).await;

    let (status, answered) = emulator
        .infer(
            RECOMMENDATIONS,
            &json!({
                "campaignArn": campaign_arn(),
                "userId": "user-1",
                "numResults": CATALOG_SIZE,
                "filterArn": arn,
            }),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the filtered call to answer 200, got {status} {answered}"
    );
    let reported: Vec<String> = answered["itemList"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: expected an itemList, got {answered}"))
        .iter()
        .map(|entry| {
            entry["itemId"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: expected an itemId, got {entry}"))
                .to_string()
        })
        .collect();
    let excluded: Vec<String> = (0..CATALOG_SIZE)
        .filter(|index| GENRES[index % GENRES.len()] == "Comedy")
        .map(|index| format!("item-{index}"))
        .collect();
    assert!(
        !excluded.is_empty(),
        "case {case:?}: the catalog must hold entries the expression excludes"
    );
    for id in &excluded {
        assert!(
            !reported.contains(id),
            "case {case:?}: expected {id} to be excluded, got {reported:?}"
        );
    }
    assert_eq!(
        reported.len(),
        CATALOG_SIZE - excluded.len(),
        "case {case:?}: expected every other entry to be reported, got {reported:?}"
    );
}

#[tokio::test]
async fn a_filter_arn_the_control_plane_never_minted_earns_the_same_refusal() {
    // The negative control for the message above: "does not exist or is not active yet"
    // is the one answer for a filter reference the inference plane cannot resolve to an
    // ACTIVE filter, whether it was never created or is not ACTIVE yet.
    let case = "a filter ARN no CreateFilter minted";
    let (emulator, _group) = seeded(case).await;
    let arn = filter_arn("never-created");

    let (status, answered) = emulator
        .control("DescribeFilter", &json!({"filterArn": arn}))
        .await;
    assert_eq!(
        error_code(&answered),
        "ResourceNotFoundException",
        "case {case:?}: the control plane must hold no such filter, got {status} {answered}"
    );

    for (member, body) in requests(&arn) {
        let (status, answered) = emulator.infer(RECOMMENDATIONS, &body).await;
        assert_eq!(
            (status, error_message(&answered).as_str()),
            (400, unresolvable_message(&arn).as_str()),
            "case {case:?} {member}: expected the unresolvable refusal, got {status} \
             with {answered}"
        );
    }
}
