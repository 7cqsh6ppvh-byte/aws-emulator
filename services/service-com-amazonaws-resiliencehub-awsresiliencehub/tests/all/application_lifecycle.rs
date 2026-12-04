// SPDX-License-Identifier: CC0-1.0

//! The Resilience Hub application + resiliency-policy lifecycle, end to end over HTTP.
//!
//! Every case drives the real wire path — `MultiServiceRouter::dispatch` with a
//! restJson1 request — and asserts the response BODY, not just the status. The rule
//! under test is: every one of these operations computes its answer from the single
//! shared store, so a write is observable by a later read and a read is observable by
//! nobody.
//!
//! The metrics export task at the end of this file is held to the same rule: what
//! `StartMetricsExport` recorded is what `DescribeMetricsExport` reports, including
//! the task's clock and — for an emulator with no object store beside this service,
//! where no export can be written — the terminal `Failed` and the reason for it. The
//! half of that rule that needs an object store to write INTO lives in
//! `core/router/tests/all/resiliencehub_metrics_export_into_a_bucket.rs`, because a
//! single-service router has no Amazon S3 to export to.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_resiliencehub_awsresiliencehub::ops::types::{
    APP_ASSESSMENT_SCHEDULE_TYPE_VALUES, DATA_LOCATION_CONSTRAINT_VALUES, EVENT_TYPE_VALUES,
    PERMISSION_MODEL_TYPE_VALUES, RESILIENCY_POLICY_TIER_VALUES,
};
use service_com_amazonaws_resiliencehub_awsresiliencehub::state::{
    ComAmazonawsResiliencehubAwsresiliencehubState, MAX_APPS, MAX_IDEMPOTENCY_TOKENS,
    MAX_RESILIENCY_POLICIES,
};
use service_com_amazonaws_resiliencehub_awsresiliencehub::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

/// The region every request below signs for, so the ARNs the emulator mints are
/// predictable.
pub(crate) const REGION: &str = "us-east-1";

/// The account segment of every emulated ARN (`engine::EMULATOR_ACCOUNT_ID`).
pub(crate) const ACCOUNT: &str = "000000000000";

/// An emulator holding only this service, over one shared engine.
pub(crate) fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // These requests carry an unverifiable placeholder signature: this suite tests
    // the operations, not SigV4.
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(engine));
    router
}

/// What a dispatched request answered.
#[derive(Debug)]
pub(crate) struct Reply {
    pub(crate) status: u16,
    /// The restJson1 error shape name, from `x-amzn-errortype`; empty on success.
    pub(crate) error_code: String,
    pub(crate) body: Value,
}

impl Reply {
    /// The response body, asserting the call succeeded.
    pub(crate) fn ok(&self, case: &str) -> &Value {
        assert_eq!(
            self.status, 200,
            "case {case:?}: expected HTTP 200, got {} {:?} {:?}",
            self.status, self.error_code, self.body
        );
        &self.body
    }

    /// Assert the call was refused with `status` and `code`.
    pub(crate) fn refused(&self, case: &str, status: u16, code: &str) {
        assert_eq!(
            (self.status, self.error_code.as_str()),
            (status, code),
            "case {case:?}: expected HTTP {status} {code}, got {} {:?} {:?}",
            self.status,
            self.error_code,
            self.body
        );
    }
}

/// Dispatch one request through the router, exactly as the server front door does,
/// signed for `signing_region` (the SigV4 credential scope the service reads to
/// choose the region of the ARNs it mints).
async fn call(
    router: &MultiServiceRouter,
    signing_region: &str,
    method: &str,
    target: &str,
    body: Option<&Value>,
) -> Reply {
    let payload = body.map_or_else(Vec::new, |b| serde_json::to_vec(b).expect("serializable body"));
    let mut builder = http::Request::builder()
        .method(method)
        .uri(format!("https://resiliencehub.{REGION}.amazonaws.com{target}"))
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{signing_region}/resiliencehub/\
                 aws4_request, SignedHeaders=host, Signature=00"
            ),
        );
    if body.is_some() {
        builder = builder.header("content-type", "application/json");
    }
    let request = builder
        .body(bytes::Bytes::from(payload))
        .expect("a well-formed request");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let error_code = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let raw = response.into_body();
    let body = if raw.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&raw).unwrap_or_else(|_| json!({"raw": String::from_utf8_lossy(&raw)}))
    };
    Reply {
        status,
        error_code,
        body,
    }
}

pub(crate) async fn post(router: &MultiServiceRouter, path: &str, body: &Value) -> Reply {
    call(router, REGION, "POST", path, Some(body)).await
}

pub(crate) async fn get(router: &MultiServiceRouter, target: &str) -> Reply {
    call(router, REGION, "GET", target, None).await
}

/// A DELETE request with no body, which is how the model binds `UntagResource`.
pub(crate) async fn delete(router: &MultiServiceRouter, target: &str) -> Reply {
    call(router, REGION, "DELETE", target, None).await
}

/// The failure types every resiliency policy has to state an objective for, as the
/// modelled `DisruptionType` enum names them: the application (`Software`),
/// infrastructure (`Hardware`) and Availability Zone objectives. `Region`, the
/// fourth value that enum carries, is the multi-Region objective a policy states
/// only when it has one.
const REQUIRED_DISRUPTIONS: [&str; 3] = ["Software", "Hardware", "AZ"];

/// The `policy` map a suite that is not about the disruption set itself submits:
/// an objective for each failure type a resiliency policy has to state — the
/// application (`Software`), infrastructure (`Hardware`) and Availability Zone
/// objectives the service requires of every policy — each with `seconds` as its
/// RTO and its RPO.
///
/// The multi-Region objective (`Region`, the fourth value the modelled
/// `DisruptionType` enum carries) is stated only by a policy that has one, so it is
/// not here; a row that is about the disruption set adds it itself.
pub(crate) fn required_objectives(seconds: i64) -> Value {
    json!({
        "Software": {"rtoInSecs": seconds, "rpoInSecs": seconds},
        "Hardware": {"rtoInSecs": seconds, "rpoInSecs": seconds},
        "AZ": {"rtoInSecs": seconds, "rpoInSecs": seconds},
    })
}

/// The sentence this service states when an assessment is asked for at an
/// `appVersion` that addresses no version of the application — written out here as
/// AWS words it, so a suite asserting it does not compare the implementation
/// against itself. The slots are the label the request asked for, the stored
/// application's name and the `appArn` the request carried.
pub(crate) fn invalid_app_version_sentence(
    app_version: &str,
    app_name: &str,
    app_arn: &str,
) -> String {
    format!(
        "Invalid app version {app_version} for App {app_name} ({app_arn}). \
         App version has to be draft or release."
    )
}

/// A resiliency policy to point applications at, and its ARN.
pub(crate) async fn create_a_policy(router: &MultiServiceRouter, policy_name: &str) -> String {
    let reply = post(
        router,
        "/create-resiliency-policy",
        &json!({
            "policyName": policy_name,
            "tier": "Important",
            "policy": required_objectives(3600),
        }),
    )
    .await;
    reply.ok(policy_name)["policy"]["policyArn"]
        .as_str()
        .expect("a minted policyArn")
        .to_string()
}

/// Whether `text` is a canonical 8-4-4-4-12 hex UUID.
fn is_uuid(text: &str) -> bool {
    let groups: Vec<&str> = text.split('-').collect();
    groups.len() == 5
        && [8usize, 4, 4, 4, 12]
            == [
                groups[0].len(),
                groups[1].len(),
                groups[2].len(),
                groups[3].len(),
                groups[4].len(),
            ]
        && groups
            .iter()
            .all(|group| group.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Assert `arn` is `arn:aws:resiliencehub:<region>:<account>:<kind>/<uuid>`.
fn assert_minted_arn(case: &str, arn: &str, kind: &str) {
    assert_minted_arn_in(case, arn, kind, REGION);
}

/// Assert `arn` is `arn:aws:resiliencehub:<region>:<account>:<kind>/<uuid>` for
/// `region`.
fn assert_minted_arn_in(case: &str, arn: &str, kind: &str, region: &str) {
    let prefix = format!("arn:aws:resiliencehub:{region}:{ACCOUNT}:{kind}/");
    let Some(id) = arn.strip_prefix(&prefix) else {
        panic!("case {case:?}: expected an ARN starting {prefix:?}, got {arn:?}");
    };
    assert!(
        is_uuid(id),
        "case {case:?}: expected a UUID resource id, got {id:?} (arn {arn:?})"
    );
}

/// A row of the lifecycle table: an application shape, and the partial update to
/// apply to it.
struct Lifecycle {
    label: &'static str,
    /// The `CreateApp` body, minus the `policyArn` that `references_a_policy` adds.
    create: fn() -> Value,
    references_a_policy: bool,
    /// The `UpdateApp` body, minus `appArn`.
    update: fn() -> Value,
}

/// The lifecycle rule, over a table spanning the optional members of `CreateApp`
/// and of `UpdateApp`: create persists, describe reads back field-for-field, list
/// projects, update mutates only what it names, delete removes.
#[tokio::test]
async fn create_describe_list_update_delete_round_trip_the_stored_application() {
    let router = emulator();
    let policy_arn = create_a_policy(&router, "lifecycle-policy").await;

    let table = [
        Lifecycle {
            label: "only the required name",
            create: || json!({"name": "lc-minimal"}),
            references_a_policy: false,
            update: || json!({"description": "described by the update"}),
        },
        Lifecycle {
            label: "description, one tag, a Daily schedule",
            create: || {
                json!({
                    "name": "lc-daily",
                    "description": "a daily-assessed app",
                    "tags": {"env": "test"},
                    "assessmentSchedule": "Daily",
                })
            },
            references_a_policy: false,
            update: || json!({"assessmentSchedule": "Disabled"}),
        },
        Lifecycle {
            label: "an empty description, three tags and a policy reference",
            create: || {
                json!({
                    "name": "lc_policy-ref",
                    "description": "",
                    "tags": {"a": "1", "b": "2", "c": "3"},
                })
            },
            references_a_policy: true,
            update: || json!({"clearResiliencyPolicyArn": true}),
        },
        Lifecycle {
            label: "an AppRegistry application ARN and an event subscription",
            create: || {
                json!({
                    "name": "lc-events",
                    "awsApplicationArn": format!("arn:aws:resource-groups:{REGION}:{ACCOUNT}:group/demo"),
                    "eventSubscriptions": [{"name": "drift", "eventType": "DriftDetected"}],
                })
            },
            references_a_policy: false,
            update: || json!({"eventSubscriptions": []}),
        },
        Lifecycle {
            label: "a role-based permission model",
            create: || {
                json!({
                    "name": "lc-permissions",
                    "permissionModel": {"type": "RoleBased", "invokerRoleName": "resilience-invoker"},
                })
            },
            references_a_policy: false,
            update: || json!({"permissionModel": {"type": "LegacyIAMUser"}}),
        },
        Lifecycle {
            label: "a policy reference replaced by the update",
            create: || json!({"name": "lc-repoint", "description": "repointed"}),
            references_a_policy: false,
            update: || json!({}),
        },
    ];

    let mut minted: BTreeSet<String> = BTreeSet::new();

    for row in &table {
        let case = row.label;
        let mut create_body = (row.create)();
        if row.references_a_policy {
            create_body
                .as_object_mut()
                .expect("a JSON object")
                .insert("policyArn".to_string(), json!(policy_arn));
        }

        // ---- create ----------------------------------------------------------
        let created = post(&router, "/create-app", &create_body).await;
        let created_app = created.ok(case)["app"].clone();
        let app_arn = created_app["appArn"]
            .as_str()
            .expect("appArn is @required")
            .to_string();
        assert_minted_arn(case, &app_arn, "app");
        assert!(
            minted.insert(app_arn.clone()),
            "case {case:?}: appArn {app_arn:?} was minted twice"
        );
        assert_eq!(
            created_app["status"], json!("Active"),
            "case {case:?}: expected status Active, got {:?}",
            created_app["status"]
        );
        assert_eq!(
            created_app["complianceStatus"], json!("NotAssessed"),
            "case {case:?}: expected complianceStatus NotAssessed, got {:?}",
            created_app["complianceStatus"]
        );
        assert_eq!(
            created_app["driftStatus"], json!("NotChecked"),
            "case {case:?}: expected driftStatus NotChecked, got {:?}",
            created_app["driftStatus"]
        );
        assert_eq!(
            created_app["resiliencyScore"].as_f64(),
            Some(0.0),
            "case {case:?}: expected resiliencyScore 0, got {:?}",
            created_app["resiliencyScore"]
        );
        assert!(
            created_app["creationTime"].is_number(),
            "case {case:?}: expected an epoch-seconds creationTime, got {:?}",
            created_app["creationTime"]
        );
        // Every member the request supplied comes back unchanged.
        for (member, value) in create_body.as_object().expect("a JSON object") {
            if member == "clientToken" {
                continue;
            }
            assert_eq!(
                &created_app[member], value,
                "case {case:?}: expected {member} {value:?}, got {:?}",
                created_app[member]
            );
        }

        // ---- describe reads back exactly what was persisted -------------------
        let described = post(&router, "/describe-app", &json!({"appArn": app_arn})).await;
        assert_eq!(
            described.ok(case)["app"], created_app,
            "case {case:?}: DescribeApp must return what CreateApp persisted, got {:?}",
            described.body["app"]
        );
        // A read changes nothing a later caller sees.
        let described_again = post(&router, "/describe-app", &json!({"appArn": app_arn})).await;
        assert_eq!(
            described_again.ok(case)["app"], created_app,
            "case {case:?}: a second DescribeApp must answer identically, got {:?}",
            described_again.body["app"]
        );

        // ---- list projects the stored application ----------------------------
        let name = created_app["name"].as_str().expect("name is @required");
        let listed = get(&router, &format!("/list-apps?name={name}")).await;
        let summaries = listed.ok(case)["appSummaries"]
            .as_array()
            .expect("appSummaries is @required")
            .clone();
        assert_eq!(
            summaries.len(),
            1,
            "case {case:?}: expected exactly one summary for name {name:?}, got {summaries:?}"
        );
        let summary = &summaries[0];
        for member in [
            "appArn",
            "name",
            "description",
            "creationTime",
            "complianceStatus",
            "resiliencyScore",
            "assessmentSchedule",
            "status",
            "driftStatus",
        ] {
            assert_eq!(
                summary[member], created_app[member],
                "case {case:?}: summary.{member} must project the stored app, got {:?} vs {:?}",
                summary[member], created_app[member]
            );
        }

        // ---- update mutates ONLY the members it names ------------------------
        let mut update_body = (row.update)();
        let update_object = update_body.as_object_mut().expect("a JSON object");
        if row.label == "a policy reference replaced by the update" {
            update_object.insert("policyArn".to_string(), json!(policy_arn));
        }
        let mut expected_app = created_app.clone();
        {
            let expected = expected_app.as_object_mut().expect("a JSON object");
            for (member, value) in update_object.iter() {
                if member == "clearResiliencyPolicyArn" {
                    if value == &json!(true) {
                        expected.remove("policyArn");
                    }
                } else {
                    expected.insert(member.clone(), value.clone());
                }
            }
        }
        update_object.insert("appArn".to_string(), json!(app_arn));

        let updated = post(&router, "/update-app", &update_body).await;
        // The update answers the application RECORD, which reports its own resource
        // identity in the `tags` map as well; the read below reports the tags
        // assigned to the application, which an update never writes.
        let mut expected_on_the_update = expected_app.clone();
        expected_on_the_update["tags"]["resourceArn"] = json!(app_arn);
        assert_eq!(
            updated.ok(case)["app"], expected_on_the_update,
            "case {case:?}: UpdateApp must change only the members it names, got {:?}",
            updated.body["app"]
        );
        let described = post(&router, "/describe-app", &json!({"appArn": app_arn})).await;
        assert_eq!(
            described.ok(case)["app"], expected_app,
            "case {case:?}: DescribeApp must observe the update, got {:?}",
            described.body["app"]
        );

        // ---- delete removes it ----------------------------------------------
        let deleted = post(&router, "/delete-app", &json!({"appArn": app_arn})).await;
        assert_eq!(
            deleted.ok(case)["appArn"], json!(app_arn),
            "case {case:?}: DeleteApp must echo the deleted appArn, got {:?}",
            deleted.body["appArn"]
        );
        post(&router, "/describe-app", &json!({"appArn": app_arn}))
            .await
            .refused(case, 404, "ResourceNotFoundException");
        post(&router, "/delete-app", &json!({"appArn": app_arn}))
            .await
            .refused(case, 404, "ResourceNotFoundException");
        let listed = get(&router, &format!("/list-apps?name={name}")).await;
        assert_eq!(
            listed.ok(case)["appSummaries"],
            json!([]),
            "case {case:?}: a deleted app must not appear in ListApps, got {:?}",
            listed.body["appSummaries"]
        );
        // The name is free again once the app is gone.
        let recreated = post(&router, "/create-app", &json!({"name": name})).await;
        assert_minted_arn(
            case,
            recreated.ok(case)["app"]["appArn"]
                .as_str()
                .expect("appArn is @required"),
            "app",
        );
    }
}

/// `maxResults` is a real page bound and `nextToken` resumes exactly where the
/// previous page stopped, for every page size — including both published bounds.
#[tokio::test]
async fn list_apps_pages_with_every_page_size_and_reverses_on_request() {
    let router = emulator();
    const APPS: usize = 7;
    for index in 0..APPS {
        post(&router, "/create-app", &json!({"name": format!("page-app-{index}")}))
            .await
            .ok("seed");
    }

    let unpaged = get(&router, "/list-apps").await;
    let forward: Vec<String> = unpaged.ok("unpaged")["appSummaries"]
        .as_array()
        .expect("appSummaries is @required")
        .iter()
        .map(|summary| summary["appArn"].as_str().expect("appArn").to_string())
        .collect();
    assert_eq!(
        forward.len(),
        APPS,
        "unpaged: expected all {APPS} apps, got {forward:?}"
    );

    // Both published bounds of `maxResults` (@range 1..100) plus the sizes in
    // between that actually split this set.
    for page_size in [1usize, 2, 3, 6, 7, 100] {
        let case = format!("maxResults={page_size}");
        let mut walked: Vec<String> = Vec::new();
        let mut token: Option<String> = None;
        let mut pages = 0;
        loop {
            let mut target = format!("/list-apps?maxResults={page_size}");
            if let Some(next) = token.as_deref() {
                target.push_str(&format!("&nextToken={next}"));
            }
            let reply = get(&router, &target).await;
            let body = reply.ok(&case);
            let page = body["appSummaries"].as_array().expect("appSummaries").clone();
            assert!(
                page.len() <= page_size,
                "case {case:?}: a page returned {} summaries, more than maxResults",
                page.len()
            );
            walked.extend(
                page.iter()
                    .map(|summary| summary["appArn"].as_str().expect("appArn").to_string()),
            );
            pages += 1;
            assert!(
                pages <= APPS + 1,
                "case {case:?}: pagination did not terminate after {pages} pages"
            );
            match body["nextToken"].as_str() {
                Some(next) => token = Some(next.to_string()),
                None => break,
            }
        }
        assert_eq!(
            walked, forward,
            "case {case:?}: walking the pages must yield the unpaged order exactly"
        );
    }

    // `reverseOrder` is the same total order, reversed.
    let reversed = get(&router, "/list-apps?reverseOrder=true").await;
    let backward: Vec<String> = reversed.ok("reverseOrder=true")["appSummaries"]
        .as_array()
        .expect("appSummaries")
        .iter()
        .map(|summary| summary["appArn"].as_str().expect("appArn").to_string())
        .collect();
    let mut expected = forward.clone();
    expected.reverse();
    assert_eq!(
        backward, expected,
        "case \"reverseOrder=true\": expected the forward order reversed, got {backward:?}"
    );

    // And it still pages: one element at a time, in the reversed order.
    let mut walked: Vec<String> = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let mut target = "/list-apps?reverseOrder=true&maxResults=2".to_string();
        if let Some(next) = token.as_deref() {
            target.push_str(&format!("&nextToken={next}"));
        }
        let reply = get(&router, &target).await;
        let body = reply.ok("reverseOrder + maxResults=2");
        walked.extend(
            body["appSummaries"]
                .as_array()
                .expect("appSummaries")
                .iter()
                .map(|summary| summary["appArn"].as_str().expect("appArn").to_string()),
        );
        match body["nextToken"].as_str() {
            Some(next) => token = Some(next.to_string()),
            None => break,
        }
    }
    assert_eq!(
        walked, expected,
        "case \"reverseOrder + maxResults=2\": paging must follow the reversed order"
    );

    // One past each published bound of `maxResults` is refused by the modeled range.
    for out_of_range in ["0", "101"] {
        let case = format!("maxResults={out_of_range}");
        get(&router, &format!("/list-apps?maxResults={out_of_range}"))
            .await
            .refused(&case, 400, "ValidationException");
    }

    // A token this operation never issued is refused, not silently ignored.
    get(&router, "/list-apps?nextToken=not-a-token")
        .await
        .refused("nextToken=not-a-token", 400, "ValidationException");
}

/// Every `@httpQuery` filter narrows the listing, and a filter nothing matches
/// returns an empty page rather than everything.
#[tokio::test]
async fn list_apps_honours_every_filter() {
    let router = emulator();
    let aws_application_arn = format!("arn:aws:resource-groups:{REGION}:{ACCOUNT}:group/registered");
    let plain = post(&router, "/create-app", &json!({"name": "filter-plain"})).await;
    let plain_arn = plain.ok("filter-plain")["app"]["appArn"]
        .as_str()
        .expect("appArn")
        .to_string();
    let registered = post(
        &router,
        "/create-app",
        &json!({"name": "filter-registered", "awsApplicationArn": aws_application_arn}),
    )
    .await;
    let registered_arn = registered.ok("filter-registered")["app"]["appArn"]
        .as_str()
        .expect("appArn")
        .to_string();

    let table: Vec<(String, String, Vec<String>)> = vec![
        (
            "no filter".to_string(),
            "/list-apps".to_string(),
            vec![plain_arn.clone(), registered_arn.clone()],
        ),
        (
            "name of the plain app".to_string(),
            "/list-apps?name=filter-plain".to_string(),
            vec![plain_arn.clone()],
        ),
        (
            "name nothing holds".to_string(),
            "/list-apps?name=filter-absent".to_string(),
            vec![],
        ),
        (
            "appArn of the registered app".to_string(),
            format!("/list-apps?appArn={registered_arn}"),
            vec![registered_arn.clone()],
        ),
        (
            "appArn and a name that disagree".to_string(),
            format!("/list-apps?appArn={registered_arn}&name=filter-plain"),
            vec![],
        ),
        (
            "awsApplicationArn".to_string(),
            format!("/list-apps?awsApplicationArn={aws_application_arn}"),
            vec![registered_arn.clone()],
        ),
        (
            // Nothing has been assessed, so no app's last assessment time can fall
            // inside any range.
            "fromLastAssessmentTime on never-assessed apps".to_string(),
            "/list-apps?fromLastAssessmentTime=2020-01-01T00:00:00Z".to_string(),
            vec![],
        ),
        (
            "toLastAssessmentTime on never-assessed apps".to_string(),
            "/list-apps?toLastAssessmentTime=2100-01-01T00:00:00Z".to_string(),
            vec![],
        ),
    ];

    for (case, target, expected) in table {
        let reply = get(&router, &target).await;
        let got: BTreeSet<String> = reply.ok(&case)["appSummaries"]
            .as_array()
            .expect("appSummaries")
            .iter()
            .map(|summary| summary["appArn"].as_str().expect("appArn").to_string())
            .collect();
        let want: BTreeSet<String> = expected.into_iter().collect();
        assert_eq!(
            got, want,
            "case {case:?}: expected {want:?}, got {got:?} (target {target:?})"
        );
    }
}

/// A resiliency policy round-trips through `DescribeResiliencyPolicy` for every
/// tier, every data-location constraint and every disruption type the model lists.
#[tokio::test]
async fn resiliency_policies_round_trip_for_every_modeled_enum_value() {
    let router = emulator();

    // Catalogue source: the model's `ResiliencyPolicyTier`, `DataLocationConstraint`
    // and `DisruptionType` enums, as rendered into
    // `ops::types::shared_types::*_VALUES`.
    for (index, tier) in RESILIENCY_POLICY_TIER_VALUES.iter().enumerate() {
        let constraint = DATA_LOCATION_CONSTRAINT_VALUES[index % DATA_LOCATION_CONSTRAINT_VALUES.len()];
        // Every policy states the three failure types the service requires; the
        // rows differ in whether the multi-Region objective is stated beside them.
        let mut policy = serde_json::Map::new();
        for (offset, disruption) in REQUIRED_DISRUPTIONS.iter().enumerate() {
            policy.insert(
                (*disruption).to_string(),
                json!({"rtoInSecs": 60 * (offset as i64 + 1), "rpoInSecs": 30 * (offset as i64 + 1)}),
            );
        }
        let states_region = index % 2 == 1;
        if states_region {
            policy.insert(
                "Region".to_string(),
                json!({"rtoInSecs": 86_400, "rpoInSecs": 3_600}),
            );
        }
        let case = format!("tier {tier}, {} disruption types", policy.len());
        let request = json!({
            "policyName": format!("policy-{}", tier.to_lowercase()),
            "policyDescription": format!("the {tier} tier"),
            "tier": tier,
            "dataLocationConstraint": constraint,
            "policy": Value::Object(policy),
            "tags": {"tier": tier},
        });

        let created = post(&router, "/create-resiliency-policy", &request).await;
        let created_policy = created.ok(&case)["policy"].clone();
        let policy_arn = created_policy["policyArn"]
            .as_str()
            .expect("policyArn")
            .to_string();
        assert_minted_arn(&case, &policy_arn, "resiliency-policy");
        assert!(
            created_policy["creationTime"].is_number(),
            "case {case:?}: expected an epoch-seconds creationTime, got {:?}",
            created_policy["creationTime"]
        );
        for (member, value) in request.as_object().expect("a JSON object") {
            let stored_member = if member == "policyName" {
                "policyName"
            } else {
                member
            };
            assert_eq!(
                &created_policy[stored_member], value,
                "case {case:?}: expected {member} {value:?}, got {:?}",
                created_policy[stored_member]
            );
        }

        let described = post(
            &router,
            "/describe-resiliency-policy",
            &json!({"policyArn": policy_arn}),
        )
        .await;
        assert_eq!(
            described.ok(&case)["policy"], created_policy,
            "case {case:?}: DescribeResiliencyPolicy must return what was persisted, got {:?}",
            described.body["policy"]
        );
    }
}

/// Every modeled enum value is accepted and persisted, and every value outside the
/// set is refused with a 400 naming the member and the constraint — whether the
/// boundary validator refuses it (every enum MEMBER) or the handler does (a map's
/// KEY, which the validating walk does not descend into).
#[tokio::test]
async fn an_enum_value_outside_the_modeled_set_is_refused() {
    let router = emulator();

    // Accepted: every published value of every enum these operations take.
    for schedule in APP_ASSESSMENT_SCHEDULE_TYPE_VALUES {
        let case = format!("assessmentSchedule={schedule}");
        let reply = post(
            &router,
            "/create-app",
            &json!({"name": format!("enum-sched-{}", schedule.to_lowercase()), "assessmentSchedule": schedule}),
        )
        .await;
        assert_eq!(
            reply.ok(&case)["app"]["assessmentSchedule"],
            json!(schedule),
            "case {case:?}: expected the schedule to persist, got {:?}",
            reply.body["app"]["assessmentSchedule"]
        );
    }
    for model_type in PERMISSION_MODEL_TYPE_VALUES {
        let case = format!("permissionModel.type={model_type}");
        let reply = post(
            &router,
            "/create-app",
            &json!({
                "name": format!("enum-perm-{}", model_type.to_lowercase()),
                "permissionModel": {"type": model_type},
            }),
        )
        .await;
        assert_eq!(
            reply.ok(&case)["app"]["permissionModel"]["type"],
            json!(model_type),
            "case {case:?}: expected the permission model to persist, got {:?}",
            reply.body["app"]["permissionModel"]
        );
    }
    for event_type in EVENT_TYPE_VALUES {
        let case = format!("eventSubscriptions.0.eventType={event_type}");
        let reply = post(
            &router,
            "/create-app",
            &json!({
                "name": format!("enum-event-{}", event_type.to_lowercase()),
                "eventSubscriptions": [{"name": "sub", "eventType": event_type}],
            }),
        )
        .await;
        assert_eq!(
            reply.ok(&case)["app"]["eventSubscriptions"][0]["eventType"],
            json!(event_type),
            "case {case:?}: expected the subscription to persist, got {:?}",
            reply.body["app"]["eventSubscriptions"]
        );
    }

    // Refused: one value outside each set, on every operation that takes it. The
    // fourth element is the clause the refusal must carry. Most of these are
    // refused by the BOUNDARY constraint validator before the handler runs (the
    // modeled enum members, and `FailurePolicy`'s `@range(min: 0)`); the map KEY
    // case is the one the handler itself refuses, because the validating walk does
    // not descend into a map's keys. Either way the caller sees one status, one
    // code and one phrasing, which is what this table pins.
    let refusals: Vec<(&str, &str, Value, Option<&str>)> = vec![
        (
            "CreateApp assessmentSchedule",
            "/create-app",
            json!({"name": "enum-bad-sched", "assessmentSchedule": "Hourly"}),
            Some("Value 'Hourly' at 'assessmentSchedule' failed to satisfy constraint"),
        ),
        (
            "CreateApp permissionModel.type",
            "/create-app",
            json!({"name": "enum-bad-perm", "permissionModel": {"type": "Anonymous"}}),
            Some("Value 'Anonymous' at 'permissionModel.type' failed to satisfy constraint"),
        ),
        (
            "CreateApp eventSubscriptions eventType",
            "/create-app",
            json!({
                "name": "enum-bad-event",
                "eventSubscriptions": [{"name": "sub", "eventType": "Whatever"}],
            }),
            Some("Value 'Whatever' at 'eventSubscriptions.1.member.eventType' failed to satisfy constraint"),
        ),
        (
            "CreateResiliencyPolicy tier",
            "/create-resiliency-policy",
            json!({
                "policyName": "enum-bad-tier",
                "tier": "Platinum",
                "policy": required_objectives(1),
            }),
            Some("Value 'Platinum' at 'tier' failed to satisfy constraint"),
        ),
        (
            "CreateResiliencyPolicy dataLocationConstraint",
            "/create-resiliency-policy",
            json!({
                "policyName": "enum-bad-locality",
                "tier": "Critical",
                "dataLocationConstraint": "SameRack",
                "policy": required_objectives(1),
            }),
            Some("Value 'SameRack' at 'dataLocationConstraint' failed to satisfy constraint"),
        ),
        (
            "CreateResiliencyPolicy policy key",
            "/create-resiliency-policy",
            json!({
                "policyName": "enum-bad-disruption",
                "tier": "Critical",
                "policy": {"Meteorite": {"rtoInSecs": 1, "rpoInSecs": 1}},
            }),
            Some("FailureType Meteorite does not exist"),
        ),
        (
            "CreateResiliencyPolicy empty policy",
            "/create-resiliency-policy",
            json!({"policyName": "enum-empty-policy", "tier": "Critical", "policy": {}}),
            Some("FailureType SOFTWARE does not exist"),
        ),
        (
            "CreateResiliencyPolicy negative rtoInSecs",
            "/create-resiliency-policy",
            json!({
                "policyName": "enum-negative-rto",
                "tier": "Critical",
                "policy": {"AZ": {"rtoInSecs": -1, "rpoInSecs": 1}},
            }),
            Some("Value '-1' at 'policy.AZ.member.rtoInSecs' failed to satisfy constraint"),
        ),
    ];
    let mut dump: Vec<String> = Vec::new();
    for (case, path, body, expected_clause) in refusals {
        let reply = post(&router, path, &body).await;
        reply.refused(case, 400, "ValidationException");
        if let Some(clause) = expected_clause {
            let message = reply.body["message"].as_str().unwrap_or_default();
            if !message.contains(clause) {
                dump.push(format!(
                    "case {case:?}: expected the refusal to say {clause:?}, got {message:?}"
                ));
            }
        }
    }
    assert!(
        dump.is_empty(),
        "refusals did not name the member and constraint:\n{}",
        dump.join("\n")
    );

    // UpdateApp refuses the same out-of-set values, and leaves the stored app alone.
    let created = post(&router, "/create-app", &json!({"name": "enum-update-target"})).await;
    let app = created.ok("enum-update-target")["app"].clone();
    let app_arn = app["appArn"].as_str().expect("appArn").to_string();
    for (case, update) in [
        (
            "UpdateApp assessmentSchedule",
            json!({"appArn": app_arn, "assessmentSchedule": "Weekly"}),
        ),
        (
            "UpdateApp permissionModel.type",
            json!({"appArn": app_arn, "permissionModel": {"type": "Anonymous"}}),
        ),
        (
            "UpdateApp eventSubscriptions eventType",
            json!({
                "appArn": app_arn,
                "eventSubscriptions": [{"name": "sub", "eventType": "Whatever"}],
            }),
        ),
        (
            "UpdateApp clears and sets policyArn at once",
            json!({
                "appArn": app_arn,
                "clearResiliencyPolicyArn": true,
                "policyArn": format!("arn:aws:resiliencehub:{REGION}:{ACCOUNT}:resiliency-policy/0"),
            }),
        ),
    ] {
        post(&router, "/update-app", &update)
            .await
            .refused(case, 400, "ValidationException");
        let described = post(&router, "/describe-app", &json!({"appArn": app_arn})).await;
        assert_eq!(
            described.ok(case)["app"], app,
            "case {case:?}: a refused update must leave the stored app unchanged, got {:?}",
            described.body["app"]
        );
    }
}

/// A missing resource is a 404 on every operation that resolves one — never a 200
/// carrying a synthesised resource, and never a 501.
#[tokio::test]
async fn an_unknown_arn_is_a_resource_not_found_on_every_operation() {
    let router = emulator();
    let absent_app = format!("arn:aws:resiliencehub:{REGION}:{ACCOUNT}:app/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee");
    let absent_policy =
        format!("arn:aws:resiliencehub:{REGION}:{ACCOUNT}:resiliency-policy/aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee");

    let table: Vec<(&str, &str, Value)> = vec![
        (
            "DescribeApp on an app that was never created",
            "/describe-app",
            json!({"appArn": absent_app}),
        ),
        (
            "UpdateApp on an app that was never created",
            "/update-app",
            json!({"appArn": absent_app, "description": "x"}),
        ),
        (
            "DeleteApp on an app that was never created",
            "/delete-app",
            json!({"appArn": absent_app}),
        ),
        (
            "DescribeResiliencyPolicy on a policy that was never created",
            "/describe-resiliency-policy",
            json!({"policyArn": absent_policy}),
        ),
        (
            "CreateApp pointing at a policy that was never created",
            "/create-app",
            json!({"name": "dangling-policy-ref", "policyArn": absent_policy}),
        ),
    ];
    for (case, path, body) in table {
        post(&router, path, &body)
            .await
            .refused(case, 404, "ResourceNotFoundException");
    }

    // The refused CreateApp stored nothing.
    let listed = get(&router, "/list-apps?name=dangling-policy-ref").await;
    assert_eq!(
        listed.ok("dangling-policy-ref")["appSummaries"],
        json!([]),
        "a CreateApp refused for a dangling policyArn must store nothing, got {:?}",
        listed.body["appSummaries"]
    );

    // UpdateApp refuses a dangling policy reference the same way.
    let created = post(&router, "/create-app", &json!({"name": "repoint-target"})).await;
    let app_arn = created.ok("repoint-target")["app"]["appArn"]
        .as_str()
        .expect("appArn")
        .to_string();
    post(
        &router,
        "/update-app",
        &json!({"appArn": app_arn, "policyArn": absent_policy}),
    )
    .await
    .refused("UpdateApp with a dangling policyArn", 404, "ResourceNotFoundException");
}

/// A replayed `@idempotencyToken` returns the first call's resource; the same token
/// with different parameters is a conflict; so is a duplicate application name.
#[tokio::test]
async fn a_replayed_client_token_returns_the_first_resource() {
    let router = emulator();

    let table: Vec<(&str, &str, Value, Value, &str)> = vec![
        (
            "CreateApp",
            "/create-app",
            json!({"name": "idem-app", "description": "first", "clientToken": "token-app-1"}),
            json!({"name": "idem-app", "description": "second", "clientToken": "token-app-1"}),
            "app",
        ),
        (
            "CreateResiliencyPolicy",
            "/create-resiliency-policy",
            json!({
                "policyName": "idem-policy",
                "tier": "Critical",
                "policy": required_objectives(10),
                "clientToken": "token-policy-1",
            }),
            json!({
                "policyName": "idem-policy",
                "tier": "NonCritical",
                "policy": required_objectives(10),
                "clientToken": "token-policy-1",
            }),
            "policy",
        ),
    ];

    for (case, path, request, divergent, output_member) in table {
        let first = post(&router, path, &request).await;
        let first_resource = first.ok(case)[output_member].clone();

        let replay = post(&router, path, &request).await;
        assert_eq!(
            replay.ok(case)[output_member], first_resource,
            "case {case:?}: a replayed clientToken must return the first resource, got {:?}",
            replay.body[output_member]
        );

        post(&router, path, &divergent)
            .await
            .refused(case, 409, "ConflictException");
    }

    // Exactly one application exists for the replayed CreateApp token.
    let listed = get(&router, "/list-apps?name=idem-app").await;
    assert_eq!(
        listed.ok("idem-app")["appSummaries"]
            .as_array()
            .expect("appSummaries")
            .len(),
        1,
        "a replayed clientToken must not create a second app, got {:?}",
        listed.body["appSummaries"]
    );

    // A different token with the same name is a NAME conflict, not a second app.
    post(
        &router,
        "/create-app",
        &json!({"name": "idem-app", "clientToken": "token-app-2"}),
    )
    .await
    .refused("CreateApp duplicate name", 409, "ConflictException");

    // Every member CreateApp stores from the request participates in the replay
    // comparison: a token replayed with a different value for ANY of them is a
    // conflict, not a silent replay of the first app.
    let base = json!({
        "name": "idem-members",
        "description": "the first call",
        "tags": {"env": "test"},
        "assessmentSchedule": "Daily",
        "permissionModel": {"type": "RoleBased", "invokerRoleName": "first-role"},
        "eventSubscriptions": [{"name": "drift", "eventType": "DriftDetected"}],
        "clientToken": "token-members",
    });
    let first = post(&router, "/create-app", &base).await;
    let first_app = first.ok("idem-members")["app"].clone();
    for (case, member, divergent) in [
        ("description", "description", json!("the second call")),
        ("tags", "tags", json!({"env": "prod"})),
        ("assessmentSchedule", "assessmentSchedule", json!("Disabled")),
        (
            "permissionModel",
            "permissionModel",
            json!({"type": "RoleBased", "invokerRoleName": "second-role"}),
        ),
        (
            "eventSubscriptions",
            "eventSubscriptions",
            json!([{"name": "drift", "eventType": "ScheduledAssessmentFailure"}]),
        ),
        (
            "awsApplicationArn",
            "awsApplicationArn",
            json!(format!("arn:aws:resource-groups:{REGION}:{ACCOUNT}:group/other")),
        ),
    ] {
        let mut request = base.clone();
        request
            .as_object_mut()
            .expect("a JSON object")
            .insert(member.to_string(), divergent);
        post(&router, "/create-app", &request)
            .await
            .refused(
                &format!("replayed clientToken with a different {case}"),
                409,
                "ConflictException",
            );
    }
    // And the unchanged request still replays the first app.
    let replay = post(&router, "/create-app", &base).await;
    assert_eq!(
        replay.ok("idem-members")["app"], first_app,
        "an identical replay must still return the first app, got {:?}",
        replay.body["app"]
    );

    // Every member CreateResiliencyPolicy stores from the request participates in
    // its replay comparison too, so the idempotency rule is the same for both
    // creators.
    let policy_base = json!({
        "policyName": "idem-policy-members",
        "policyDescription": "the first call",
        "tier": "Critical",
        "dataLocationConstraint": "AnyLocation",
        "policy": required_objectives(10),
        "tags": {"env": "test"},
        "clientToken": "token-policy-members",
    });
    let first_policy = post(&router, "/create-resiliency-policy", &policy_base).await;
    let first_policy_body = first_policy.ok("idem-policy-members")["policy"].clone();
    for (case, member, divergent) in [
        ("policyDescription", "policyDescription", json!("the second call")),
        ("tier", "tier", json!("NonCritical")),
        (
            "dataLocationConstraint",
            "dataLocationConstraint",
            json!("SameCountry"),
        ),
        (
            "policy",
            "policy",
            json!({
                "Software": {"rtoInSecs": 10, "rpoInSecs": 10},
                "Hardware": {"rtoInSecs": 10, "rpoInSecs": 10},
                "AZ": {"rtoInSecs": 10, "rpoInSecs": 10},
                "Region": {"rtoInSecs": 60, "rpoInSecs": 60},
            }),
        ),
        ("tags", "tags", json!({"env": "prod"})),
    ] {
        let mut request = policy_base.clone();
        request
            .as_object_mut()
            .expect("a JSON object")
            .insert(member.to_string(), divergent);
        post(&router, "/create-resiliency-policy", &request)
            .await
            .refused(
                &format!("replayed policy clientToken with a different {case}"),
                409,
                "ConflictException",
            );
    }
    let policy_replay = post(&router, "/create-resiliency-policy", &policy_base).await;
    assert_eq!(
        policy_replay.ok("idem-policy-members")["policy"], first_policy_body,
        "an identical policy replay must still return the first policy, got {:?}",
        policy_replay.body["policy"]
    );
}

/// A minted ARN carries the caller's own region when the model's `Arn` pattern
/// accepts it, and falls back to `us-east-1` when it does not — so an ARN this
/// service hands out always satisfies the pattern its own inputs are validated
/// against.
#[tokio::test]
async fn a_minted_arn_carries_a_region_the_model_accepts() {
    // Rows differ along the shape of the SigV4 credential-scope region. The
    // accepted forms are the ones `com.amazonaws.resiliencehub#Arn`'s @pattern
    // admits: `[a-z]{2}-((iso[a-z]?-)|(gov-))?[a-z]+-[0-9]`.
    let table = [
        ("a commercial region", "eu-west-3", "eu-west-3"),
        ("a GovCloud region", "us-gov-west-1", "us-gov-west-1"),
        ("an ISO region", "us-iso-east-1", "us-iso-east-1"),
        ("an ISO-B region", "us-isob-east-1", "us-isob-east-1"),
        // The optional `iso`/`gov` infix is optional: a region whose third segment
        // merely STARTS with `iso` matches through the pattern's empty branch.
        ("an iso-prefixed ordinary segment", "us-isolated-1", "us-isolated-1"),
        // Not accepted by the pattern -> the emulator's default region.
        ("an uppercased region", "US-EAST-1", REGION),
        ("a region with no trailing digit", "eu-west", REGION),
        ("a region with a two-digit suffix", "eu-west-12", REGION),
    ];

    for (index, (case, signing_region, expected_region)) in table.iter().enumerate() {
        let router = emulator();
        let created = call(
            &router,
            signing_region,
            "POST",
            "/create-app",
            Some(&json!({"name": format!("region-app-{index}")})),
        )
        .await;
        let app_arn = created.ok(case)["app"]["appArn"]
            .as_str()
            .expect("appArn is @required")
            .to_string();
        assert_minted_arn_in(case, &app_arn, "app", expected_region);

        // The minted ARN is accepted back as input, which is the point.
        let described = call(
            &router,
            signing_region,
            "POST",
            "/describe-app",
            Some(&json!({"appArn": app_arn})),
        )
        .await;
        assert_eq!(
            described.ok(case)["app"]["appArn"], json!(app_arn),
            "case {case:?}: the minted ARN must resolve back through DescribeApp, got {:?}",
            described.body
        );

        let policy = call(
            &router,
            signing_region,
            "POST",
            "/create-resiliency-policy",
            Some(&json!({
                "policyName": format!("region-policy-{index}"),
                "tier": "Critical",
                "policy": required_objectives(1),
            })),
        )
        .await;
        assert_minted_arn_in(
            case,
            policy.ok(case)["policy"]["policyArn"]
                .as_str()
                .expect("policyArn"),
            "resiliency-policy",
            expected_region,
        );
    }
}

/// Every caller-driven store is BOUNDED: past its documented ceiling the create
/// answers the modelled `ServiceQuotaExceededException` instead of growing, and a
/// delete releases the slot it took.
#[tokio::test]
async fn each_caller_driven_store_is_bounded() {
    let router = emulator();

    // Fill `apps` to MAX_APPS, then one more.
    for index in 0..MAX_APPS {
        post(&router, "/create-app", &json!({"name": format!("cap-app-{index}")}))
            .await
            .ok(&format!("app {index} of {MAX_APPS}"));
    }
    post(&router, "/create-app", &json!({"name": "cap-app-overflow"}))
        .await
        .refused(
            "CreateApp past MAX_APPS",
            402,
            "ServiceQuotaExceededException",
        );

    // Deleting one frees exactly one slot.
    let listed = get(&router, "/list-apps?name=cap-app-0").await;
    let victim = listed.ok("cap-app-0")["appSummaries"][0]["appArn"]
        .as_str()
        .expect("appArn")
        .to_string();
    post(&router, "/delete-app", &json!({"appArn": victim}))
        .await
        .ok("delete to free a slot");
    post(&router, "/create-app", &json!({"name": "cap-app-replacement"}))
        .await
        .ok("CreateApp after a delete freed a slot");
    post(&router, "/create-app", &json!({"name": "cap-app-overflow"}))
        .await
        .refused(
            "CreateApp past MAX_APPS again",
            402,
            "ServiceQuotaExceededException",
        );

    // The same bound on `policies`.
    let policies = emulator();
    for index in 0..MAX_RESILIENCY_POLICIES {
        post(
            &policies,
            "/create-resiliency-policy",
            &json!({
                "policyName": format!("cap-policy-{index}"),
                "tier": "Critical",
                "policy": required_objectives(1),
            }),
        )
        .await
        .ok(&format!("policy {index} of {MAX_RESILIENCY_POLICIES}"));
    }
    post(
        &policies,
        "/create-resiliency-policy",
        &json!({
            "policyName": "cap-policy-overflow",
            "tier": "Critical",
            "policy": required_objectives(1),
        }),
    )
    .await
    .refused(
        "CreateResiliencyPolicy past MAX_RESILIENCY_POLICIES",
        402,
        "ServiceQuotaExceededException",
    );
}

/// The idempotency store's own ceiling, exercised directly through the state
/// helper that is its only writer: it never exceeds `MAX_IDEMPOTENCY_TOKENS`, it
/// evicts the oldest entry first, a re-recorded token keeps its position, and
/// forgetting a resource's tokens releases them.
#[test]
fn the_idempotency_store_evicts_its_oldest_entry_at_the_ceiling() {
    let mut state = ComAmazonawsResiliencehubAwsresiliencehubState::default();

    for index in 0..MAX_IDEMPOTENCY_TOKENS {
        state.record_idempotency_token("CreateApp", &format!("token-{index}"), &format!("arn-{index}"));
    }
    assert_eq!(
        state.remembered_token_count(),
        MAX_IDEMPOTENCY_TOKENS,
        "case \"filled to the ceiling\": expected {MAX_IDEMPOTENCY_TOKENS} tokens, got {}",
        state.remembered_token_count()
    );

    // Re-recording an existing token must not evict anything.
    state.record_idempotency_token("CreateApp", "token-0", "arn-0-again");
    assert_eq!(
        state.remembered_token_count(),
        MAX_IDEMPOTENCY_TOKENS,
        "case \"re-recorded an existing token\": the count must not change, got {}",
        state.remembered_token_count()
    );
    assert_eq!(
        state.created_by_token("CreateApp", "token-0").map(String::as_str),
        Some("arn-0-again"),
        "case \"re-recorded an existing token\": the ARN must be replaced, got {:?}",
        state.created_by_token("CreateApp", "token-0")
    );

    // One past the ceiling evicts the OLDEST recorded token, which is still token-0
    // (re-recording kept its position).
    state.record_idempotency_token("CreateApp", "token-new", "arn-new");
    assert_eq!(
        state.remembered_token_count(),
        MAX_IDEMPOTENCY_TOKENS,
        "case \"one past the ceiling\": the store must stay bounded, got {}",
        state.remembered_token_count()
    );
    assert!(
        state.created_by_token("CreateApp", "token-0").is_none(),
        "case \"one past the ceiling\": the oldest token must be evicted, got {:?}",
        state.created_by_token("CreateApp", "token-0")
    );
    assert_eq!(
        state
            .created_by_token("CreateApp", "token-new")
            .map(String::as_str),
        Some("arn-new"),
        "case \"one past the ceiling\": the newest token must be remembered, got {:?}",
        state.created_by_token("CreateApp", "token-new")
    );

    // A different operation with the same token text is a different entry.
    state.record_idempotency_token("CreateResiliencyPolicy", "token-new", "policy-arn");
    assert_eq!(
        state
            .created_by_token("CreateApp", "token-new")
            .map(String::as_str),
        Some("arn-new"),
        "case \"same token, two operations\": the entries must not alias, got {:?}",
        state.created_by_token("CreateApp", "token-new")
    );

    // Forgetting a resource's tokens releases them.
    state.forget_idempotency_tokens_for("arn-new");
    assert!(
        state.created_by_token("CreateApp", "token-new").is_none(),
        "case \"forgot a resource's tokens\": expected the entry gone, got {:?}",
        state.created_by_token("CreateApp", "token-new")
    );
    assert_eq!(
        state
            .created_by_token("CreateResiliencyPolicy", "token-new")
            .map(String::as_str),
        Some("policy-arn"),
        "case \"forgot a resource's tokens\": another resource's token must survive, got {:?}",
        state.created_by_token("CreateResiliencyPolicy", "token-new")
    );
}

// --------------------------------------------------------------------------------
// The metrics export task: `StartMetricsExport` and `DescribeMetricsExport`.
//
// Exporting writes an object into Amazon S3, which a single-service router has none
// of — so what is pinned here is everything about the task that is this service's
// own: its handle, its clock, the destination it recorded, and the terminal status
// and reason of a task whose export could not be written. The successful write, and
// the document that lands in the bucket, are pinned in
// `core/router/tests/all/resiliencehub_metrics_export_into_a_bucket.rs`.
// --------------------------------------------------------------------------------

/// An emulator holding only this service, over one shared engine — and that engine,
/// so a case can move the CLOCK a metrics export task is waiting on instead of
/// sleeping through its span. [`emulator`] hands back the router alone, which every
/// case that does not touch the clock uses.
fn emulator_and_engine() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(EmulatedService::new(Arc::clone(&engine)));
    (router, engine)
}

/// The bucket this service exports into when the request names none, written out
/// here rather than read from `crate::state` so a wrong name in `src/` cannot make
/// this suite pass.
fn service_managed_bucket() -> String {
    format!("aws-resilience-hub-metrics-{ACCOUNT}-{REGION}")
}

/// The sentence a task whose export the object store would not take reports as its
/// `errorMessage`, written out here for the same reason. The slot is the bucket the
/// export was to go into.
fn not_written_sentence(bucket: &str) -> String {
    format!(
        "Failed to export the metrics to Amazon S3 bucket {bucket}. Check that the bucket exists \
         and that AWS Resilience Hub is allowed to write to it."
    )
}

/// `StartMetricsExport`, naming `bucket_name` when the case gives one.
async fn start_metrics_export(
    router: &MultiServiceRouter,
    bucket_name: Option<&str>,
    client_token: Option<&str>,
) -> Reply {
    let mut body = json!({});
    if let Some(bucket) = bucket_name {
        body["bucketName"] = json!(bucket);
    }
    if let Some(token) = client_token {
        body["clientToken"] = json!(token);
    }
    post(router, "/start-metrics-export", &body).await
}

/// `DescribeMetricsExport` for one task handle.
async fn describe_metrics_export(router: &MultiServiceRouter, id: &str) -> Reply {
    post(
        router,
        "/describe-metrics-export",
        &json!({"metricsExportId": id}),
    )
    .await
}

/// Move the clock a task is waiting on into the PAST, so a case can read what the
/// finished task reports without sleeping through its span, and answer the instant
/// the store had recorded for it.
fn finish_the_export(
    engine: &Arc<engine::InMemoryEngine>,
    id: &str,
) -> ::std::time::SystemTime {
    let state = engine.state::<ComAmazonawsResiliencehubAwsresiliencehubState>();
    let mut store = state.lock();
    let record = store
        .metrics_export_mut(id)
        .expect("the task the call recorded");
    let completes_at = record.completes_at;
    record.completes_at = ::std::time::SystemTime::now() - ::std::time::Duration::from_secs(1);
    completes_at
}

#[tokio::test]
async fn a_metrics_export_task_is_the_one_the_start_recorded() {
    let (router, engine) = emulator_and_engine();
    // The rows differ along the destination the start names: three bucket names of
    // different forms, and no bucket at all — which the service answers with a
    // destination of its own.
    let destinations: [Option<&str>; 4] = [
        Some("resiliencehub-metrics-one"),
        Some("rh2"),
        Some("a-metrics-bucket-name-with-many-hyphens-0"),
        None,
    ];
    let mut minted: Vec<String> = Vec::new();

    for destination in destinations {
        let case = destination.unwrap_or("no bucket named");
        let before = ::std::time::SystemTime::now();
        let started = start_metrics_export(&router, destination, None).await;
        let after = ::std::time::SystemTime::now();
        let accepted = started.ok(case).clone();
        let id = accepted["metricsExportId"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            is_uuid(&id),
            "case {case:?}: the task's handle is an opaque UUID, got {accepted:?}"
        );
        assert!(
            !minted.contains(&id),
            "case {case:?}: each task gets a handle of its own, got {id:?} after {minted:?}"
        );
        minted.push(id.clone());
        // Exporting takes time, so the call answers the status it STARTED the task
        // in, never a terminal one.
        assert_eq!(
            accepted["status"],
            json!("Pending"),
            "case {case:?}: the start answers the non-terminal status, got {accepted:?}"
        );

        // The task is still running, so a read before its due instant answers that
        // same non-terminal status and nothing about how it ended.
        let pending = describe_metrics_export(&router, &id).await;
        let pending = pending.ok(case).clone();
        assert_eq!(
            (&pending["metricsExportId"], &pending["status"]),
            (&json!(id), &json!("Pending")),
            "case {case:?}: a read of a running task answers its handle and its status, got \
             {pending:?}"
        );
        assert!(
            pending["errorMessage"].is_null(),
            "case {case:?}: a running task has not ended, so it reports no reason, got \
             {pending:?}"
        );

        // The span is the one the service publishes for the task, measured from the
        // call.
        let completes_at = finish_the_export(&engine, &id);
        let span = ::service_com_amazonaws_resiliencehub_awsresiliencehub::state::metrics_export::METRICS_EXPORT_SPAN;
        assert!(
            completes_at >= before + span && completes_at <= after + span,
            "case {case:?}: the task must finish one {span:?} after the call, which ran between \
             {before:?} and {after:?}, got {completes_at:?}"
        );

        // This emulator holds no object store beside this service, so there was
        // nowhere to write the export: the finished task says so — naming the
        // destination it was pointed at — and points nowhere.
        let settled = describe_metrics_export(&router, &id).await;
        let settled = settled.ok(case).clone();
        let bucket = destination.map_or_else(service_managed_bucket, str::to_string);
        assert_eq!(
            settled["status"],
            json!("Failed"),
            "case {case:?}: a task whose export was not written reaches Failed, got {settled:?}"
        );
        assert_eq!(
            settled["errorMessage"],
            json!(not_written_sentence(&bucket)),
            "case {case:?}: the finished task states why nothing was exported, got {settled:?}"
        );
        assert!(
            settled["exportLocation"].is_null(),
            "case {case:?}: a task that wrote nothing reports no location, got {settled:?}"
        );

        // ... and reading it again answers exactly the same thing: a read moves
        // nothing on.
        let read_again = describe_metrics_export(&router, &id).await;
        assert_eq!(
            read_again.ok(case),
            &settled,
            "case {case:?}: a second read of the task answers the same document"
        );
    }
}

#[tokio::test]
async fn a_metrics_export_handle_nothing_minted_is_refused() {
    let router = emulator();
    for handle in [
        "00000000-0000-4000-8000-000000000000",
        "not-a-handle",
        &"h".repeat(255),
    ] {
        let answer = describe_metrics_export(&router, handle).await;
        answer.refused(handle, 404, "ResourceNotFoundException");
        assert_eq!(
            answer.body["message"],
            json!(format!("Invalid metricsExportId {handle}")),
            "case {handle:?}: the refusal states the handle is not one of this service's and \
             names it, got {:?}",
            answer.body
        );
    }
}

#[tokio::test]
async fn a_replayed_metrics_export_token_answers_the_first_task() {
    let router = emulator();
    let bucket = "resiliencehub-metrics-replayed";
    let token = "metrics-export-token-1";

    let first = start_metrics_export(&router, Some(bucket), Some(token)).await;
    let first_id = first.ok("the first call")["metricsExportId"]
        .as_str()
        .unwrap_or_default()
        .to_string();

    let replayed = start_metrics_export(&router, Some(bucket), Some(token)).await;
    assert_eq!(
        replayed.ok("the replay")["metricsExportId"],
        json!(first_id),
        "case \"the replay\": a replayed token answers the first task, got {:?}",
        replayed.body
    );

    // The same token for another destination would be a second task behind the first
    // one's handle, which is the conflict this operation models.
    let conflicting = start_metrics_export(&router, Some("another-metrics-bucket"), Some(token))
        .await;
    conflicting.refused("another destination", 409, "ConflictException");
    let message = conflicting.body["message"].as_str().unwrap_or_default();
    assert!(
        message.contains(&first_id) && message.contains(token),
        "case \"another destination\": the refusal names the token and the task that holds it, \
         got {:?}",
        conflicting.body
    );
}

// --------------------------------------------------------------------------------
// The resource grouping recommendation task: `StartResourceGroupingRecommendationTask`
// and `DescribeResourceGroupingRecommendationTask`.
//
// The rule pinned here: a task is started only for an application this service HOLDS,
// it is addressed by the `groupingId` the start minted, it reports the non-terminal
// status until the clock reaches its end and the terminal one from then on, and it is
// readable only under the application it was started for — one task runs per
// application at a time, so a start while the newest task is still running answers
// THAT task and a start once it has ended mints a new one. The same rule through the
// assembled router is
// `core/router/tests/all/resiliencehub_resource_grouping_recommendation_task.rs`.
// --------------------------------------------------------------------------------

use service_com_amazonaws_resiliencehub_awsresiliencehub::state::grouping_recommendations::GROUPING_TASK_SPAN;

/// The two `ResourcesGroupingRecGenStatusType` values a task of this emulator
/// reports, written out here rather than read from `crate::state` so a wrong value in
/// `src/` cannot make this section pass (the modelled enum is
/// `Pending | InProgress | Failed | Success`, `smithy_query query="shape"
/// shape="ResourcesGroupingRecGenStatusType"`).
const GROUPING_PENDING: &str = "Pending";
const GROUPING_SUCCESS: &str = "Success";

/// An application named `name`, and the `appArn` `CreateApp` minted for it.
async fn create_an_app(router: &MultiServiceRouter, name: &str) -> String {
    let created = post(router, "/create-app", &json!({"name": name})).await;
    created.ok(name)["app"]["appArn"]
        .as_str()
        .expect("a minted appArn")
        .to_string()
}

/// `StartResourceGroupingRecommendationTask` for one application.
async fn start_grouping_task(router: &MultiServiceRouter, app_arn: &str) -> Reply {
    post(
        router,
        "/start-resource-grouping-recommendation-task",
        &json!({"appArn": app_arn}),
    )
    .await
}

/// `DescribeResourceGroupingRecommendationTask` for one application, naming
/// `grouping_id` when the case gives one.
async fn describe_grouping_task(
    router: &MultiServiceRouter,
    app_arn: &str,
    grouping_id: Option<&str>,
) -> Reply {
    let body = match grouping_id {
        Some(grouping_id) => json!({"appArn": app_arn, "groupingId": grouping_id}),
        None => json!({"appArn": app_arn}),
    };
    post(
        router,
        "/describe-resource-grouping-recommendation-task",
        &body,
    )
    .await
}

/// A string member of a reply's body, or the empty string when it carries none.
fn member(reply: &Reply, name: &str) -> String {
    reply
        .body
        .get(name)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Assert `reply` is the modelled 404 of this service, carrying `sentence` as its
/// message.
fn refused_as_not_found(reply: &Reply, case: &str, sentence: &str) {
    reply.refused(case, 404, "ResourceNotFoundException");
    assert_eq!(
        member(reply, "message"),
        sentence,
        "case {case:?}: expected the message {sentence:?}, got {:?}",
        reply.body
    );
}

/// The sentence this service states for an `appArn` it holds no application under,
/// written out here rather than read from `crate::state`.
fn app_not_found_sentence(app_arn: &str) -> String {
    format!("App not found for appArn {app_arn}")
}

/// Move the clock one grouping task is waiting on into the PAST, so a case can read
/// what the finished task reports without sleeping through its span.
fn finish_the_grouping_task(
    engine: &Arc<engine::InMemoryEngine>,
    app_arn: &str,
    grouping_id: &str,
) {
    engine
        .state::<ComAmazonawsResiliencehubAwsresiliencehubState>()
        .lock()
        .grouping_task_mut(app_arn, grouping_id)
        .expect("the task the call recorded")
        .completes_at = ::std::time::SystemTime::now() - ::std::time::Duration::from_secs(1);
}

/// How many grouping tasks of one application this service remembers — what a READ
/// has to leave alone.
fn remembered_grouping_tasks(engine: &Arc<engine::InMemoryEngine>, app_arn: &str) -> usize {
    engine
        .state::<ComAmazonawsResiliencehubAwsresiliencehubState>()
        .lock()
        .grouping_task_count_of(app_arn)
}

/// The task a read reports is the one the START recorded: its minted handle and the
/// non-terminal status while it runs, the terminal status once the clock has reached
/// its end, and the same answer whether or not the read names the handle. A start
/// while it runs answers it instead of starting a second; a start after it has ended
/// mints a new handle, and the ended task stays readable under its own.
#[tokio::test]
async fn a_grouping_recommendation_task_is_the_one_the_start_recorded() {
    let (router, engine) = emulator_and_engine();
    let app_arn = create_an_app(&router, "grouping-round-trip").await;

    let before = ::std::time::SystemTime::now();
    let started = start_grouping_task(&router, &app_arn).await;
    let after = ::std::time::SystemTime::now();
    let body = started.ok("the start").clone();
    let first = member(&started, "groupingId");
    assert_eq!(
        member(&started, "appArn"),
        app_arn,
        "case \"the start\": the answer is about the application asked for, got {body}"
    );
    assert!(
        !first.is_empty() && first != app_arn && is_uuid(&first),
        "case \"the start\": a server-minted groupingId, got {body}"
    );
    assert_eq!(
        member(&started, "status"),
        GROUPING_PENDING,
        "case \"the start\": a task that has just started has not finished, got {body}"
    );
    assert!(
        started.body.get("errorMessage").is_none(),
        "case \"the start\": a running task reports no error, got {body}"
    );

    // The task finishes one span after the call — the instant the clock owes its
    // move to the terminal status, whether or not anybody asks.
    let completes_at = engine
        .state::<ComAmazonawsResiliencehubAwsresiliencehubState>()
        .lock()
        .grouping_task(&app_arn, &first)
        .expect("the task the call recorded")
        .completes_at;
    assert!(
        completes_at >= before + GROUPING_TASK_SPAN && completes_at <= after + GROUPING_TASK_SPAN,
        "case \"the span\": the task must finish one {GROUPING_TASK_SPAN:?} after the call, \
         which ran between {before:?} and {after:?}, got {completes_at:?}"
    );

    // The read is about that task, named or not.
    for (case, named) in [
        ("read by its own handle", Some(first.as_str())),
        ("read with no handle", None),
    ] {
        let read = describe_grouping_task(&router, &app_arn, named).await;
        let body = read.ok(case).clone();
        assert_eq!(
            (member(&read, "groupingId"), member(&read, "status")),
            (first.clone(), GROUPING_PENDING.to_string()),
            "case {case:?}: the running task the start minted, got {body}"
        );
    }

    // A start while it runs is the SAME task: one grouping task per application at a
    // time, so nothing is recorded twice.
    let again = start_grouping_task(&router, &app_arn).await;
    let body = again.ok("a start while the task runs").clone();
    assert_eq!(
        (member(&again, "groupingId"), member(&again, "status")),
        (first.clone(), GROUPING_PENDING.to_string()),
        "case \"a start while the task runs\": the running task, got {body}"
    );
    assert_eq!(
        remembered_grouping_tasks(&engine, &app_arn),
        1,
        "case \"a start while the task runs\": no second task was recorded"
    );

    // Once the clock has reached its end the task reports the terminal status, and
    // reading it over and over neither moves it on nor records anything.
    finish_the_grouping_task(&engine, &app_arn, &first);
    for case in ["the first read of the ended task", "and the read after it"] {
        let read = describe_grouping_task(&router, &app_arn, Some(&first)).await;
        let body = read.ok(case).clone();
        assert_eq!(
            member(&read, "status"),
            GROUPING_SUCCESS,
            "case {case:?}: the ended task reports its terminal status, got {body}"
        );
    }
    assert_eq!(
        remembered_grouping_tasks(&engine, &app_arn),
        1,
        "case \"reads of an ended task\": a read records no task"
    );

    // A start after the end mints a new handle, which is what a read with no handle
    // is then about; the ended task keeps its own handle and its terminal status.
    let restarted = start_grouping_task(&router, &app_arn).await;
    let body = restarted.ok("a restart after the end").clone();
    let second = member(&restarted, "groupingId");
    assert!(
        second != first && is_uuid(&second),
        "case \"a restart after the end\": a new task is minted, got {body}"
    );
    assert_eq!(
        member(&restarted, "status"),
        GROUPING_PENDING,
        "case \"a restart after the end\": the new task has just started, got {body}"
    );

    let newest = describe_grouping_task(&router, &app_arn, None).await;
    let body = newest.ok("the read with no handle after the restart").clone();
    assert_eq!(
        member(&newest, "groupingId"),
        second,
        "case \"the read with no handle after the restart\": the newest task, got {body}"
    );

    let ended = describe_grouping_task(&router, &app_arn, Some(&first)).await;
    let body = ended.ok("the ended task after the restart").clone();
    assert_eq!(
        (member(&ended, "groupingId"), member(&ended, "status")),
        (first.clone(), GROUPING_SUCCESS.to_string()),
        "case \"the ended task after the restart\": it stays readable as it ended, got {body}"
    );
}

/// An application this service holds none of has no task to start and none to read,
/// whatever form the `appArn` takes: an id nothing was created under, an application
/// deleted since — whose tasks go with it — or the live id re-pointed at another
/// account or Region. Each is the one sentence this service states wherever an
/// `appArn` does not resolve.
#[tokio::test]
async fn an_application_this_service_holds_none_of_has_no_grouping_task() {
    let (router, engine) = emulator_and_engine();

    // A live application with a task of its own, so no row below is answered out of
    // an empty store, and a deleted one that had a task when it was deleted.
    let live = create_an_app(&router, "grouping-live").await;
    start_grouping_task(&router, &live)
        .await
        .ok("seeding the live application");
    let deleted = create_an_app(&router, "grouping-deleted").await;
    let doomed = start_grouping_task(&router, &deleted).await;
    doomed.ok("seeding the application to delete");
    let doomed_id = member(&doomed, "groupingId");
    post(&router, "/delete-app", &json!({"appArn": deleted}))
        .await
        .ok("deleting the application");
    assert_eq!(
        remembered_grouping_tasks(&engine, &deleted),
        0,
        "deleting an application forgets the tasks that grouped ITS resources"
    );

    // The resource part of the live ARN, so a row can re-point the same application
    // id at another account or Region.
    let resource = live
        .rsplit_once(':')
        .expect("a minted ARN has a resource part")
        .1
        .to_string();

    // (case, appArn) — the rows differ in WHY the ARN resolves to no application.
    let rows: Vec<(&str, String)> = vec![
        (
            "an application id nothing was created under",
            format!(
                "arn:aws:resiliencehub:{REGION}:{ACCOUNT}:app/00000000-0000-4000-8000-000000000000"
            ),
        ),
        ("an application deleted since", deleted.clone()),
        (
            "the live application id under another account",
            format!("arn:aws:resiliencehub:{REGION}:123456789012:{resource}"),
        ),
        (
            "the live application id in another Region",
            format!("arn:aws:resiliencehub:eu-west-1:{ACCOUNT}:{resource}"),
        ),
        ("one character past the live ARN", format!("{live}0")),
    ];

    for (case, app_arn) in rows {
        let sentence = app_not_found_sentence(&app_arn);
        refused_as_not_found(
            &start_grouping_task(&router, &app_arn).await,
            &format!("{case} (start)"),
            &sentence,
        );
        refused_as_not_found(
            &describe_grouping_task(&router, &app_arn, None).await,
            &format!("{case} (read, no handle)"),
            &sentence,
        );
        // Even the handle a deleted application's task really had is refused as the
        // missing APPLICATION: a task cannot outlive the application it grouped.
        refused_as_not_found(
            &describe_grouping_task(&router, &app_arn, Some(&doomed_id)).await,
            &format!("{case} (read, handle)"),
            &sentence,
        );
    }

    // The live application is untouched by every refusal above.
    describe_grouping_task(&router, &live, None)
        .await
        .ok("the live application after the refusals");
}

/// A `groupingId` addresses a task only under the application it was minted for, and
/// an application nobody has started a task for has none to report — a different
/// refusal from the missing application, because the application itself resolved.
#[tokio::test]
async fn a_grouping_id_addresses_a_task_only_under_its_own_application() {
    let router = emulator();
    let first_app = create_an_app(&router, "grouping-one").await;
    let second_app = create_an_app(&router, "grouping-two").await;
    let untouched_app = create_an_app(&router, "grouping-none").await;

    let first_started = start_grouping_task(&router, &first_app).await;
    first_started.ok("seeding the first application");
    let first_id = member(&first_started, "groupingId");
    let second_started = start_grouping_task(&router, &second_app).await;
    second_started.ok("seeding the second application");
    let second_id = member(&second_started, "groupingId");
    assert_ne!(
        first_id, second_id,
        "two applications' tasks carry distinct handles"
    );

    // (case, appArn, groupingId) — each handle addresses no task of the application
    // it is asked under, whatever form it takes.
    let rows: Vec<(&str, &str, String)> = vec![
        (
            "another application's handle",
            first_app.as_str(),
            second_id.clone(),
        ),
        (
            "the first application's handle under the second",
            second_app.as_str(),
            first_id.clone(),
        ),
        (
            "a handle this service never minted",
            first_app.as_str(),
            "00000000-0000-4000-8000-000000000000".to_string(),
        ),
        (
            "a handle that is not of the minted form at all",
            first_app.as_str(),
            "task-1".to_string(),
        ),
        (
            "the longest handle the modelled String255 allows",
            first_app.as_str(),
            "g".repeat(255),
        ),
        (
            "an application with no task, asked by a handle",
            untouched_app.as_str(),
            first_id.clone(),
        ),
    ];

    for (case, app_arn, grouping_id) in rows {
        refused_as_not_found(
            &describe_grouping_task(&router, app_arn, Some(&grouping_id)).await,
            case,
            &format!("Invalid groupingId {grouping_id}"),
        );
    }

    // And an application nobody started a task for reports no TASK rather than no
    // application.
    refused_as_not_found(
        &describe_grouping_task(&router, &untouched_app, None).await,
        "an application with no task, asked with no handle",
        &format!("Resource grouping recommendation task not found for appArn {untouched_app}"),
    );

    // Each application still reads back its OWN task after every refusal.
    for (case, app_arn, grouping_id) in [
        ("the first application", first_app.as_str(), &first_id),
        ("the second application", second_app.as_str(), &second_id),
    ] {
        let read = describe_grouping_task(&router, app_arn, Some(grouping_id)).await;
        let body = read.ok(case).clone();
        assert_eq!(
            member(&read, "groupingId"),
            grouping_id.as_str(),
            "case {case:?}: its own task, got {body}"
        );
    }
}

// --------------------------------------------------------------------------------
// What a finished task PRODUCED: `ListResourceGroupingRecommendations`.
//
// The rule pinned here: the grouping recommendations an application has are the ones
// its last COMPLETED grouping recommendation task produced, and that analysis
// recommends grouping the application's resources that were defined TOGETHER — in one
// CloudFormation stack, one Terraform state file, one Amazon EKS cluster namespace or
// one resource group, whichever its `logicalResourceId` names — into one Application
// Component, as long as at least two of them share that source and they are not
// grouped together already. A listing is a READ: it reports what the task settled, it
// analyses nothing, and it changes nothing a later caller sees. The same rule through
// the assembled router is
// `core/router/tests/all/resiliencehub_resource_grouping_recommendations.rs`.
// --------------------------------------------------------------------------------

/// The `GroupingRecommendationStatusType` of a recommendation nobody has decided
/// about, written out here rather than read from `crate::state` so a wrong value in
/// `src/` cannot make this section pass (the modelled enum is
/// `Accepted | Rejected | PendingDecision`, `smithy_query query="shape"
/// shape="GroupingRecommendationStatusType"`).
const PENDING_DECISION: &str = "PendingDecision";

/// The two `GroupingRecommendationConfidenceLevel` values, written out here for the
/// same reason (`smithy_query query="shape"
/// shape="GroupingRecommendationConfidenceLevel"`).
const CONFIDENCE_HIGH: &str = "High";
const CONFIDENCE_MEDIUM: &str = "Medium";

/// Every `GroupingRecommendationRejectionReason` value — "all the reasons available
/// for rejecting a grouping recommendation", which is what
/// `GroupingRecommendation$recommendationReasons` reports (`smithy_query query="doc"
/// shape="GroupingRecommendation" member="recommendationReasons"`; the values are
/// `query="shape" shape="GroupingRecommendationRejectionReason"`).
const REJECTION_REASONS: [&str; 4] = [
    "DistinctBusinessPurpose",
    "DistinctUserGroupHandling",
    "Other",
    "SeparateDataConcern",
];

/// The Application Component type this service gives a component it proposes without
/// a tier: the application-wide type from the Resilience Hub user guide's "Grouping
/// resources in an AppComponent" list.
const PROPOSED_COMPONENT_TYPE: &str = "AWS::ResilienceHub::AppCommonAppComponent";

/// The resource type every mapping in this section names — one entry of the service's
/// supported-resources catalogue.
const GROUPED_RESOURCE_TYPE: &str = "AWS::S3::Bucket";

/// Map one resource into the draft version of `app_arn`: `identifier` as its
/// `logicalResourceId$identifier`, `source` as the other members of that logical id
/// (which is what names the source the resource was defined in), and `components` as
/// the Application Components it is grouped into.
async fn map_a_resource(
    router: &MultiServiceRouter,
    app_arn: &str,
    identifier: &str,
    source: &[(&str, &str)],
    components: &[&str],
) {
    let mut logical = serde_json::Map::new();
    logical.insert("identifier".to_string(), json!(identifier));
    for (member, value) in source {
        logical.insert((*member).to_string(), json!(value));
    }
    post(
        router,
        "/create-app-version-resource",
        &json!({
            "appArn": app_arn,
            "logicalResourceId": Value::Object(logical),
            "physicalResourceId": format!("physical-{identifier}"),
            "resourceType": GROUPED_RESOURCE_TYPE,
            "appComponents": components,
        }),
    )
    .await
    .ok(identifier);
}

/// `ListResourceGroupingRecommendations` for one application.
async fn list_grouping_recommendations(router: &MultiServiceRouter, app_arn: &str) -> Reply {
    get(
        router,
        &format!("/list-resource-grouping-recommendations?appArn={app_arn}"),
    )
    .await
}

/// The `groupingRecommendations` of a successful listing.
fn reported_recommendations(reply: &Reply, case: &str) -> Vec<Value> {
    reply.ok(case)["groupingRecommendations"]
        .as_array()
        .unwrap_or_else(|| {
            panic!(
                "case {case:?}: groupingRecommendations is @required, got {:?}",
                reply.body
            )
        })
        .clone()
}

/// The `resourceName`s one recommendation groups, sorted: WHICH resources it groups is
/// the rule, the order it lists them in is not.
fn grouped_resource_names(recommendation: &Value) -> Vec<String> {
    let mut names: Vec<String> = recommendation["resources"]
        .as_array()
        .expect("resources is @required")
        .iter()
        .map(|resource| {
            resource["resourceName"]
                .as_str()
                .expect("resourceName is @required")
                .to_string()
        })
        .collect();
    names.sort();
    names
}

/// One resource a row of the table below maps.
struct GroupedResource {
    identifier: &'static str,
    /// The `logicalResourceId` members, besides `identifier`, that name its source.
    source: &'static [(&'static str, &'static str)],
    components: &'static [&'static str],
}

/// What one recommendation of a row is expected to say.
struct ExpectedGrouping {
    /// The `appComponentId` and `appComponentName` of the component it proposes.
    component: &'static str,
    /// The `resourceName`s it groups, sorted.
    resources: &'static [&'static str],
    confidence: &'static str,
    score: f64,
}

/// One row: an application's resources, and the recommendations an analysis of them
/// produces.
struct GroupingRow {
    case: &'static str,
    resources: &'static [GroupedResource],
    expected: &'static [ExpectedGrouping],
}

/// The analysis recommends grouping the resources one source defined together, and
/// nothing else. The rows vary the `logicalResourceId` member that names the source,
/// how many resources share one, how many sources there are and how the resources are
/// grouped already — the recorded case is one row of this table.
#[tokio::test]
async fn a_grouping_recommendation_groups_the_resources_one_source_defined_together() {
    let rows: &[GroupingRow] = &[
        GroupingRow {
            case: "two resources of one CloudFormation stack",
            resources: &[
                GroupedResource {
                    identifier: "Orders",
                    source: &[("logicalStackName", "orders-stack")],
                    components: &["appcommon"],
                },
                GroupedResource {
                    identifier: "Invoices",
                    source: &[("logicalStackName", "orders-stack")],
                    components: &["appcommon"],
                },
            ],
            expected: &[ExpectedGrouping {
                component: "grouping-orders-stack",
                resources: &["Invoices", "Orders"],
                confidence: CONFIDENCE_HIGH,
                score: 1.0,
            }],
        },
        GroupingRow {
            case: "two resources of one Terraform state file",
            resources: &[
                GroupedResource {
                    identifier: "TfOne",
                    source: &[("terraformSourceName", "main.tfstate")],
                    components: &["appcommon"],
                },
                GroupedResource {
                    identifier: "TfTwo",
                    source: &[("terraformSourceName", "main.tfstate")],
                    components: &["appcommon"],
                },
            ],
            expected: &[ExpectedGrouping {
                // `.` is not a character the modelled `EntityName255` carries.
                component: "grouping-main-tfstate",
                resources: &["TfOne", "TfTwo"],
                confidence: CONFIDENCE_HIGH,
                score: 1.0,
            }],
        },
        GroupingRow {
            case: "two resources of one Amazon EKS cluster namespace",
            resources: &[
                GroupedResource {
                    identifier: "EksOne",
                    source: &[("eksSourceName", "payments-namespace")],
                    components: &["appcommon"],
                },
                GroupedResource {
                    identifier: "EksTwo",
                    source: &[("eksSourceName", "payments-namespace")],
                    components: &["appcommon"],
                },
            ],
            expected: &[ExpectedGrouping {
                component: "grouping-payments-namespace",
                resources: &["EksOne", "EksTwo"],
                confidence: CONFIDENCE_HIGH,
                score: 1.0,
            }],
        },
        GroupingRow {
            case: "two resources of one resource group",
            resources: &[
                GroupedResource {
                    identifier: "RgOne",
                    source: &[("resourceGroupName", "shared-group")],
                    components: &["appcommon"],
                },
                GroupedResource {
                    identifier: "RgTwo",
                    source: &[("resourceGroupName", "shared-group")],
                    components: &["appcommon"],
                },
            ],
            expected: &[ExpectedGrouping {
                component: "grouping-shared-group",
                resources: &["RgOne", "RgTwo"],
                confidence: CONFIDENCE_HIGH,
                score: 1.0,
            }],
        },
        GroupingRow {
            case: "a stack and a Terraform state file that share a name",
            resources: &[
                GroupedResource {
                    identifier: "AlikeStackOne",
                    source: &[("logicalStackName", "alike")],
                    components: &["appcommon"],
                },
                GroupedResource {
                    identifier: "AlikeStackTwo",
                    source: &[("logicalStackName", "alike")],
                    components: &["appcommon"],
                },
                GroupedResource {
                    identifier: "AlikeTfOne",
                    source: &[("terraformSourceName", "alike")],
                    components: &["appcommon"],
                },
                GroupedResource {
                    identifier: "AlikeTfTwo",
                    source: &[("terraformSourceName", "alike")],
                    components: &["appcommon"],
                },
            ],
            // Two sources, so two groupings — and two proposed components, which
            // cannot share one name.
            expected: &[
                ExpectedGrouping {
                    component: "grouping-alike",
                    resources: &["AlikeStackOne", "AlikeStackTwo"],
                    confidence: CONFIDENCE_HIGH,
                    score: 1.0,
                },
                ExpectedGrouping {
                    component: "grouping-alike-2",
                    resources: &["AlikeTfOne", "AlikeTfTwo"],
                    confidence: CONFIDENCE_HIGH,
                    score: 1.0,
                },
            ],
        },
        GroupingRow {
            case: "one resource alone in its stack",
            resources: &[GroupedResource {
                identifier: "Lonely",
                source: &[("logicalStackName", "lonely-stack")],
                components: &["appcommon"],
            }],
            expected: &[],
        },
        GroupingRow {
            case: "resources that name no source at all",
            resources: &[
                GroupedResource {
                    identifier: "Sourceless",
                    source: &[],
                    components: &["appcommon"],
                },
                GroupedResource {
                    identifier: "AlsoSourceless",
                    source: &[],
                    components: &["appcommon"],
                },
            ],
            expected: &[],
        },
        GroupingRow {
            case: "one stack whose resources are grouped together already",
            resources: &[
                GroupedResource {
                    identifier: "GroupedOne",
                    source: &[("logicalStackName", "grouped-stack")],
                    components: &["orders"],
                },
                GroupedResource {
                    identifier: "GroupedTwo",
                    source: &[("logicalStackName", "grouped-stack")],
                    components: &["orders"],
                },
            ],
            expected: &[],
        },
        GroupingRow {
            case: "one stack where one resource is grouped and the other is not",
            resources: &[
                GroupedResource {
                    identifier: "HalfGroupedOne",
                    source: &[("logicalStackName", "half-stack")],
                    components: &["orders"],
                },
                GroupedResource {
                    identifier: "HalfGroupedTwo",
                    source: &[("logicalStackName", "half-stack")],
                    components: &["appcommon"],
                },
            ],
            expected: &[ExpectedGrouping {
                component: "grouping-half-stack",
                resources: &["HalfGroupedOne", "HalfGroupedTwo"],
                // Accepting it moves a resource out of a grouping the caller chose.
                confidence: CONFIDENCE_MEDIUM,
                score: 0.5,
            }],
        },
    ];

    let (router, engine) = emulator_and_engine();
    let reasons: BTreeSet<String> = REJECTION_REASONS
        .iter()
        .map(|reason| (*reason).to_string())
        .collect();

    for (index, row) in rows.iter().enumerate() {
        let app_arn = create_an_app(&router, &format!("grouping-recs-{index}")).await;
        for resource in row.resources {
            map_a_resource(
                &router,
                &app_arn,
                resource.identifier,
                resource.source,
                resource.components,
            )
            .await;
        }
        let started = start_grouping_task(&router, &app_arn).await;
        started.ok(row.case);
        finish_the_grouping_task(&engine, &app_arn, &member(&started, "groupingId"));

        let listed = list_grouping_recommendations(&router, &app_arn).await;
        let reported = reported_recommendations(&listed, row.case);
        assert_eq!(
            reported.len(),
            row.expected.len(),
            "case {:?}: expected {} grouping recommendation(s), got {reported:?}",
            row.case,
            row.expected.len()
        );
        let mut handles = BTreeSet::new();
        for (expected, actual) in row.expected.iter().zip(reported.iter()) {
            let case = format!("{} / {}", row.case, expected.component);
            assert_eq!(
                actual["groupingAppComponent"]["appComponentName"].as_str(),
                Some(expected.component),
                "case {case:?}: the proposed component is named for the source, got {actual:?}"
            );
            assert_eq!(
                actual["groupingAppComponent"]["appComponentId"].as_str(),
                Some(expected.component),
                "case {case:?}: the proposed component is addressed by that name, got {actual:?}"
            );
            assert_eq!(
                actual["groupingAppComponent"]["appComponentType"].as_str(),
                Some(PROPOSED_COMPONENT_TYPE),
                "case {case:?}: the proposed component's type, got {actual:?}"
            );
            let expected_names: Vec<String> = expected
                .resources
                .iter()
                .map(|name| (*name).to_string())
                .collect();
            assert_eq!(
                grouped_resource_names(actual),
                expected_names,
                "case {case:?}: the resources that source defined together, got {actual:?}"
            );
            assert_eq!(
                actual["confidenceLevel"].as_str(),
                Some(expected.confidence),
                "case {case:?}: the confidence the analysis has in it, got {actual:?}"
            );
            assert_eq!(
                actual["score"].as_f64(),
                Some(expected.score),
                "case {case:?}: the score beside that confidence, got {actual:?}"
            );
            assert_eq!(
                actual["status"].as_str(),
                Some(PENDING_DECISION),
                "case {case:?}: nobody has decided about it yet, got {actual:?}"
            );
            assert!(
                actual
                    .get("rejectionReason")
                    .is_none_or(serde_json::Value::is_null),
                "case {case:?}: nobody has rejected it, so it states no reason, got {actual:?}"
            );
            let reported_reasons: BTreeSet<String> = actual["recommendationReasons"]
                .as_array()
                .expect("recommendationReasons is @required")
                .iter()
                .map(|reason| reason.as_str().expect("a String255 reason").to_string())
                .collect();
            assert_eq!(
                reported_reasons, reasons,
                "case {case:?}: the reasons available for rejecting it, got {actual:?}"
            );
            assert!(
                actual["creationTime"].as_f64().is_some_and(|at| at > 0.0),
                "case {case:?}: the instant the analysis produced it, got {actual:?}"
            );
            let handle = actual["groupingRecommendationId"]
                .as_str()
                .expect("groupingRecommendationId is @required")
                .to_string();
            assert!(
                is_uuid(&handle),
                "case {case:?}: an opaque server-minted handle, got {actual:?}"
            );
            assert!(
                handles.insert(handle),
                "case {case:?}: each recommendation has its own handle, got {reported:?}"
            );
            for resource in actual["resources"]
                .as_array()
                .expect("resources is @required")
            {
                // Every grouped resource is the STORED one: its own type, its own
                // physical identifier, and the components it sits in today.
                assert_eq!(
                    resource["resourceType"].as_str(),
                    Some(GROUPED_RESOURCE_TYPE),
                    "case {case:?}: the resource's own type, got {resource:?}"
                );
                let name = resource["resourceName"]
                    .as_str()
                    .expect("resourceName is @required");
                assert_eq!(
                    resource["physicalResourceId"]["identifier"].as_str(),
                    Some(format!("physical-{name}").as_str()),
                    "case {case:?}: the resource's own physical identifier, got {resource:?}"
                );
                assert!(
                    resource["sourceAppComponentIds"]
                        .as_array()
                        .is_some_and(|ids| !ids.is_empty()),
                    "case {case:?}: the components it is grouped into today, got {resource:?}"
                );
            }
        }
    }
}

/// A listing reports what a task SETTLED: nothing for an application nothing has
/// analysed, nothing while a task runs, and the analysis's output from its end on. It
/// is a read, so two listings answer identically and the task history is as the starts
/// left it; and an analysis started after that one ended replaces the recommendations
/// when IT ends.
#[tokio::test]
async fn grouping_recommendations_are_what_the_finished_analysis_produced() {
    let (router, engine) = emulator_and_engine();
    let app_arn = create_an_app(&router, "grouping-recs-clock").await;
    for identifier in ["First", "Second"] {
        map_a_resource(
            &router,
            &app_arn,
            identifier,
            &[("logicalStackName", "one-stack")],
            &["appcommon"],
        )
        .await;
    }

    let before = list_grouping_recommendations(&router, &app_arn).await;
    assert!(
        reported_recommendations(&before, "before any task").is_empty(),
        "case \"before any task\": an application nothing has analysed has no grouping \
         recommendation, got {:?}",
        before.body
    );

    let started = start_grouping_task(&router, &app_arn).await;
    started.ok("the start");
    let first_task = member(&started, "groupingId");
    let running = list_grouping_recommendations(&router, &app_arn).await;
    assert!(
        reported_recommendations(&running, "while the task runs").is_empty(),
        "case \"while the task runs\": an analysis that has not finished has produced \
         nothing, got {:?}",
        running.body
    );

    finish_the_grouping_task(&engine, &app_arn, &first_task);
    let listed = list_grouping_recommendations(&router, &app_arn).await;
    let first_round = reported_recommendations(&listed, "the finished analysis");
    assert_eq!(
        first_round.len(),
        1,
        "case \"the finished analysis\": the one stack's grouping, got {first_round:?}"
    );
    let first_handle = first_round[0]["groupingRecommendationId"].clone();

    let again = list_grouping_recommendations(&router, &app_arn).await;
    assert_eq!(
        reported_recommendations(&again, "a second listing"),
        first_round,
        "case \"a second listing\": a read answers identically, got {:?}",
        again.body
    );
    assert_eq!(
        remembered_grouping_tasks(&engine, &app_arn),
        1,
        "case \"a second listing\": a read records no task of its own"
    );

    // A second analysis, over a template that has grown a second stack, replaces what
    // the application's recommendations are once IT has ended.
    for identifier in ["ThirdOne", "ThirdTwo"] {
        map_a_resource(
            &router,
            &app_arn,
            identifier,
            &[("logicalStackName", "second-stack")],
            &["appcommon"],
        )
        .await;
    }
    let restarted = start_grouping_task(&router, &app_arn).await;
    restarted.ok("the second analysis");
    let second_task = member(&restarted, "groupingId");
    assert_ne!(
        second_task, first_task,
        "case \"the second analysis\": a start after the first ended mints a new task"
    );
    assert_eq!(
        reported_recommendations(
            &list_grouping_recommendations(&router, &app_arn).await,
            "while the second analysis runs",
        ),
        first_round,
        "case \"while the second analysis runs\": the ended analysis's output stands until \
         the running one produces its own"
    );

    finish_the_grouping_task(&engine, &app_arn, &second_task);
    let second_listing = list_grouping_recommendations(&router, &app_arn).await;
    let second_round = reported_recommendations(&second_listing, "the second analysis ended");
    assert_eq!(
        second_round.len(),
        2,
        "case \"the second analysis ended\": both stacks' groupings, got {second_round:?}"
    );
    assert!(
        second_round
            .iter()
            .all(|recommendation| recommendation["groupingRecommendationId"] != first_handle),
        "case \"the second analysis ended\": its own recommendations, not the earlier task's, \
         got {second_round:?}"
    );
}

/// An application this service holds none of has no grouping recommendation to report:
/// an empty page would say the application has none, which is not what "there is no
/// such application" means. The rows are the same forms the task section refuses.
#[tokio::test]
async fn an_application_this_service_holds_none_of_has_no_grouping_recommendations() {
    let (router, engine) = emulator_and_engine();

    let live = create_an_app(&router, "grouping-recs-live").await;
    let deleted = create_an_app(&router, "grouping-recs-deleted").await;
    for identifier in ["Doomed", "AlsoDoomed"] {
        map_a_resource(
            &router,
            &deleted,
            identifier,
            &[("logicalStackName", "doomed-stack")],
            &["appcommon"],
        )
        .await;
    }
    let doomed = start_grouping_task(&router, &deleted).await;
    doomed.ok("seeding the application to delete");
    finish_the_grouping_task(&engine, &deleted, &member(&doomed, "groupingId"));
    assert_eq!(
        reported_recommendations(
            &list_grouping_recommendations(&router, &deleted).await,
            "before the delete",
        )
        .len(),
        1,
        "case \"before the delete\": the analysis of the application that is about to go"
    );
    post(&router, "/delete-app", &json!({"appArn": deleted}))
        .await
        .ok("deleting the application");

    let resource = format!("app/{}", "00000000-0000-4000-8000-000000000000");
    let rows: Vec<(&str, String)> = vec![
        ("an application deleted since", deleted.clone()),
        (
            "an application id nothing was created under",
            format!("arn:aws:resiliencehub:{REGION}:{ACCOUNT}:{resource}"),
        ),
        (
            "the live application id in another Region",
            format!("arn:aws:resiliencehub:eu-west-1:{ACCOUNT}:{resource}"),
        ),
        ("one character past the live ARN", format!("{live}0")),
    ];

    for (case, app_arn) in rows {
        refused_as_not_found(
            &list_grouping_recommendations(&router, &app_arn).await,
            case,
            &app_not_found_sentence(&app_arn),
        );
    }

    // An application that resolved and has had no analysis reports an EMPTY list, not
    // a refusal: it exists, it just has no recommendation yet.
    let empty = list_grouping_recommendations(&router, &live).await;
    assert!(
        reported_recommendations(&empty, "the live application").is_empty(),
        "case \"the live application\": an application nothing has analysed has no grouping \
         recommendation, got {:?}",
        empty.body
    );
}

