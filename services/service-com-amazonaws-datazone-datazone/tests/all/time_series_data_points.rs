// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for DataZone time series data points
//! (`PostTimeSeriesDataPoints`, `GetTimeSeriesDataPoint`, `ListTimeSeriesDataPoints`,
//! `DeleteTimeSeriesDataPoints`).
//!
//! Every case drives the service the way a client does — a real `restJson1` request
//! through the router — and uses only the HTTP answer as evidence, so a handler that
//! answered from a hardcoded value instead of from the store would fail here.
//!
//! The rules under test, each asserted over a TABLE of inputs rather than one request:
//!
//! 1. A post imports every form the request listed, mints an id for each, and the series
//!    it stored is what a read of the point, a listing of the form and the asset's own
//!    read report afterwards.
//! 2. A form's type has to be registered: a type the domain holds — including the ones
//!    the service defines in its own `amazon.datazone.` namespace, which every domain is
//!    created holding — or another name in that namespace. Anything else is
//!    refused, and a pinned `typeRevision` has to be a revision of the stored type.
//! 3. A listing of a form runs from the NEWEST data point down, `startedAt`/`endedAt`
//!    select a span of the series inclusive of both bounds, and `maxResults`/`nextToken`
//!    page through that span reporting each point exactly once.
//! 4. Every one of these operations applies to the `ASSET` member of
//!    `TimeSeriesEntityType` alone, and an entity the domain does not hold — never
//!    created, or deleted since — is a miss for all of them.
//! 5. A repeated `clientToken` answers with the points the first post imported; the same
//!    token carrying different forms conflicts with the post it already stands for.
//! 6. Deleting a form removes its series: the form's reads are misses afterwards, every
//!    other form of the entity is untouched, and deleting again is still a success.

use crate::harness::Emulator;
use serde_json::{json, Value};

/// A time series form type the SERVICE defines: a type in the `amazon.datazone.`
/// namespace the model's `FormTypeName` pattern reserves for the service's own types
/// (smithy_query shape="FormTypeName"), which every domain is created holding.
const SERVICE_FORM_TYPE: &str = "amazon.datazone.DataQualityResultFormType";

/// The form type the fixture REGISTERS in its domain, so a post naming it names a stored
/// form type rather than a built-in one.
const STORED_FORM_TYPE: &str = "QualityMetricsForm";

/// `contentSummary`'s modelled `@length` ceiling, max 20000 (smithy_query
/// shape="TimeSeriesDataPointSummaryFormOutput" member="contentSummary"), which is a
/// fraction of what `content` itself admits (max 500000).
const CONTENT_SUMMARY_MAX: usize = 20_000;

/// The instants the window cases are built from: a base epoch second and one offset per
/// data point, so each point of a series carries a distinct instant.
const BASE_INSTANT: i64 = 1_767_225_600;
const OFFSETS: [i64; 5] = [0, 60, 120, 180, 240];

/// A settled domain with a project, one registered form type and one asset — the
/// precondition every case here needs.
struct Fixture {
    domain: String,
    asset: String,
}

impl Fixture {
    /// The collection URI of the asset's time series data points, at `ASSET` scope.
    fn points(&self) -> String {
        self.scoped("ASSET", &self.asset)
    }

    /// The same URI for another entity type or entity identifier, which is how the scope
    /// and miss cases address something else.
    fn scoped(&self, entity_type: &str, entity: &str) -> String {
        format!(
            "/v2/domains/{}/entities/{entity_type}/{entity}/time-series-data-points",
            self.domain
        )
    }
}

async fn fixture(dz: &Emulator, name: &str) -> Fixture {
    let domain = dz.available_domain(name).await;
    let project = dz.project(&domain, "time series owner").await;
    let form_type = dz
        .call(
            "POST",
            &format!("/v2/domains/{domain}/form-types"),
            Some(json!({
                "name": STORED_FORM_TYPE,
                "model": { "smithy": "structure QualityMetricsForm {\n  score: Double\n}" },
                "owningProjectIdentifier": project,
            })),
        )
        .await;
    assert_eq!(
        form_type.status, 201,
        "the fixture's form type: expected 201, got {} {:?}",
        form_type.status, form_type.body
    );
    let asset = dz
        .call(
            "POST",
            &format!("/v2/domains/{domain}/assets"),
            Some(json!({
                "name": "readings",
                "typeIdentifier": "amazon.datazone.RelationalTable",
                "owningProjectIdentifier": project,
            })),
        )
        .await;
    assert_eq!(
        asset.status, 201,
        "the fixture's asset: expected 201, got {} {:?}",
        asset.status, asset.body
    );
    Fixture {
        domain,
        asset: asset.s("id"),
    }
}

/// `DataPointIdentifier`'s modelled pattern, `^[a-zA-Z0-9_-]{0,36}$` (smithy_query
/// shape="DataPointIdentifier").
fn is_data_point_id(id: &str) -> bool {
    (1..=36).contains(&id.len())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// A member of one reported form as an owned string, or `"<absent>"` so an assertion says
/// which member was missing.
fn member(form: &Value, name: &str) -> String {
    form.get(name)
        .and_then(Value::as_str)
        .unwrap_or("<absent>")
        .to_string()
}

/// The epoch-second instant a reported `timestamp` carries: restJson1 puts a plain
/// timestamp on the wire as an epoch-second number.
fn instant(form: &Value) -> i64 {
    form.get("timestamp")
        .and_then(Value::as_f64)
        .map_or(-1, |secs| secs as i64)
}

/// `at` as the `date-time` string a `@httpQuery` timestamp is carried as — the format
/// Smithy defaults a query binding to.
fn query_instant(at: i64) -> String {
    ::aws_smithy_types::DateTime::from_secs(at)
        .fmt(::aws_smithy_types::date_time::Format::DateTime)
        .expect("an epoch second formats as a date-time")
}

/// The `forms` of a post answer, or the `items` of a listing, as `(id, formName)` pairs in
/// the order they were reported.
fn reported(answer: &Value, member_name: &str) -> Vec<(String, String)> {
    answer
        .get(member_name)
        .and_then(Value::as_array)
        .map(|forms| {
            forms
                .iter()
                .map(|form| (member(form, "id"), member(form, "formName")))
                .collect()
        })
        .unwrap_or_default()
}

/// One accepted post. The rows differ along what the rule generalises over: how many
/// forms one request carries, which registered form type each names, whether it pins a
/// `typeRevision`, whether it carries content at all and how long that content is.
struct PostCase {
    label: &'static str,
    forms: Value,
}

fn post_cases() -> Vec<PostCase> {
    vec![
        PostCase {
            label: "one form of a service-defined type",
            forms: json!([{
                "formName": "nightly_quality",
                "typeIdentifier": SERVICE_FORM_TYPE,
                "timestamp": BASE_INSTANT,
                "content": "{\"evaluationsCount\":12}",
            }]),
        },
        PostCase {
            label: "two forms in one request, one of a stored type",
            forms: json!([
                {
                    "formName": "hourly_quality",
                    "typeIdentifier": SERVICE_FORM_TYPE,
                    "timestamp": BASE_INSTANT + 60,
                    "content": "{\"evaluationsCount\":1}",
                },
                {
                    "formName": "metrics",
                    "typeIdentifier": STORED_FORM_TYPE,
                    "timestamp": BASE_INSTANT + 120,
                    "content": "{\"score\":0.5}",
                },
            ]),
        },
        PostCase {
            label: "a stored type pinned to its own revision, and a form with no content",
            forms: json!([
                {
                    "formName": "pinned_metrics",
                    "typeIdentifier": STORED_FORM_TYPE,
                    "typeRevision": "1",
                    "timestamp": BASE_INSTANT + 180,
                    "content": "{\"score\":1}",
                },
                {
                    "formName": "no_content",
                    "typeIdentifier": SERVICE_FORM_TYPE,
                    "timestamp": BASE_INSTANT + 240,
                },
            ]),
        },
        PostCase {
            label: "content longer than a content summary may be",
            forms: json!([{
                "formName": "long_content",
                "typeIdentifier": SERVICE_FORM_TYPE,
                "timestamp": BASE_INSTANT + 300,
                "content": "c".repeat(CONTENT_SUMMARY_MAX + 50),
            }]),
        },
        PostCase {
            label: "two points of ONE form at different instants",
            forms: json!([
                {
                    "formName": "repeated",
                    "typeIdentifier": SERVICE_FORM_TYPE,
                    "timestamp": BASE_INSTANT + 360,
                    "content": "first",
                },
                {
                    "formName": "repeated",
                    "typeIdentifier": SERVICE_FORM_TYPE,
                    "timestamp": BASE_INSTANT + 420,
                    "content": "second",
                },
            ]),
        },
    ]
}

#[tokio::test]
async fn posted_data_points_are_persisted_and_served_by_every_read() {
    let dz = Emulator::new();
    let fx = fixture(&dz, "time-series-post-domain").await;
    let points = fx.points();

    for case in post_cases() {
        let posted = dz
            .call("POST", &points, Some(json!({ "forms": case.forms })))
            .await;
        assert_eq!(
            posted.status, 201,
            "case {:?}: expected 201, got {} {:?}",
            case.label, posted.status, posted.body
        );
        assert_eq!(
            (posted.s("domainId"), posted.s("entityId"), posted.s("entityType")),
            (fx.domain.clone(), fx.asset.clone(), "ASSET".to_string()),
            "case {:?}: the post must report the entity it imported for, got {:?}",
            case.label,
            posted.body
        );
        let asked = case.forms.as_array().expect("a form list").clone();
        let answered = posted
            .body
            .get("forms")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            answered.len(),
            asked.len(),
            "case {:?}: expected one reported form per form posted, got {:?}",
            case.label,
            posted.body
        );

        for (asked_form, answered_form) in asked.iter().zip(answered.iter()) {
            let form_name = member(asked_form, "formName");
            let id = member(answered_form, "id");
            assert!(
                is_data_point_id(&id),
                "case {:?}: form {form_name}: expected a minted id matching ^[a-zA-Z0-9_-]{{1,36}}$, got {id:?}",
                case.label
            );
            // Every member of the imported form is reported as the request set it, and
            // `typeRevision` is filled with the revision the named type is at when the
            // request pinned none.
            let expected_revision = member(asked_form, "typeRevision");
            let expected_revision = if expected_revision == "<absent>" {
                "1".to_string()
            } else {
                expected_revision
            };
            assert_eq!(
                (
                    member(answered_form, "formName"),
                    member(answered_form, "typeIdentifier"),
                    member(answered_form, "typeRevision"),
                    instant(answered_form),
                    member(answered_form, "content"),
                ),
                (
                    form_name.clone(),
                    member(asked_form, "typeIdentifier"),
                    expected_revision,
                    instant(asked_form),
                    member(asked_form, "content"),
                ),
                "case {:?}: form {form_name}: the post must report the form it stored, got {answered_form:?}",
                case.label
            );

            // The ROUND TRIP: the point reads back by its own id, under its own form.
            let got = dz
                .call("GET", &format!("{points}/{id}?formName={form_name}"), None)
                .await;
            assert_eq!(
                got.status, 200,
                "case {:?}: reading point {id} of form {form_name}: expected 200, got {} {:?}",
                case.label, got.status, got.body
            );
            assert_eq!(
                (
                    got.s("domainId"),
                    got.s("entityId"),
                    got.s("entityType"),
                    got.s("formName")
                ),
                (
                    fx.domain.clone(),
                    fx.asset.clone(),
                    "ASSET".to_string(),
                    form_name.clone()
                ),
                "case {:?}: the read must report the address it was asked about, got {:?}",
                case.label,
                got.body
            );
            let form = got.body.get("form").cloned().unwrap_or(Value::Null);
            assert_eq!(
                (
                    member(&form, "id"),
                    member(&form, "formName"),
                    instant(&form),
                    member(&form, "content"),
                ),
                (
                    id.clone(),
                    form_name.clone(),
                    instant(asked_form),
                    member(asked_form, "content"),
                ),
                "case {:?}: the read must serve the stored point, got {form:?}",
                case.label
            );

            // And the listing of that form reports it, with the content SUMMARISED to
            // what the member admits.
            let listed = dz
                .call("GET", &format!("{points}?formName={form_name}"), None)
                .await;
            assert_eq!(
                listed.status, 200,
                "case {:?}: listing form {form_name}: expected 200, got {} {:?}",
                case.label, listed.status, listed.body
            );
            let items = listed
                .body
                .get("items")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let item = items
                .iter()
                .find(|item| member(item, "id") == id)
                .unwrap_or_else(|| {
                    panic!(
                        "case {:?}: the listing of form {form_name} must report point {id}, got {items:?}",
                        case.label
                    )
                });
            let expected_summary = match asked_form.get("content").and_then(Value::as_str) {
                Some(content) if content.len() > CONTENT_SUMMARY_MAX => {
                    content[..CONTENT_SUMMARY_MAX].to_string()
                }
                Some(content) => content.to_string(),
                None => "<absent>".to_string(),
            };
            assert_eq!(
                member(item, "contentSummary"),
                expected_summary,
                "case {:?}: form {form_name}: the summary must be the stored content within its own length, got {} characters",
                case.label,
                member(item, "contentSummary").len()
            );
        }
    }
}

/// One form type reference a post can name, and whether it is one the service accepts.
struct FormTypeCase {
    label: &'static str,
    type_identifier: String,
    type_revision: Option<&'static str>,
    /// `None` when the post must be accepted, else the wire error code it is refused
    /// with.
    expect_error: Option<&'static str>,
}

fn form_type_cases() -> Vec<FormTypeCase> {
    vec![
        FormTypeCase {
            label: "a form type the domain holds",
            type_identifier: STORED_FORM_TYPE.to_string(),
            type_revision: None,
            expect_error: None,
        },
        FormTypeCase {
            label: "a form type the domain holds, pinned to the revision it is at",
            type_identifier: STORED_FORM_TYPE.to_string(),
            type_revision: Some("1"),
            expect_error: None,
        },
        FormTypeCase {
            label: "a form type the SERVICE defines, which every domain is created holding",
            type_identifier: SERVICE_FORM_TYPE.to_string(),
            type_revision: None,
            expect_error: None,
        },
        FormTypeCase {
            label: "another name in the service's namespace, pinned to a revision of its own",
            type_identifier: "amazon.datazone.MetricsForm".to_string(),
            type_revision: Some("3"),
            expect_error: None,
        },
        FormTypeCase {
            label: "a name no form type of the domain has",
            type_identifier: "NeverRegisteredForm".to_string(),
            type_revision: None,
            expect_error: Some("ValidationException"),
        },
        FormTypeCase {
            label: "a qualified name in a namespace that is not the service's own",
            type_identifier: "com.example.NeverRegisteredForm".to_string(),
            type_revision: None,
            expect_error: Some("ValidationException"),
        },
        FormTypeCase {
            label: "a stored form type pinned to a revision it does not have",
            type_identifier: STORED_FORM_TYPE.to_string(),
            type_revision: Some("9"),
            expect_error: Some("ValidationException"),
        },
    ]
}

#[tokio::test]
async fn a_form_type_that_is_not_registered_is_refused() {
    let dz = Emulator::new();
    let fx = fixture(&dz, "time-series-form-type-domain").await;
    let points = fx.points();

    for (index, case) in form_type_cases().into_iter().enumerate() {
        let form_name = format!("form_type_case_{index}");
        let mut form = json!({
            "formName": form_name,
            "typeIdentifier": case.type_identifier,
            "timestamp": BASE_INSTANT,
            "content": "{}",
        });
        if let Some(revision) = case.type_revision {
            form["typeRevision"] = json!(revision);
        }
        let posted = dz
            .call("POST", &points, Some(json!({ "forms": [form] })))
            .await;
        match case.expect_error {
            None => {
                assert_eq!(
                    posted.status, 201,
                    "case {:?}: expected 201, got {} {:?}",
                    case.label, posted.status, posted.body
                );
                // A type the service defines carries no stored revision, so a request
                // that pins none is bound to the first revision.
                assert_eq!(
                    posted
                        .body
                        .get("forms")
                        .and_then(Value::as_array)
                        .and_then(|forms| forms.first())
                        .map(|form| member(form, "typeRevision")),
                    Some(case.type_revision.unwrap_or("1").to_string()),
                    "case {:?}: unexpected typeRevision, got {:?}",
                    case.label,
                    posted.body
                );
            }
            Some(code) => {
                assert_eq!(
                    (posted.status, posted.error_code.as_str()),
                    (400, code),
                    "case {:?}: expected a 400 {code}, got {} {:?}",
                    case.label,
                    posted.status,
                    posted.body
                );
                // Nothing was imported: the refused form's own listing is a miss, so no
                // series came into being for it.
                let listed = dz
                    .call("GET", &format!("{points}?formName={form_name}"), None)
                    .await;
                assert_eq!(
                    (listed.status, listed.error_code.as_str()),
                    (404, "ResourceNotFoundException"),
                    "case {:?}: a refused post must import nothing, got {} {:?}",
                    case.label,
                    listed.status,
                    listed.body
                );
            }
        }
    }

    // The refusal names the form type the way this service names one in its dependency
    // graph, and says it is not registered in the domain the lookup was made in.
    let posted = dz
        .call(
            "POST",
            &points,
            Some(json!({ "forms": [{
                "formName": "unregistered",
                "typeIdentifier": "NeverRegisteredForm",
                "timestamp": BASE_INSTANT,
            }] })),
        )
        .await;
    assert_eq!(
        posted.s("message"),
        format!(
            "Type Form#{}#NeverRegisteredForm is not registered",
            fx.domain
        ),
        "the refusal must name the form type and the domain, got {:?}",
        posted.body
    );
}

/// One `startedAt`/`endedAt` window, as offsets from [`BASE_INSTANT`], and which of the
/// series' points it selects — newest first.
struct WindowCase {
    label: &'static str,
    started_at: Option<i64>,
    ended_at: Option<i64>,
    /// Indices into [`OFFSETS`], in the order the listing must report them.
    expect: Vec<usize>,
}

fn window_cases() -> Vec<WindowCase> {
    vec![
        WindowCase {
            label: "no bounds at all: the whole series, newest first",
            started_at: None,
            ended_at: None,
            expect: vec![4, 3, 2, 1, 0],
        },
        WindowCase {
            label: "a start only, on a point's own instant",
            started_at: Some(OFFSETS[2]),
            ended_at: None,
            expect: vec![4, 3, 2],
        },
        WindowCase {
            label: "an end only, on a point's own instant",
            started_at: None,
            ended_at: Some(OFFSETS[2]),
            expect: vec![2, 1, 0],
        },
        WindowCase {
            label: "both bounds, each between two points",
            started_at: Some(OFFSETS[1] - 1),
            ended_at: Some(OFFSETS[3] + 1),
            expect: vec![3, 2, 1],
        },
        WindowCase {
            label: "a window of one instant",
            started_at: Some(OFFSETS[1]),
            ended_at: Some(OFFSETS[1]),
            expect: vec![1],
        },
        WindowCase {
            label: "a window entirely after the series",
            started_at: Some(OFFSETS[4] + 1),
            ended_at: None,
            expect: vec![],
        },
        WindowCase {
            label: "a window entirely before the series",
            started_at: None,
            ended_at: Some(OFFSETS[0] - 1),
            expect: vec![],
        },
        WindowCase {
            label: "a window whose end precedes its start",
            started_at: Some(OFFSETS[3]),
            ended_at: Some(OFFSETS[1]),
            expect: vec![],
        },
    ]
}

#[tokio::test]
async fn a_listing_selects_a_window_of_the_series_newest_first() {
    let dz = Emulator::new();
    let fx = fixture(&dz, "time-series-window-domain").await;
    let points = fx.points();
    let form_name = "windowed";

    let posted = dz
        .call(
            "POST",
            &points,
            Some(json!({
                "forms": OFFSETS
                    .iter()
                    .map(|offset| json!({
                        "formName": form_name,
                        "typeIdentifier": SERVICE_FORM_TYPE,
                        "timestamp": BASE_INSTANT + offset,
                        "content": format!("{{\"evaluationsCount\":{offset}}}"),
                    }))
                    .collect::<Vec<Value>>(),
            })),
        )
        .await;
    assert_eq!(
        posted.status, 201,
        "posting the window fixture: expected 201, got {} {:?}",
        posted.status, posted.body
    );
    // The ids of the series, in the order they were posted — oldest first.
    let ids: Vec<String> = reported(&posted.body, "forms")
        .into_iter()
        .map(|(id, _)| id)
        .collect();
    assert_eq!(
        ids.len(),
        OFFSETS.len(),
        "the window fixture must import one point per instant, got {:?}",
        posted.body
    );

    for case in window_cases() {
        let mut uri = format!("{points}?formName={form_name}");
        if let Some(offset) = case.started_at {
            uri.push_str(&format!("&startedAt={}", query_instant(BASE_INSTANT + offset)));
        }
        if let Some(offset) = case.ended_at {
            uri.push_str(&format!("&endedAt={}", query_instant(BASE_INSTANT + offset)));
        }
        let listed = dz.call("GET", &uri, None).await;
        assert_eq!(
            listed.status, 200,
            "case {:?}: expected 200, got {} {:?}",
            case.label, listed.status, listed.body
        );
        let got: Vec<String> = reported(&listed.body, "items")
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        let want: Vec<String> = case.expect.iter().map(|index| ids[*index].clone()).collect();
        assert_eq!(
            got, want,
            "case {:?}: expected the points {:?} newest first, got {:?}",
            case.label, case.expect, listed.body
        );
        assert!(
            listed.body.get("nextToken").is_none(),
            "case {:?}: a page that reported the whole window must hand back no token, got {:?}",
            case.label,
            listed.body
        );
    }
}

#[tokio::test]
async fn pages_of_a_series_report_every_point_once_newest_first() {
    let dz = Emulator::new();
    let fx = fixture(&dz, "time-series-paging-domain").await;
    let points = fx.points();
    let form_name = "paged";

    let posted = dz
        .call(
            "POST",
            &points,
            Some(json!({
                "forms": OFFSETS
                    .iter()
                    .map(|offset| json!({
                        "formName": form_name,
                        "typeIdentifier": SERVICE_FORM_TYPE,
                        "timestamp": BASE_INSTANT + offset,
                    }))
                    .collect::<Vec<Value>>(),
            })),
        )
        .await;
    assert_eq!(
        posted.status, 201,
        "posting the paging fixture: expected 201, got {} {:?}",
        posted.status, posted.body
    );
    let newest_first: Vec<String> = reported(&posted.body, "forms")
        .into_iter()
        .map(|(id, _)| id)
        .rev()
        .collect();

    // Every page size from one point to one past the series' length: the pages of a size
    // are the series cut into runs of that size, with a token exactly while more remains.
    for page_size in 1..=OFFSETS.len() + 1 {
        let mut walked: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        let mut pages = 0;
        loop {
            let mut uri = format!("{points}?formName={form_name}&maxResults={page_size}");
            if let Some(cursor) = &token {
                uri.push_str(&format!("&nextToken={cursor}"));
            }
            let listed = dz.call("GET", &uri, None).await;
            assert_eq!(
                listed.status, 200,
                "page size {page_size}, page {pages}: expected 200, got {} {:?}",
                listed.status, listed.body
            );
            let page: Vec<String> = reported(&listed.body, "items")
                .into_iter()
                .map(|(id, _)| id)
                .collect();
            assert!(
                page.len() <= page_size,
                "page size {page_size}, page {pages}: a page must hold at most {page_size} points, got {:?}",
                listed.body
            );
            walked.extend(page);
            pages += 1;
            assert!(
                pages <= OFFSETS.len() + 1,
                "page size {page_size}: the walk must end within {} pages, got {walked:?}",
                OFFSETS.len() + 1
            );
            match listed.body.get("nextToken").and_then(Value::as_str) {
                Some(cursor) => token = Some(cursor.to_string()),
                None => break,
            }
        }
        assert_eq!(
            walked, newest_first,
            "page size {page_size}: the pages together must be the series newest first"
        );
    }

    // A token this service never issued is refused, rather than taken as the start of the
    // series.
    let refused = dz
        .call(
            "GET",
            &format!("{points}?formName={form_name}&nextToken=not-a-token"),
            None,
        )
        .await;
    assert_eq!(
        (refused.status, refused.error_code.as_str()),
        (400, "ValidationException"),
        "an unissued nextToken must be refused, got {} {:?}",
        refused.status,
        refused.body
    );
}

#[tokio::test]
async fn every_time_series_operation_applies_to_asset_scope_only() {
    let dz = Emulator::new();
    let fx = fixture(&dz, "time-series-scope-domain").await;
    let points = fx.points();

    // One point to address, so no case can be refused for want of a stored point.
    let posted = dz
        .call(
            "POST",
            &points,
            Some(json!({ "forms": [{
                "formName": "scoped",
                "typeIdentifier": SERVICE_FORM_TYPE,
                "timestamp": BASE_INSTANT,
            }] })),
        )
        .await;
    assert_eq!(
        posted.status, 201,
        "posting the scope fixture: expected 201, got {} {:?}",
        posted.status, posted.body
    );
    let point = reported(&posted.body, "forms")
        .first()
        .map(|(id, _)| id.clone())
        .expect("the posted point's id");

    // A listing is the catalog's record of an entity, never where a series lives, so each
    // of these operations refuses it by name.
    let listing_scope = fx.scoped("LISTING", &fx.asset);
    let cases: Vec<(&str, &str, String, Option<Value>)> = vec![
        (
            "PostTimeSeriesDataPoints",
            "POST",
            listing_scope.clone(),
            Some(json!({ "forms": [{
                "formName": "scoped",
                "typeIdentifier": SERVICE_FORM_TYPE,
                "timestamp": BASE_INSTANT,
            }] })),
        ),
        (
            "GetTimeSeriesDataPoint",
            "GET",
            format!("{listing_scope}/{point}?formName=scoped"),
            None,
        ),
        (
            "ListTimeSeriesDataPoints",
            "GET",
            format!("{listing_scope}?formName=scoped"),
            None,
        ),
        (
            "DeleteTimeSeriesDataPoints",
            "DELETE",
            format!("{listing_scope}?formName=scoped"),
            None,
        ),
    ];
    for (operation, method, uri, body) in cases {
        let answer = dz.call(method, &uri, body).await;
        assert_eq!(
            (answer.status, answer.error_code.as_str(), answer.s("message")),
            (
                400,
                "ValidationException",
                format!("{operation} can only apply to scope=ASSET.")
            ),
            "{operation} at LISTING scope: expected a 400 naming the scope it applies to, got {} {:?}",
            answer.status,
            answer.body
        );
    }

    // The ASSET-scoped series is untouched by the refusals above.
    let listed = dz
        .call("GET", &format!("{points}?formName=scoped"), None)
        .await;
    assert_eq!(
        reported(&listed.body, "items")
            .into_iter()
            .map(|(id, _)| id)
            .collect::<Vec<String>>(),
        vec![point],
        "the refused calls must leave the stored series as it was, got {:?}",
        listed.body
    );
}

#[tokio::test]
async fn an_entity_the_domain_does_not_hold_is_a_miss() {
    let dz = Emulator::new();
    let fx = fixture(&dz, "time-series-entity-domain").await;

    // A second asset, deleted again, so one row addresses an entity that was there and is
    // not any more and the other an identifier that never named one.
    let project = dz.project(&fx.domain, "second owner").await;
    let created = dz
        .call(
            "POST",
            &format!("/v2/domains/{}/assets", fx.domain),
            Some(json!({
                "name": "gone",
                "typeIdentifier": "amazon.datazone.RelationalTable",
                "owningProjectIdentifier": project,
            })),
        )
        .await;
    assert_eq!(
        created.status, 201,
        "creating the asset to delete: expected 201, got {} {:?}",
        created.status, created.body
    );
    let deleted_asset = created.s("id");
    let deleted = dz
        .call(
            "DELETE",
            &format!("/v2/domains/{}/assets/{deleted_asset}", fx.domain),
            None,
        )
        .await;
    assert_eq!(
        deleted.status, 204,
        "deleting that asset: expected 204, got {} {:?}",
        deleted.status, deleted.body
    );

    for (label, entity) in [
        ("an identifier that never named an asset", "neverAnAsset0001"),
        ("an asset a delete has removed", deleted_asset.as_str()),
    ] {
        let uri = fx.scoped("ASSET", entity);
        let cases: Vec<(&str, &str, String, Option<Value>)> = vec![
            (
                "PostTimeSeriesDataPoints",
                "POST",
                uri.clone(),
                Some(json!({ "forms": [{
                    "formName": "missing_entity",
                    "typeIdentifier": SERVICE_FORM_TYPE,
                    "timestamp": BASE_INSTANT,
                }] })),
            ),
            (
                "GetTimeSeriesDataPoint",
                "GET",
                format!("{uri}/anyPoint0001?formName=missing_entity"),
                None,
            ),
            (
                "ListTimeSeriesDataPoints",
                "GET",
                format!("{uri}?formName=missing_entity"),
                None,
            ),
            (
                "DeleteTimeSeriesDataPoints",
                "DELETE",
                format!("{uri}?formName=missing_entity"),
                None,
            ),
        ];
        for (operation, method, request_uri, body) in cases {
            let answer = dz.call(method, &request_uri, body).await;
            assert_eq!(
                (answer.status, answer.error_code.as_str(), answer.s("message")),
                (
                    404,
                    "ResourceNotFoundException",
                    "Requested asset cannot be found in domain".to_string()
                ),
                "{operation} against {label}: expected a 404 naming the entity kind, got {} {:?}",
                answer.status,
                answer.body
            );
        }
    }
}

#[tokio::test]
async fn a_repeated_client_token_answers_the_post_it_already_stands_for() {
    let dz = Emulator::new();
    let fx = fixture(&dz, "time-series-token-domain").await;
    let points = fx.points();
    let token = "sim-token-0001";
    let forms = json!([
        {
            "formName": "token_form",
            "typeIdentifier": SERVICE_FORM_TYPE,
            "timestamp": BASE_INSTANT,
            "content": "{\"evaluationsCount\":1}",
        },
        {
            "formName": "token_form",
            "typeIdentifier": SERVICE_FORM_TYPE,
            "timestamp": BASE_INSTANT + 60,
            "content": "{\"evaluationsCount\":2}",
        },
    ]);

    let first = dz
        .call(
            "POST",
            &points,
            Some(json!({ "forms": forms, "clientToken": token })),
        )
        .await;
    assert_eq!(
        first.status, 201,
        "the first post: expected 201, got {} {:?}",
        first.status, first.body
    );
    let imported = reported(&first.body, "forms");

    // The SAME request again: the points the first one imported, in the same order, and
    // no second copy of them.
    let replayed = dz
        .call(
            "POST",
            &points,
            Some(json!({ "forms": forms, "clientToken": token })),
        )
        .await;
    assert_eq!(
        replayed.status, 201,
        "the replayed post: expected 201, got {} {:?}",
        replayed.status, replayed.body
    );
    assert_eq!(
        reported(&replayed.body, "forms"),
        imported,
        "a replay must answer with the points the first post imported, got {:?}",
        replayed.body
    );
    let listed = dz
        .call("GET", &format!("{points}?formName=token_form"), None)
        .await;
    assert_eq!(
        reported(&listed.body, "items").len(),
        imported.len(),
        "a replay must import nothing further, got {:?}",
        listed.body
    );

    // The same token carrying a DIFFERENT request conflicts with the post it already
    // stands for. The rows differ along what makes a request different: the content, the
    // instant, the number of forms, and the form a point belongs to.
    let variants: Vec<(&str, Value)> = vec![
        (
            "one form's content changed",
            json!([
                {
                    "formName": "token_form",
                    "typeIdentifier": SERVICE_FORM_TYPE,
                    "timestamp": BASE_INSTANT,
                    "content": "{\"evaluationsCount\":9}",
                },
                {
                    "formName": "token_form",
                    "typeIdentifier": SERVICE_FORM_TYPE,
                    "timestamp": BASE_INSTANT + 60,
                    "content": "{\"evaluationsCount\":2}",
                },
            ]),
        ),
        (
            "one form's instant changed",
            json!([
                {
                    "formName": "token_form",
                    "typeIdentifier": SERVICE_FORM_TYPE,
                    "timestamp": BASE_INSTANT + 1,
                    "content": "{\"evaluationsCount\":1}",
                },
                {
                    "formName": "token_form",
                    "typeIdentifier": SERVICE_FORM_TYPE,
                    "timestamp": BASE_INSTANT + 60,
                    "content": "{\"evaluationsCount\":2}",
                },
            ]),
        ),
        (
            "a form dropped",
            json!([{
                "formName": "token_form",
                "typeIdentifier": SERVICE_FORM_TYPE,
                "timestamp": BASE_INSTANT,
                "content": "{\"evaluationsCount\":1}",
            }]),
        ),
        (
            "the same points under another form name",
            json!([
                {
                    "formName": "other_form",
                    "typeIdentifier": SERVICE_FORM_TYPE,
                    "timestamp": BASE_INSTANT,
                    "content": "{\"evaluationsCount\":1}",
                },
                {
                    "formName": "other_form",
                    "typeIdentifier": SERVICE_FORM_TYPE,
                    "timestamp": BASE_INSTANT + 60,
                    "content": "{\"evaluationsCount\":2}",
                },
            ]),
        ),
    ];
    for (label, variant) in variants {
        let answer = dz
            .call(
                "POST",
                &points,
                Some(json!({ "forms": variant, "clientToken": token })),
            )
            .await;
        assert_eq!(
            (answer.status, answer.error_code.as_str(), answer.s("message")),
            (
                409,
                "ConflictException",
                "Not fully identical request".to_string()
            ),
            "case {label:?}: expected a 409 for a token that stands for another request, got {} {:?}",
            answer.status,
            answer.body
        );
    }

    // Another token is another request, so it imports points of its own.
    let other = dz
        .call(
            "POST",
            &points,
            Some(json!({ "forms": forms, "clientToken": "sim-token-0002" })),
        )
        .await;
    assert_eq!(
        other.status, 201,
        "a post under another token: expected 201, got {} {:?}",
        other.status, other.body
    );
    let fresh = reported(&other.body, "forms");
    assert!(
        fresh.iter().all(|point| !imported.contains(point)),
        "another token must import points of its own, got {fresh:?} against {imported:?}"
    );
}

#[tokio::test]
async fn deleting_a_form_removes_its_series_and_leaves_the_others() {
    let dz = Emulator::new();
    let fx = fixture(&dz, "time-series-delete-domain").await;
    let points = fx.points();

    let posted = dz
        .call(
            "POST",
            &points,
            Some(json!({ "forms": [
                {
                    "formName": "deleted_form",
                    "typeIdentifier": SERVICE_FORM_TYPE,
                    "timestamp": BASE_INSTANT,
                    "content": "{\"evaluationsCount\":1}",
                },
                {
                    "formName": "deleted_form",
                    "typeIdentifier": SERVICE_FORM_TYPE,
                    "timestamp": BASE_INSTANT + 60,
                    "content": "{\"evaluationsCount\":2}",
                },
                {
                    "formName": "kept_form",
                    "typeIdentifier": STORED_FORM_TYPE,
                    "timestamp": BASE_INSTANT + 120,
                    "content": "{\"score\":1}",
                },
            ] })),
        )
        .await;
    assert_eq!(
        posted.status, 201,
        "posting the delete fixture: expected 201, got {} {:?}",
        posted.status, posted.body
    );
    let imported = reported(&posted.body, "forms");
    let doomed: Vec<String> = imported
        .iter()
        .filter(|(_, form)| form == "deleted_form")
        .map(|(id, _)| id.clone())
        .collect();
    let kept = imported
        .iter()
        .find(|(_, form)| form == "kept_form")
        .map(|(id, _)| id.clone())
        .expect("the kept form's point");

    // The asset's own read reports the LATEST point of every form it has a series for.
    let asset_before = dz
        .call("GET", &format!("/v2/domains/{}/assets/{}", fx.domain, fx.asset), None)
        .await;
    assert_eq!(
        reported(&asset_before.body, "latestTimeSeriesDataPointFormsOutput"),
        vec![
            (doomed[1].clone(), "deleted_form".to_string()),
            (kept.clone(), "kept_form".to_string()),
        ],
        "the asset read must report the latest point of each form, got {:?}",
        asset_before.body
    );

    // Deleting the form takes every data point of it, twice over: the second delete finds
    // the form already gone and is still a success.
    for attempt in 1..=2 {
        let answer = dz
            .call("DELETE", &format!("{points}?formName=deleted_form"), None)
            .await;
        assert_eq!(
            answer.status, 204,
            "delete attempt {attempt}: expected 204, got {} {:?}",
            answer.status, answer.body
        );
    }

    // Every read of the deleted form is a miss, naming the form and the entity.
    let listed = dz
        .call("GET", &format!("{points}?formName=deleted_form"), None)
        .await;
    assert_eq!(
        (listed.status, listed.error_code.as_str(), listed.s("message")),
        (
            404,
            "ResourceNotFoundException",
            format!(
                "The given formName=deleted_form not exist under entityId={}.",
                fx.asset
            )
        ),
        "listing a deleted form: expected a 404 naming the form and the entity, got {} {:?}",
        listed.status,
        listed.body
    );
    for point in &doomed {
        let got = dz
            .call(
                "GET",
                &format!("{points}/{point}?formName=deleted_form"),
                None,
            )
            .await;
        assert_eq!(
            (got.status, got.error_code.as_str(), got.s("message")),
            (
                404,
                "ResourceNotFoundException",
                format!(
                    "The given dataPoint={point} not found with entityId={} and formName=deleted_form.",
                    fx.asset
                )
            ),
            "reading a deleted point: expected a 404 naming the whole address, got {} {:?}",
            got.status,
            got.body
        );
    }

    // The other form's series is untouched, and so is what the asset reports about it.
    let kept_listing = dz
        .call("GET", &format!("{points}?formName=kept_form"), None)
        .await;
    assert_eq!(
        reported(&kept_listing.body, "items"),
        vec![(kept.clone(), "kept_form".to_string())],
        "deleting one form must leave another alone, got {:?}",
        kept_listing.body
    );
    let asset_after = dz
        .call("GET", &format!("/v2/domains/{}/assets/{}", fx.domain, fx.asset), None)
        .await;
    assert_eq!(
        reported(&asset_after.body, "latestTimeSeriesDataPointFormsOutput"),
        vec![(kept, "kept_form".to_string())],
        "the asset read must report only the forms it still has a series for, got {:?}",
        asset_after.body
    );

    // A point of one form is not addressable through another form's series.
    let crossed = dz
        .call("GET", &format!("{points}/{}?formName=kept_form", doomed[0]), None)
        .await;
    assert_eq!(
        (crossed.status, crossed.error_code.as_str()),
        (404, "ResourceNotFoundException"),
        "a point addressed under another form must be a miss, got {} {:?}",
        crossed.status,
        crossed.body
    );
}

#[tokio::test]
async fn an_asset_with_no_series_reports_no_latest_forms() {
    let dz = Emulator::new();
    let fx = fixture(&dz, "time-series-asset-read-domain").await;

    let asset = dz
        .call("GET", &format!("/v2/domains/{}/assets/{}", fx.domain, fx.asset), None)
        .await;
    assert_eq!(
        asset.status, 200,
        "reading the asset: expected 200, got {} {:?}",
        asset.status, asset.body
    );
    assert!(
        asset
            .body
            .get("latestTimeSeriesDataPointFormsOutput")
            .is_none(),
        "an asset nothing was imported for must omit the member, got {:?}",
        asset.body
    );

    // And a listing of any form of it is a miss: a form comes into being with the points
    // imported under it.
    let listed = dz
        .call("GET", &format!("{}?formName=never_posted", fx.points()), None)
        .await;
    assert_eq!(
        (listed.status, listed.error_code.as_str(), listed.s("message")),
        (
            404,
            "ResourceNotFoundException",
            format!(
                "The given formName=never_posted not exist under entityId={}.",
                fx.asset
            )
        ),
        "listing a form nothing was imported under: expected a 404, got {} {:?}",
        listed.status,
        listed.body
    );
}
