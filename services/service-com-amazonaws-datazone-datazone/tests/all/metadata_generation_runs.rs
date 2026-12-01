// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for the DataZone metadata generation runs:
//! `StartMetadataGenerationRun`, `GetMetadataGenerationRun` and
//! `CancelMetadataGenerationRun`.
//!
//! Every case drives the service the way a client does — a real `restJson1` request
//! through the router — and uses only the response body as evidence, so a handler that
//! answered from a hardcoded value instead of from the store would fail here.
//!
//! The rules under test, each asserted over a TABLE of inputs rather than one request:
//!
//! 1. A start records a run against ONE asset of a live domain and reports it back: the
//!    types it was asked for, the target it names, who started it and the non-terminal
//!    status the service accepted it in — and `GetMetadataGenerationRun` reports that same
//!    stored run, with one `typeStats` entry per type.
//! 2. The prerequisites the model states are refused with the operation's own modelled
//!    errors: an asset the domain does not hold or a project it does not hold with
//!    `ResourceNotFoundException`, and an asset of a type DataZone does not generate
//!    metadata for, one owned by another project, a pinned revision the asset has no
//!    record of, or a request that names no usable type with `ValidationException`.
//! 3. The statuses after the first are owed to the CLOCK: a run moves on from accepted to
//!    generating to succeeded, in that order, without anybody asking it to.
//! 4. A cancel stops a run that is still going — repeating it changes nothing — and a run
//!    that has already finished refuses it against the status it is in.
//! 5. A listing reports the runs of one domain, narrowed by each filter it takes
//!    (`status`, `type`, `targetIdentifier`) and paged by `maxResults`/`nextToken`.
//!
//! The rows differ along what each rule generalises over: which member names the run's
//! types and how many there are, which supported asset type the target is, whether the
//! request pins a target revision or carries an idempotency token, and which refusal each
//! unservable request earns.

use crate::harness::{Answer, Emulator};
use serde_json::{json, Value};
// The statuses and the refusal wording as the service states them, so a drift between
// these and what goes on the wire fails here.
use service_com_amazonaws_datazone_datazone::state::{
    metadata_generation_run_not_cancelable_message, METADATA_GENERATION_RUN_STATUS_CANCELED,
    METADATA_GENERATION_RUN_STATUS_IN_PROGRESS, METADATA_GENERATION_RUN_STATUS_SUBMITTED,
    METADATA_GENERATION_RUN_STATUS_SUCCEEDED, UNSUPPORTED_METADATA_GENERATION_TYPE_MESSAGE,
};
use std::time::{Duration, Instant};

/// The DataZone user this emulator authenticates a caller presenting the account's own
/// credential as, read from the service's own constant: who every run is started by.
const CALLER: &str = service_com_amazonaws_datazone_datazone::state::CALLER_USER_PROFILE_ID;

/// A GENEROUS deadline for the statuses the clock owes a run, far longer than the spans
/// the service gives them, so a loaded host still reaches them. The wait is for the
/// CONDITION; this only bounds how long it is looked for.
const RUN_DEADLINE: Duration = Duration::from_secs(90);

/// How long to wait between two looks at a condition the clock owes.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// The statuses a run this emulator holds goes through, in order: what a reader may see,
/// and in which order it may see it.
const STATUS_CHAIN: &[&str] = &[
    METADATA_GENERATION_RUN_STATUS_SUBMITTED,
    METADATA_GENERATION_RUN_STATUS_IN_PROGRESS,
    METADATA_GENERATION_RUN_STATUS_SUCCEEDED,
];

/// `MetadataGenerationRunIdentifier`'s modelled pattern, `^[a-zA-Z0-9_-]{1,36}$`
/// (smithy_query shape="MetadataGenerationRunIdentifier").
fn is_run_id(id: &str) -> bool {
    (1..=36).contains(&id.len())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// The member of a response body at `path`, or `Value::Null` so an assertion message says
/// which member was missing.
fn at(body: &Value, path: &[&str]) -> Value {
    let mut cursor = body;
    for step in path {
        match cursor.get(step) {
            Some(next) => cursor = next,
            None => return Value::Null,
        }
    }
    cursor.clone()
}

/// Create an asset of type `type_identifier` owned by `project`, answering the whole
/// response so a case can read its id and revision back off it.
pub(crate) async fn asset(
    dz: &Emulator,
    domain: &str,
    project: &str,
    name: &str,
    type_identifier: &str,
) -> Value {
    let created = dz
        .call(
            "POST",
            &format!("/v2/domains/{domain}/assets"),
            Some(json!({
                "name": name,
                "typeIdentifier": type_identifier,
                "owningProjectIdentifier": project,
                "formsInput": [{
                    "formName": "RelationalTableForm",
                    "content": "{\"columns\":[{\"columnName\":\"order_id\",\"dataType\":\"bigint\"}]}",
                }],
            })),
        )
        .await;
    assert_eq!(
        created.status, 201,
        "creating the asset {name:?} of type {type_identifier:?}: expected 201, got {} {:?}",
        created.status, created.body
    );
    created.body
}

/// Start a metadata generation run with `body`, as a client does.
pub(crate) async fn start(dz: &Emulator, domain: &str, body: Value) -> Answer {
    dz.call(
        "POST",
        &format!("/v2/domains/{domain}/metadata-generation-runs"),
        Some(body),
    )
    .await
}

/// Read one run back.
async fn get(dz: &Emulator, domain: &str, run: &str) -> Answer {
    dz.call(
        "GET",
        &format!("/v2/domains/{domain}/metadata-generation-runs/{run}"),
        None,
    )
    .await
}

/// Cancel one run.
pub(crate) async fn cancel(dz: &Emulator, domain: &str, run: &str) -> Answer {
    dz.call(
        "POST",
        &format!("/v2/domains/{domain}/metadata-generation-runs/{run}/cancel"),
        Some(json!({})),
    )
    .await
}

/// List the domain's runs with `query` appended to the listing's URI.
pub(crate) async fn list(dz: &Emulator, domain: &str, query: &str) -> Answer {
    dz.call(
        "GET",
        &format!("/v2/domains/{domain}/metadata-generation-runs{query}"),
        None,
    )
    .await
}

/// The `id` of every row of a listing, in the order the listing reported them.
pub(crate) fn listed_ids(body: &Value) -> Vec<String> {
    body.get("items")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| {
                    item.get("id")
                        .and_then(Value::as_str)
                        .unwrap_or("<absent>")
                        .to_string()
                })
                .collect()
        })
        .unwrap_or_default()
}

/// One `StartMetadataGenerationRun` request: the rows differ along which member names the
/// run's types and how many of them there are, which supported asset type the target is,
/// and whether the request pins a target revision or carries an idempotency token.
struct StartCase {
    label: &'static str,
    /// The asset type the target is created with — each a table or a view the SERVICE
    /// defines, which is what metadata generation is supported for.
    asset_type: &'static str,
    /// The `type`/`types` members as the request names them.
    named_types: Value,
    /// The types the run must report, in the order the request named them.
    expect_types: Vec<&'static str>,
    /// What the DEPRECATED singular `type` member must report: the one type of a
    /// single-type run, and nothing for a run of more than one.
    expect_type_member: Option<&'static str>,
    /// Whether the request pins the asset's revision as the target's.
    pin_revision: bool,
    /// The `clientToken` the request carries, if any; a repeat of that request must
    /// answer with the same run.
    client_token: Option<&'static str>,
}

fn start_cases() -> Vec<StartCase> {
    vec![
        StartCase {
            label: "one type through the deprecated type member, against a Glue table",
            asset_type: "amazon.datazone.GlueTableAssetType",
            named_types: json!({ "type": "BUSINESS_DESCRIPTIONS" }),
            expect_types: vec!["BUSINESS_DESCRIPTIONS"],
            expect_type_member: Some("BUSINESS_DESCRIPTIONS"),
            pin_revision: false,
            client_token: None,
        },
        StartCase {
            label: "one type through types, against a relational table",
            asset_type: "amazon.datazone.RelationalTable",
            named_types: json!({ "types": ["BUSINESS_NAMES"] }),
            expect_types: vec!["BUSINESS_NAMES"],
            expect_type_member: Some("BUSINESS_NAMES"),
            pin_revision: false,
            client_token: None,
        },
        StartCase {
            // `MetadataGenerationRunTypes` is 1..2 long (smithy_query
            // shape="MetadataGenerationRunTypes"), so this row is the longest list the
            // model admits — and the one the deprecated singular member cannot name.
            label: "the two types the list admits, against a Redshift view",
            asset_type: "amazon.datazone.RedshiftViewAssetType",
            named_types: json!({ "types": ["BUSINESS_NAMES", "BUSINESS_GLOSSARY_ASSOCIATIONS"] }),
            expect_types: vec!["BUSINESS_NAMES", "BUSINESS_GLOSSARY_ASSOCIATIONS"],
            expect_type_member: None,
            pin_revision: false,
            client_token: None,
        },
        StartCase {
            label: "both members agreeing, a pinned target revision and an idempotency token",
            asset_type: "amazon.datazone.GlueView",
            named_types: json!({
                "type": "BUSINESS_GLOSSARY_ASSOCIATIONS",
                "types": ["BUSINESS_GLOSSARY_ASSOCIATIONS"],
            }),
            expect_types: vec!["BUSINESS_GLOSSARY_ASSOCIATIONS"],
            expect_type_member: Some("BUSINESS_GLOSSARY_ASSOCIATIONS"),
            pin_revision: true,
            client_token: Some("metadata-generation-token-1"),
        },
    ]
}

#[tokio::test]
async fn a_started_run_is_stored_and_read_back() {
    let dz = Emulator::new();
    let domain = dz.available_domain("metadata-generation-domain").await;
    let project = dz.project(&domain, "metadata generation owner").await;

    for case in start_cases() {
        let created = asset(
            &dz,
            &domain,
            &project,
            &format!("asset: {}", case.label),
            case.asset_type,
        )
        .await;
        let asset_id = created
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let revision = created
            .get("revision")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();

        let mut target = json!({ "type": "ASSET", "identifier": asset_id });
        if case.pin_revision {
            target["revision"] = json!(revision);
        }
        let mut body = json!({
            "owningProjectIdentifier": project,
            "target": target,
        });
        for (member, value) in case.named_types.as_object().expect("an object of members") {
            body[member] = value.clone();
        }
        if let Some(token) = case.client_token {
            body["clientToken"] = json!(token);
        }

        let started = start(&dz, &domain, body.clone()).await;
        assert_eq!(
            started.status, 200,
            "case {:?}: starting the run expected 200, got {} {:?}",
            case.label, started.status, started.body
        );
        let run_id = started.s("id");
        assert!(
            is_run_id(&run_id),
            "case {:?}: the run id {run_id:?} is not a MetadataGenerationRunIdentifier",
            case.label
        );
        assert_eq!(
            started.s("status"),
            METADATA_GENERATION_RUN_STATUS_SUBMITTED,
            "case {:?}: expected the accepted status, got {:?}",
            case.label,
            started.body
        );
        assert_eq!(
            started.s("domainId"),
            domain,
            "case {:?}: expected the run's own domain, got {:?}",
            case.label,
            started.body
        );
        assert_eq!(
            started.s("owningProjectId"),
            project,
            "case {:?}: expected the project the request named, got {:?}",
            case.label,
            started.body
        );
        assert_eq!(
            started.s("createdBy"),
            CALLER,
            "case {:?}: expected the caller as the run's creator, got {:?}",
            case.label,
            started.body
        );
        assert!(
            started.body.get("createdAt").is_some(),
            "case {:?}: the start reported no createdAt: {:?}",
            case.label,
            started.body
        );
        assert_eq!(
            at(&started.body, &["types"]),
            json!(case.expect_types),
            "case {:?}: expected the types the request named, got {:?}",
            case.label,
            started.body
        );
        assert_eq!(
            started.body.get("type").and_then(Value::as_str),
            case.expect_type_member,
            "case {:?}: expected {:?} on the deprecated type member, got {:?}",
            case.label,
            case.expect_type_member,
            started.body
        );

        // The run reads back from the store, target and all.
        let read = get(&dz, &domain, &run_id).await;
        assert_eq!(
            read.status, 200,
            "case {:?}: reading the run expected 200, got {} {:?}",
            case.label, read.status, read.body
        );
        assert_eq!(
            read.s("id"),
            run_id,
            "case {:?}: expected the run just started, got {:?}",
            case.label,
            read.body
        );
        assert_eq!(
            read.s("domainId"),
            domain,
            "case {:?}: expected the run's own domain, got {:?}",
            case.label,
            read.body
        );
        assert_eq!(
            read.s("owningProjectId"),
            project,
            "case {:?}: expected the project the request named, got {:?}",
            case.label,
            read.body
        );
        assert_eq!(
            read.s("createdBy"),
            CALLER,
            "case {:?}: expected the caller as the run's creator, got {:?}",
            case.label,
            read.body
        );
        assert_eq!(
            at(&read.body, &["target", "type"]),
            json!("ASSET"),
            "case {:?}: expected the target type the request named, got {:?}",
            case.label,
            read.body
        );
        assert_eq!(
            at(&read.body, &["target", "identifier"]),
            json!(asset_id),
            "case {:?}: expected the asset the request named, got {:?}",
            case.label,
            read.body
        );
        assert_eq!(
            at(&read.body, &["target", "revision"]),
            if case.pin_revision {
                json!(revision)
            } else {
                Value::Null
            },
            "case {:?}: expected the pinned revision to round-trip, got {:?}",
            case.label,
            read.body
        );
        assert_eq!(
            at(&read.body, &["types"]),
            json!(case.expect_types),
            "case {:?}: expected the types the request named, got {:?}",
            case.label,
            read.body
        );
        assert_eq!(
            read.body.get("type").and_then(Value::as_str),
            case.expect_type_member,
            "case {:?}: expected {:?} on the deprecated type member, got {:?}",
            case.label,
            case.expect_type_member,
            read.body
        );
        // One stat per type the run generates, each reporting where that type is, which
        // is where the run is: the statuses cannot disagree with the status beside them.
        let reported_status = read.s("status");
        assert!(
            STATUS_CHAIN.contains(&reported_status.as_str()),
            "case {:?}: the run reported the status {reported_status:?}, which is not one it goes through",
            case.label
        );
        assert_eq!(
            at(&read.body, &["typeStats"]),
            json!(case
                .expect_types
                .iter()
                .map(|run_type| json!({ "type": run_type, "status": reported_status }))
                .collect::<Vec<Value>>()),
            "case {:?}: expected one stat per type, got {:?}",
            case.label,
            read.body
        );

        // A `type` the run does not generate names no run; one it does names this run.
        let other_type = ["BUSINESS_DESCRIPTIONS", "BUSINESS_NAMES"]
            .into_iter()
            .find(|candidate| !case.expect_types.contains(candidate));
        if let Some(other_type) = other_type {
            let missed = dz
                .call(
                    "GET",
                    &format!(
                        "/v2/domains/{domain}/metadata-generation-runs/{run_id}?type={other_type}"
                    ),
                    None,
                )
                .await;
            assert_eq!(
                (missed.status, missed.error_code.as_str()),
                (404, "ResourceNotFoundException"),
                "case {:?}: selecting the type {other_type:?} the run does not generate expected a 404, got {} {:?}",
                case.label,
                missed.status,
                missed.body
            );
        }
        let selected = dz
            .call(
                "GET",
                &format!(
                    "/v2/domains/{domain}/metadata-generation-runs/{run_id}?type={}",
                    case.expect_types[0]
                ),
                None,
            )
            .await;
        assert_eq!(
            (selected.status, selected.s("id")),
            (200, run_id.clone()),
            "case {:?}: selecting a type the run generates expected this run, got {} {:?}",
            case.label,
            selected.status,
            selected.body
        );

        // A repeat of a request carrying an `@idempotencyToken` answers with the run the
        // first one started rather than starting a second one.
        if case.client_token.is_some() {
            let repeated = start(&dz, &domain, body).await;
            assert_eq!(
                (repeated.status, repeated.s("id")),
                (200, run_id.clone()),
                "case {:?}: the repeated request expected the first run, got {} {:?}",
                case.label,
                repeated.status,
                repeated.body
            );
        }
    }
}

/// One asset type a run is started against, and whether DataZone generates metadata for
/// an asset of it. The rows differ along the form of the type name: the service's own
/// table and view types, a type of the service's that is not tabular, a type the caller
/// defined, and a tabular name outside the service's reserved namespace.
struct TypeCase {
    label: &'static str,
    asset_type: &'static str,
    supported: bool,
}

fn type_cases() -> Vec<TypeCase> {
    vec![
        TypeCase {
            label: "the Glue table type the model names as supported",
            asset_type: "amazon.datazone.GlueTableAssetType",
            supported: true,
        },
        TypeCase {
            label: "a Redshift table type of the service",
            asset_type: "amazon.datazone.RedshiftTableAssetType",
            supported: true,
        },
        TypeCase {
            label: "a view type of the service",
            asset_type: "amazon.datazone.RedshiftView",
            supported: true,
        },
        TypeCase {
            label: "a type of the service that is not tabular",
            asset_type: "amazon.datazone.S3ObjectCollectionAssetType",
            supported: false,
        },
        TypeCase {
            label: "a type the caller defined",
            asset_type: "SalesCustomAssetType",
            supported: false,
        },
        TypeCase {
            label: "a tabular name outside the service's reserved namespace",
            asset_type: "sales.catalog.GlueTableAssetType",
            supported: false,
        },
    ]
}

#[tokio::test]
async fn only_an_asset_type_metadata_generation_supports_starts_a_run() {
    let dz = Emulator::new();
    let domain = dz.available_domain("metadata-generation-types-domain").await;
    let project = dz.project(&domain, "metadata generation types").await;

    for case in type_cases() {
        let created = asset(
            &dz,
            &domain,
            &project,
            &format!("asset: {}", case.label),
            case.asset_type,
        )
        .await;
        let asset_id = created
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        let answer = start(
            &dz,
            &domain,
            json!({
                "owningProjectIdentifier": project,
                "target": { "type": "ASSET", "identifier": asset_id },
                "types": ["BUSINESS_DESCRIPTIONS"],
            }),
        )
        .await;

        if case.supported {
            assert_eq!(
                answer.status, 200,
                "case {:?}: a supported type expected 200, got {} {:?}",
                case.label, answer.status, answer.body
            );
            continue;
        }
        assert_eq!(
            (answer.status, answer.error_code.as_str()),
            (400, "ValidationException"),
            "case {:?}: an unsupported type expected a 400 ValidationException, got {} {:?}",
            case.label,
            answer.status,
            answer.body
        );
        assert_eq!(
            answer.s("message"),
            UNSUPPORTED_METADATA_GENERATION_TYPE_MESSAGE,
            "case {:?}: the refusal is worded unexpectedly: {:?}",
            case.label,
            answer.body
        );
    }
}

/// One unservable `StartMetadataGenerationRun`: what it asks for and what the service
/// answers. The rows differ along which prerequisite the request fails.
struct RefusalCase {
    label: &'static str,
    /// The request body, with `{asset}` and `{project}` standing for the stored asset and
    /// the project that owns it.
    body: fn(asset_id: &str, project: &str, other_project: &str, revision: &str) -> Value,
    expect_status: u16,
    expect_code: &'static str,
}

fn refusal_cases() -> Vec<RefusalCase> {
    vec![
        RefusalCase {
            label: "an asset the domain does not hold",
            body: |_asset, project, _other, _revision| {
                json!({
                    "owningProjectIdentifier": project,
                    "target": { "type": "ASSET", "identifier": "nosuchasset00001" },
                    "types": ["BUSINESS_NAMES"],
                })
            },
            expect_status: 404,
            expect_code: "ResourceNotFoundException",
        },
        RefusalCase {
            label: "a project the domain does not hold",
            body: |asset_id, _project, _other, _revision| {
                json!({
                    "owningProjectIdentifier": "nosuchproject001",
                    "target": { "type": "ASSET", "identifier": asset_id },
                    "types": ["BUSINESS_NAMES"],
                })
            },
            expect_status: 404,
            expect_code: "ResourceNotFoundException",
        },
        RefusalCase {
            label: "an asset owned by another project of the domain",
            body: |asset_id, _project, other, _revision| {
                json!({
                    "owningProjectIdentifier": other,
                    "target": { "type": "ASSET", "identifier": asset_id },
                    "types": ["BUSINESS_NAMES"],
                })
            },
            expect_status: 400,
            expect_code: "ValidationException",
        },
        RefusalCase {
            label: "a target revision the asset has no record of",
            body: |asset_id, project, _other, _revision| {
                json!({
                    "owningProjectIdentifier": project,
                    "target": { "type": "ASSET", "identifier": asset_id, "revision": "7" },
                    "types": ["BUSINESS_NAMES"],
                })
            },
            expect_status: 400,
            expect_code: "ValidationException",
        },
        RefusalCase {
            label: "a target revision that is not the canonical decimal of a stored one",
            body: |asset_id, project, _other, revision| {
                json!({
                    "owningProjectIdentifier": project,
                    "target": {
                        "type": "ASSET",
                        "identifier": asset_id,
                        "revision": format!("0{revision}"),
                    },
                    "types": ["BUSINESS_NAMES"],
                })
            },
            expect_status: 400,
            expect_code: "ValidationException",
        },
        RefusalCase {
            label: "a target of a type nothing in this service is",
            body: |asset_id, project, _other, _revision| {
                json!({
                    "owningProjectIdentifier": project,
                    "target": { "type": "LISTING", "identifier": asset_id },
                    "types": ["BUSINESS_NAMES"],
                })
            },
            expect_status: 400,
            expect_code: "ValidationException",
        },
        RefusalCase {
            label: "a request that names no type at all",
            body: |asset_id, project, _other, _revision| {
                json!({
                    "owningProjectIdentifier": project,
                    "target": { "type": "ASSET", "identifier": asset_id },
                })
            },
            expect_status: 400,
            expect_code: "ValidationException",
        },
        RefusalCase {
            label: "a type outside the enum the model declares",
            body: |asset_id, project, _other, _revision| {
                json!({
                    "owningProjectIdentifier": project,
                    "target": { "type": "ASSET", "identifier": asset_id },
                    "type": "BUSINESS_POETRY",
                })
            },
            expect_status: 400,
            expect_code: "ValidationException",
        },
        RefusalCase {
            label: "a types list carrying a value outside that enum",
            body: |asset_id, project, _other, _revision| {
                json!({
                    "owningProjectIdentifier": project,
                    "target": { "type": "ASSET", "identifier": asset_id },
                    "types": ["BUSINESS_POETRY"],
                })
            },
            expect_status: 400,
            expect_code: "ValidationException",
        },
        RefusalCase {
            label: "a types list naming one type twice",
            body: |asset_id, project, _other, _revision| {
                json!({
                    "owningProjectIdentifier": project,
                    "target": { "type": "ASSET", "identifier": asset_id },
                    "types": ["BUSINESS_NAMES", "BUSINESS_NAMES"],
                })
            },
            expect_status: 400,
            expect_code: "ValidationException",
        },
        RefusalCase {
            label: "a deprecated type member that disagrees with types",
            body: |asset_id, project, _other, _revision| {
                json!({
                    "owningProjectIdentifier": project,
                    "target": { "type": "ASSET", "identifier": asset_id },
                    "type": "BUSINESS_DESCRIPTIONS",
                    "types": ["BUSINESS_NAMES"],
                })
            },
            expect_status: 400,
            expect_code: "ValidationException",
        },
    ]
}

#[tokio::test]
async fn an_unservable_start_is_refused_with_the_modelled_error() {
    let dz = Emulator::new();
    let domain = dz.available_domain("metadata-generation-refusals").await;
    let project = dz.project(&domain, "metadata generation refusals").await;
    let other_project = dz.project(&domain, "another project").await;
    let created = asset(
        &dz,
        &domain,
        &project,
        "refusals asset",
        "amazon.datazone.GlueTableAssetType",
    )
    .await;
    let asset_id = created
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let revision = created
        .get("revision")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();

    for case in refusal_cases() {
        let body = (case.body)(&asset_id, &project, &other_project, &revision);
        let answer = start(&dz, &domain, body).await;
        assert_eq!(
            (answer.status, answer.error_code.as_str()),
            (case.expect_status, case.expect_code),
            "case {:?}: expected {} {}, got {} {:?}",
            case.label,
            case.expect_status,
            case.expect_code,
            answer.status,
            answer.body
        );
    }

    // A domain nothing is held on is denied before any run is looked for, which is how
    // every domain-scoped operation of this service answers one.
    let denied = start(
        &dz,
        "dzd_nosuchdomain0001",
        json!({
            "owningProjectIdentifier": project,
            "target": { "type": "ASSET", "identifier": asset_id },
            "types": ["BUSINESS_NAMES"],
        }),
    )
    .await;
    assert_eq!(
        (denied.status, denied.error_code.as_str()),
        (403, "AccessDeniedException"),
        "a start in a domain nothing is held on expected a 403, got {} {:?}",
        denied.status,
        denied.body
    );
}

#[tokio::test]
async fn a_cancel_stops_a_running_run_and_repeating_it_changes_nothing() {
    let dz = Emulator::new();
    let domain = dz.available_domain("metadata-generation-cancel").await;
    let project = dz.project(&domain, "metadata generation cancel").await;
    let created = asset(
        &dz,
        &domain,
        &project,
        "cancel asset",
        "amazon.datazone.GlueTableAssetType",
    )
    .await;
    let asset_id = created
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();

    let started = start(
        &dz,
        &domain,
        json!({
            "owningProjectIdentifier": project,
            "target": { "type": "ASSET", "identifier": asset_id },
            "types": ["BUSINESS_DESCRIPTIONS", "BUSINESS_NAMES"],
        }),
    )
    .await;
    assert_eq!(
        started.status, 200,
        "starting the run expected 200, got {} {:?}",
        started.status, started.body
    );
    let run_id = started.s("id");

    // A run the service has accepted and not finished is cancelable, and the cancel
    // answers a body with no members at all (`CancelMetadataGenerationRunOutput` has
    // none, smithy_query operation="CancelMetadataGenerationRun").
    let canceled = cancel(&dz, &domain, &run_id).await;
    assert_eq!(
        canceled.status, 200,
        "canceling a running run expected 200, got {} {:?}",
        canceled.status, canceled.body
    );

    let read = get(&dz, &domain, &run_id).await;
    assert_eq!(
        (read.status, read.s("status")),
        (200, METADATA_GENERATION_RUN_STATUS_CANCELED.to_string()),
        "the canceled run expected to read back canceled, got {} {:?}",
        read.status,
        read.body
    );
    assert_eq!(
        at(&read.body, &["typeStats"]),
        json!([
            { "type": "BUSINESS_DESCRIPTIONS", "status": METADATA_GENERATION_RUN_STATUS_CANCELED },
            { "type": "BUSINESS_NAMES", "status": METADATA_GENERATION_RUN_STATUS_CANCELED },
        ]),
        "every type of the canceled run expected to report canceled, got {:?}",
        read.body
    );

    // The repeat asks for what the run already is, so it answers the same success, and
    // the run is still canceled afterwards: a cancel is not consumed by the first call.
    let repeated = cancel(&dz, &domain, &run_id).await;
    assert_eq!(
        repeated.status, 200,
        "repeating the cancel expected 200, got {} {:?}",
        repeated.status, repeated.body
    );
    let read_again = get(&dz, &domain, &run_id).await;
    assert_eq!(
        (read_again.status, read_again.s("status")),
        (200, METADATA_GENERATION_RUN_STATUS_CANCELED.to_string()),
        "the run expected to stay canceled, got {} {:?}",
        read_again.status,
        read_again.body
    );

    // A run the domain does not hold, and a domain nothing is held on.
    let missing = cancel(&dz, &domain, "nosuchrun00000001").await;
    assert_eq!(
        (missing.status, missing.error_code.as_str()),
        (404, "ResourceNotFoundException"),
        "canceling a run the domain does not hold expected a 404, got {} {:?}",
        missing.status,
        missing.body
    );
    let missing_read = get(&dz, &domain, "nosuchrun00000001").await;
    assert_eq!(
        (missing_read.status, missing_read.error_code.as_str()),
        (404, "ResourceNotFoundException"),
        "reading a run the domain does not hold expected a 404, got {} {:?}",
        missing_read.status,
        missing_read.body
    );
    let denied = cancel(&dz, "dzd_nosuchdomain0001", &run_id).await;
    assert_eq!(
        (denied.status, denied.error_code.as_str()),
        (403, "AccessDeniedException"),
        "canceling in a domain nothing is held on expected a 403, got {} {:?}",
        denied.status,
        denied.body
    );
}

#[tokio::test]
async fn a_run_the_clock_finished_refuses_a_cancel() {
    let dz = Emulator::new();
    let domain = dz.available_domain("metadata-generation-clock").await;
    let project = dz.project(&domain, "metadata generation clock").await;
    let created = asset(
        &dz,
        &domain,
        &project,
        "clock asset",
        "amazon.datazone.GlueTableAssetType",
    )
    .await;
    let asset_id = created
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();

    let started = start(
        &dz,
        &domain,
        json!({
            "owningProjectIdentifier": project,
            "target": { "type": "ASSET", "identifier": asset_id },
            "types": ["BUSINESS_DESCRIPTIONS"],
        }),
    )
    .await;
    assert_eq!(
        started.status, 200,
        "starting the run expected 200, got {} {:?}",
        started.status, started.body
    );
    let run_id = started.s("id");
    assert_eq!(
        started.s("status"),
        METADATA_GENERATION_RUN_STATUS_SUBMITTED,
        "the start expected to answer the accepted status, got {:?}",
        started.body
    );

    // Look again until the run has finished, or a generous deadline passes: the statuses
    // after the first are owed to the CLOCK, so nothing asks for them. Every status seen
    // on the way has to be one the run goes through, and they have to arrive in order.
    let started_at = Instant::now();
    let mut seen: Vec<String> = vec![METADATA_GENERATION_RUN_STATUS_SUBMITTED.to_string()];
    loop {
        let read = get(&dz, &domain, &run_id).await;
        assert_eq!(
            read.status, 200,
            "reading the run expected 200, got {} {:?}",
            read.status, read.body
        );
        let status = read.s("status");
        if seen.last() != Some(&status) {
            seen.push(status.clone());
        }
        if status == METADATA_GENERATION_RUN_STATUS_SUCCEEDED {
            break;
        }
        assert!(
            started_at.elapsed() < RUN_DEADLINE,
            "the run never finished: last answer {} {:?}",
            read.status,
            read.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    let positions: Vec<Option<usize>> = seen
        .iter()
        .map(|status| STATUS_CHAIN.iter().position(|known| known == status))
        .collect();
    assert!(
        positions.iter().all(Option::is_some),
        "the run reported a status it does not go through: {seen:?}"
    );
    assert!(
        positions.windows(2).all(|pair| pair[0] < pair[1]),
        "the run's statuses did not arrive in order: {seen:?}"
    );
    assert!(
        !seen.contains(&METADATA_GENERATION_RUN_STATUS_IN_PROGRESS.to_string())
            || seen.len() >= 3,
        "the generating status was reported out of the chain: {seen:?}"
    );

    // "Runs in SUCCEEDED status cannot be cancelled": a run that has already done the
    // work the cancel would have stopped is refused against the status it is in, and
    // stays as it was.
    let refused = cancel(&dz, &domain, &run_id).await;
    assert_eq!(
        (refused.status, refused.error_code.as_str()),
        (400, "ValidationException"),
        "canceling a finished run expected a 400 ValidationException, got {} {:?}",
        refused.status,
        refused.body
    );
    assert_eq!(
        refused.s("message"),
        metadata_generation_run_not_cancelable_message(METADATA_GENERATION_RUN_STATUS_SUCCEEDED),
        "the refusal is worded unexpectedly: {:?}",
        refused.body
    );
    let read = get(&dz, &domain, &run_id).await;
    assert_eq!(
        (read.status, read.s("status")),
        (200, METADATA_GENERATION_RUN_STATUS_SUCCEEDED.to_string()),
        "the refused cancel expected to leave the run finished, got {} {:?}",
        read.status,
        read.body
    );
}

#[tokio::test]
async fn a_listing_reports_the_domains_runs_narrowed_by_every_filter() {
    let dz = Emulator::new();
    let domain = dz.available_domain("metadata-generation-listing").await;
    let project = dz.project(&domain, "metadata generation listing").await;

    // Two targets, so a `targetIdentifier` filter has something to leave out.
    let mut assets = Vec::new();
    for (name, asset_type) in [
        ("listing asset one", "amazon.datazone.GlueTableAssetType"),
        ("listing asset two", "amazon.datazone.RelationalTable"),
    ] {
        let created = asset(&dz, &domain, &project, name, asset_type).await;
        assets.push(
            created
                .get("id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
        );
    }

    // Three runs: two against the first asset and one against the second, with types
    // that overlap so a `type` filter keeps more than one of them.
    let mut runs = Vec::new();
    for (asset_index, types) in [
        (0usize, vec!["BUSINESS_DESCRIPTIONS"]),
        (0, vec!["BUSINESS_NAMES"]),
        (1, vec!["BUSINESS_NAMES", "BUSINESS_GLOSSARY_ASSOCIATIONS"]),
    ] {
        let started = start(
            &dz,
            &domain,
            json!({
                "owningProjectIdentifier": project,
                "target": { "type": "ASSET", "identifier": assets[asset_index] },
                "types": types,
            }),
        )
        .await;
        assert_eq!(
            started.status, 200,
            "starting the run of {types:?}: expected 200, got {} {:?}",
            started.status, started.body
        );
        runs.push(started.s("id"));
    }

    // Every run of the domain is listed, each as the same record its own read reports.
    let all = list(&dz, &domain, "").await;
    assert_eq!(
        all.status, 200,
        "listing the runs expected 200, got {} {:?}",
        all.status, all.body
    );
    let mut listed = listed_ids(&all.body);
    listed.sort();
    let mut expected = runs.clone();
    expected.sort();
    assert_eq!(
        listed, expected,
        "the listing expected every run of the domain, got {:?}",
        all.body
    );
    let first_row = at(&all.body, &["items"])
        .as_array()
        .and_then(|items| {
            items
                .iter()
                .find(|item| item.get("id").and_then(Value::as_str) == Some(runs[0].as_str()))
                .cloned()
        })
        .unwrap_or(Value::Null);
    assert_eq!(
        at(&first_row, &["target", "identifier"]),
        json!(assets[0]),
        "the listed row expected the target its own read reports, got {first_row:?}"
    );
    assert_eq!(
        at(&first_row, &["types"]),
        json!(["BUSINESS_DESCRIPTIONS"]),
        "the listed row expected the types its own read reports, got {first_row:?}"
    );
    assert_eq!(
        (
            at(&first_row, &["domainId"]),
            at(&first_row, &["owningProjectId"]),
            at(&first_row, &["createdBy"])
        ),
        (json!(domain), json!(project), json!(CALLER)),
        "the listed row expected the run's own domain, project and creator, got {first_row:?}"
    );

    // `targetIdentifier` keeps the runs of ONE target, `type` the runs that generate one
    // type, and `status` the runs in one status — nothing else.
    let by_target = list(
        &dz,
        &domain,
        &format!("?targetIdentifier={}", assets[1]),
    )
    .await;
    assert_eq!(
        listed_ids(&by_target.body),
        vec![runs[2].clone()],
        "filtering by the second target expected its one run, got {:?}",
        by_target.body
    );
    let by_type = list(&dz, &domain, "?type=BUSINESS_NAMES").await;
    let mut by_type_ids = listed_ids(&by_type.body);
    by_type_ids.sort();
    let mut expect_by_type = vec![runs[1].clone(), runs[2].clone()];
    expect_by_type.sort();
    assert_eq!(
        by_type_ids, expect_by_type,
        "filtering by a type expected every run that generates it, got {:?}",
        by_type.body
    );
    let none_canceled = list(
        &dz,
        &domain,
        &format!("?status={METADATA_GENERATION_RUN_STATUS_CANCELED}"),
    )
    .await;
    assert_eq!(
        listed_ids(&none_canceled.body),
        Vec::<String>::new(),
        "no run is canceled yet, so the filter expected nothing, got {:?}",
        none_canceled.body
    );
    let canceled = cancel(&dz, &domain, &runs[1]).await;
    assert_eq!(
        canceled.status, 200,
        "canceling the second run expected 200, got {} {:?}",
        canceled.status, canceled.body
    );
    let now_canceled = list(
        &dz,
        &domain,
        &format!("?status={METADATA_GENERATION_RUN_STATUS_CANCELED}"),
    )
    .await;
    assert_eq!(
        listed_ids(&now_canceled.body),
        vec![runs[1].clone()],
        "the canceled run expected to be the one the filter keeps, got {:?}",
        now_canceled.body
    );

    // One row per page: every run is reported exactly once over the pages, and the last
    // page carries no token.
    let mut walked: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    for page in 0..=runs.len() {
        let query = match &token {
            Some(token) => format!("?maxResults=1&nextToken={token}"),
            None => "?maxResults=1".to_string(),
        };
        let answer = list(&dz, &domain, &query).await;
        assert_eq!(
            answer.status, 200,
            "page {page}: expected 200, got {} {:?}",
            answer.status, answer.body
        );
        let ids = listed_ids(&answer.body);
        assert!(
            ids.len() <= 1,
            "page {page}: expected at most one row, got {:?}",
            answer.body
        );
        walked.extend(ids);
        token = answer
            .body
            .get("nextToken")
            .and_then(Value::as_str)
            .map(str::to_string);
        if token.is_none() {
            break;
        }
    }
    assert!(
        token.is_none(),
        "the pages never ran out: last token {token:?}"
    );
    walked.sort();
    assert_eq!(
        walked, expected,
        "walking one row per page expected every run exactly once, got {walked:?}"
    );

    // A token this service never issued, a filter outside the enum the model declares,
    // and a domain nothing is held on.
    let bad_token = list(&dz, &domain, "?nextToken=not-a-token").await;
    assert_eq!(
        (bad_token.status, bad_token.error_code.as_str()),
        (400, "ValidationException"),
        "a token this service never issued expected a 400, got {} {:?}",
        bad_token.status,
        bad_token.body
    );
    let bad_status = list(&dz, &domain, "?status=HALF_DONE").await;
    assert_eq!(
        (bad_status.status, bad_status.error_code.as_str()),
        (400, "ValidationException"),
        "a status outside the enum expected a 400, got {} {:?}",
        bad_status.status,
        bad_status.body
    );
    let denied = list(&dz, "dzd_nosuchdomain0001", "").await;
    assert_eq!(
        (denied.status, denied.error_code.as_str()),
        (403, "AccessDeniedException"),
        "listing in a domain nothing is held on expected a 403, got {} {:?}",
        denied.status,
        denied.body
    );
}
