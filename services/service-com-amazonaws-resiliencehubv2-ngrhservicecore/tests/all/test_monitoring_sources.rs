// SPDX-License-Identifier: CC0-1.0

//! Attaching monitoring sources to a test, end to end over HTTP: `PutTestSources` ->
//! `ListTestSources` -> `DeleteTestSources`.
//!
//! THE RULE: a SUCCESS-CRITERIA source is the alarm that decides whether a test run passed,
//! so the service writes one only when the IAM role its `permissionModel` names could read
//! that alarm — it needs `cloudwatch:DescribeAlarms` and `cloudwatch:DescribeAlarmHistory` —
//! and a role missing one of them is refused HTTP 400 `ValidationException` naming the FIRST
//! action it is missing: `The service IAM role is missing the <action> permission, required
//! for success-criteria evaluation. Add <action> to that role, then retry.` The put is
//! transactional, so a refused call writes nothing and the test's sources read back exactly as
//! they were. The verdict is taken per call against the account's own IAM records, so an
//! `iam:PutRolePolicy` that grants what a refusal named flips the very same request from
//! refused to served. An OBSERVABILITY source is "included for visibility only", so it
//! carries no such requirement.
//!
//! What follows from the same reading:
//!
//! * a stored source reads back through `ListTestSources` under the member its type names,
//!   with the alarm's name, Region and owning account taken from the alarm ARN itself;
//! * a source is keyed by the alarm it names — "adds or updates" — so a put naming an alarm
//!   the test already carries updates that source instead of adding a second one for it;
//! * a reader of a test's sources reports at most 25 of them (`TestSourceSummaryList`,
//!   `@length ..25`), so a put that would take a test past that ceiling is refused
//!   `ServiceQuotaExceededException` (HTTP 402) and writes nothing;
//! * both operations address the test by the pair (`serviceArn`, `testId`), so an ARN naming
//!   no service and an id naming no test of it are each `ResourceNotFoundException`
//!   (HTTP 404) rather than an empty list;
//! * a listing reports the sources the test carries NOW, so a source `DeleteTestSources`
//!   removed is a member of no later listing, filtered or not — and a removal of a source the
//!   test does not carry is a no-op, because that operation is "transactional and idempotent".
//!
//! Both services run on ONE engine here, because the role records this service reads are the
//! very ones IAM's own `CreateRole` and `PutRolePolicy` wrote: every policy below is installed
//! through IAM's wire path, never by reaching into state.
//!
//! The suites are TABLES over what the rule generalises over: which grants the role carries
//! and how the document spells them, which actions are missing, the type of each source, how
//! many sources one call states, and the Region, account and alarm name the ARN carries.

use std::sync::Arc;

use serde_json::{json, Value};
use service_com_amazonaws_resiliencehubv2_ngrhservicecore::state::{
    missing_permission_message, SUCCESS_CRITERIA_ALARM_ACTIONS, TEST_NOT_FOUND_MESSAGE,
};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request below is signed for, and the one ARNs are minted in.
const REGION: &str = "us-east-1";

/// The catalog id of the template every test below is configured from: the one whose
/// precondition is none, so a service with no resilience policy can carry it.
const DEPENDENCY_VALIDATION_TEMPLATE: &str = "aws-dependency-validation:rtdep001";

/// The alarm most rows name, of the modelled `CloudWatchAlarmArn` form.
const ALARM: &str = "arn:aws:cloudwatch:us-east-1:000000000000:alarm:CheckoutLatency";

/// A second alarm, so a row can state more than one source.
const OTHER_ALARM: &str = "arn:aws:cloudwatch:us-east-1:000000000000:alarm:OrdersFiveHundreds";

/// A third alarm, so a removal can name a subset of more than two sources.
const THIRD_ALARM: &str = "arn:aws:cloudwatch:eu-west-1:000000000000:alarm:CartErrors";

/// An alarm no row ever attaches: what a removal of a source the test does not carry names.
const UNATTACHED_ALARM: &str = "arn:aws:cloudwatch:us-east-1:000000000000:alarm:NeverAttached";

/// Both services on ONE engine: this service reads the records IAM's handlers wrote.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_resiliencehubv2_ngrhservicecore::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`. Signature
/// verification is off for these tests, so the value only has to parse.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDTESTONLY00000000/20260101/{REGION}/{signing_name}\
         /aws4_request, SignedHeaders=host;x-amz-date, Signature=0123456789abcdef"
    )
}

async fn send(
    router: &MultiServiceRouter,
    signing_name: &str,
    method: &str,
    uri: &str,
    content_type: &str,
    body: String,
) -> (u16, String) {
    let request = http::Request::builder()
        .method(method)
        .uri(uri)
        .header("authorization", authorization(signing_name))
        .header("content-type", content_type)
        .body(bytes::Bytes::from(body))
        .expect("a valid test request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (
        status,
        String::from_utf8_lossy(&response.into_body()).to_string(),
    )
}

/// Drive one `awsQuery` IAM action: `POST /` with the parameters in the form body.
///
/// Every value passed below is free of `&`, `=`, `+` and `%`, so it travels as written.
async fn iam(router: &MultiServiceRouter, action: &str, parameters: &[(&str, &str)]) -> String {
    let mut body = format!("Action={action}&Version=2010-05-08");
    for (key, value) in parameters {
        body.push_str(&format!("&{key}={value}"));
    }
    let (status, text) = send(
        router,
        "iam",
        "POST",
        "https://iam.amazonaws.com/",
        "application/x-www-form-urlencoded",
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "IAM {action} must answer 200, got {status} {text}"
    );
    text
}

/// Drive one resiliencehubv2 operation over its own restJson1 path space.
async fn v2(router: &MultiServiceRouter, path: &str, body: Option<Value>) -> (u16, Value) {
    let method = if body.is_some() { "POST" } else { "GET" };
    let payload = body
        .map(|value| serde_json::to_string(&value).expect("a JSON body serializes"))
        .unwrap_or_default();
    let (status, text) = send(
        router,
        "resiliencehub",
        method,
        &format!("https://resiliencehub.{REGION}.amazonaws.com{path}"),
        "application/json",
        payload,
    )
    .await;
    let parsed = if text.is_empty() {
        Value::Null
    } else {
        serde_json::from_str(&text).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The restJson1 error code, without the namespace the envelope may prefix.
fn error_code(body: &Value) -> String {
    body["__type"]
        .as_str()
        .unwrap_or("<no __type>")
        .rsplit(['#', ':'])
        .next()
        .unwrap_or("<no __type>")
        .to_string()
}

/// The trust policy a role this service can assume carries.
fn admitting_trust_policy() -> String {
    "{\"Version\":\"2012-10-17\",\"Statement\":[{\"Effect\":\"Allow\",\"Principal\":\
     {\"Service\":\"resiliencehub.amazonaws.com\"},\"Action\":\"sts:AssumeRole\"}]}"
        .to_string()
}

/// An identity policy allowing `actions` (each already quoted) on every resource.
fn identity_policy(actions: &str) -> String {
    format!(
        "{{\"Version\":\"2012-10-17\",\"Statement\":[{{\"Effect\":\"Allow\",\
         \"Action\":{actions},\"Resource\":\"*\"}}]}}"
    )
}

/// Create a role named `role` that trusts this service and carries no permissions at all.
async fn create_role(router: &MultiServiceRouter, role: &str) {
    iam(
        router,
        "CreateRole",
        &[
            ("RoleName", role),
            ("AssumeRolePolicyDocument", &admitting_trust_policy()),
        ],
    )
    .await;
}

/// Embed `document` on `role` under `policy_name`, through IAM's own wire path.
async fn grant(router: &MultiServiceRouter, role: &str, policy_name: &str, document: &str) {
    iam(
        router,
        "PutRolePolicy",
        &[
            ("RoleName", role),
            ("PolicyName", policy_name),
            ("PolicyDocument", document),
        ],
    )
    .await;
}

/// Create a service whose invoker role is `role`, and answer its minted ARN.
async fn create_service(router: &MultiServiceRouter, case: &str, name: &str, role: &str) -> String {
    let (status, body) = v2(
        router,
        "/v2/create-service",
        Some(json!({
            "name": name,
            "regions": [REGION],
            "permissionModel": {"invokerRoleName": role},
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateService expected 200, got {status} {body:?}"
    );
    body["service"]["serviceArn"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no service.serviceArn in {body:?}"))
        .to_string()
}

/// Configure the dependency-validation test on `service_arn` and answer its `testId`.
async fn create_test(router: &MultiServiceRouter, case: &str, service_arn: &str) -> String {
    let template =
        format!("arn:aws:resiliencehub:{REGION}:aws:test-template/{DEPENDENCY_VALIDATION_TEMPLATE}");
    let (status, body) = v2(
        router,
        "/v2/create-test",
        Some(json!({
            "serviceArn": service_arn,
            "testTemplateArn": template,
            "parameters": {"region": [REGION]},
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: CreateTest expected 200, got {status} {body:?}"
    );
    body["test"]["testId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no test.testId in {body:?}"))
        .to_string()
}

/// A service with a test on it, under an invoker role carrying `granted` (none when empty).
struct Configured {
    router: MultiServiceRouter,
    service_arn: String,
    test_id: String,
    role: String,
}

async fn configured(case: &str, role: &str) -> Configured {
    let router = emulator();
    create_role(&router, role).await;
    let service_arn = create_service(&router, case, "SourcesUnderTest", role).await;
    let test_id = create_test(&router, case, &service_arn).await;
    Configured {
        router,
        service_arn,
        test_id,
        role: role.to_string(),
    }
}

impl Configured {
    async fn put(&self, sources: Value) -> (u16, Value) {
        v2(
            &self.router,
            "/v2/put-test-sources",
            Some(json!({
                "serviceArn": self.service_arn,
                "testId": self.test_id,
                "testSources": sources,
            })),
        )
        .await
    }

    /// `DeleteTestSources` over its own route, with the sources the call states.
    async fn delete(&self, sources: Value) -> (u16, Value) {
        v2(
            &self.router,
            "/v2/delete-test-sources",
            Some(json!({
                "serviceArn": self.service_arn,
                "testId": self.test_id,
                "testSources": sources,
            })),
        )
        .await
    }

    /// `ListTestSources`, optionally filtered by `type`.
    async fn list(&self, filter: Option<&str>) -> (u16, Value) {
        let mut uri = format!(
            "/v2/tests/{}/sources?serviceArn={}",
            self.test_id, self.service_arn
        );
        if let Some(filter) = filter {
            uri.push_str(&format!("&type={filter}"));
        }
        v2(&self.router, &uri, None).await
    }

    /// Every configured source as (member, alarmArn), in the order the listing reports them.
    async fn listed(&self, case: &str) -> Vec<(String, String)> {
        let (status, body) = self.list(None).await;
        assert_eq!(
            status, 200,
            "case {case:?}: ListTestSources expected 200, got {status} {body:?}"
        );
        reported(case, &body)
    }

    async fn grant(&self, policy_name: &str, actions: &str) {
        grant(
            &self.router,
            &self.role,
            policy_name,
            &identity_policy(actions),
        )
        .await;
    }
}

/// The (member, alarmArn) pairs a `ListTestSources` body reports.
fn reported(case: &str, body: &Value) -> Vec<(String, String)> {
    body["testSources"]
        .as_array()
        .unwrap_or_else(|| panic!("case {case:?}: no testSources array in {body:?}"))
        .iter()
        .map(|source| {
            let (member, summary) = source
                .as_object()
                .and_then(|object| object.iter().next())
                .unwrap_or_else(|| panic!("case {case:?}: a source states one member: {source:?}"));
            (
                member.clone(),
                summary["alarmArn"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

/// One `successCriteriaAlarm` source naming `alarm`.
fn success_criteria(alarm: &str) -> Value {
    json!([{"successCriteriaAlarm": {"alarmArn": alarm}}])
}

/// One row of the round-trip table: the sources one put states, and every source the listing
/// reports once that put has been applied.
struct Round {
    case: &'static str,
    sources: Value,
    expected: Vec<(&'static str, &'static str)>,
}

/// Assert `body` is the 400 `ValidationException` that names `action` as the missing
/// permission.
fn assert_missing(case: &str, action: &str, status: u16, body: &Value) {
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400, got {status} {body:?}"
    );
    assert_eq!(
        error_code(body),
        "ValidationException",
        "case {case:?}: expected a ValidationException, got {body:?}"
    );
    let expected = missing_permission_message(action);
    assert_eq!(
        body["message"].as_str(),
        Some(expected.as_str()),
        "case {case:?}: expected message {expected:?}, got {:?}",
        body["message"]
    );
}

/// RULE: the refusal names the FIRST permission the invoker role is missing, and granting
/// what it named moves the next call on to the next one — until the role carries them all,
/// when the same put is served. Nothing is written while the call is refused.
#[tokio::test]
async fn a_put_is_refused_on_the_first_cloudwatch_permission_the_role_is_missing() {
    let staged = configured("staged grants", "rh-staged").await;

    // Granted so far: nothing at all. Each row grants exactly what the refusal before it
    // named, under a policy name IAM admits (`[\w+=,.@-]+`, which an action name is not).
    for (case, policy_name, expected) in [
        (
            "no CloudWatch permission",
            "first-grant",
            SUCCESS_CRITERIA_ALARM_ACTIONS[0],
        ),
        (
            "only the first action",
            "second-grant",
            SUCCESS_CRITERIA_ALARM_ACTIONS[1],
        ),
    ] {
        let (status, body) = staged.put(success_criteria(ALARM)).await;
        assert_missing(case, expected, status, &body);
        let listed = staged.listed(case).await;
        assert!(
            listed.is_empty(),
            "case {case:?}: a refused put stores nothing, got {listed:?}"
        );
        staged
            .grant(policy_name, &format!("\"{expected}\""))
            .await;
    }

    let (status, body) = staged.put(success_criteria(ALARM)).await;
    assert_eq!(
        status, 200,
        "with both actions granted the put is served, got {status} {body:?}"
    );
    let listed = staged.listed("both granted").await;
    assert_eq!(
        listed,
        vec![("successCriteriaAlarm".to_string(), ALARM.to_string())],
        "the stored source reads back through the listing, got {listed:?}"
    );
}

/// RULE over the class of documents that carry the permissions: what decides the put is
/// whether the role's policies could allow EACH action, however the document spells it — so a
/// wildcard over every action, over the namespace, or over a prefix of the name is as good as
/// the action itself, while a document about another namespace carries neither.
#[tokio::test]
async fn whichever_spelling_covers_the_actions_is_enough() {
    let rows: [(&str, &str, Option<&str>); 6] = [
        (
            "both actions, spelled out",
            "[\"cloudwatch:DescribeAlarms\",\"cloudwatch:DescribeAlarmHistory\"]",
            None,
        ),
        ("every action there is", "\"*\"", None),
        ("every action of the namespace", "\"cloudwatch:*\"", None),
        (
            "a prefix wildcard covering both",
            "\"cloudwatch:DescribeAlarm*\"",
            None,
        ),
        (
            "another namespace only",
            "\"logs:*\"",
            Some(SUCCESS_CRITERIA_ALARM_ACTIONS[0]),
        ),
        (
            "the second action only",
            "\"cloudwatch:DescribeAlarmHistory\"",
            Some(SUCCESS_CRITERIA_ALARM_ACTIONS[0]),
        ),
    ];

    for (case, actions, missing) in rows {
        let fixture = configured(case, "rh-spelling").await;
        fixture.grant("reader", actions).await;
        let (status, body) = fixture.put(success_criteria(ALARM)).await;
        match missing {
            Some(action) => {
                assert_missing(case, action, status, &body);
                assert!(
                    fixture.listed(case).await.is_empty(),
                    "case {case:?}: a refused put stores nothing"
                );
            }
            None => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the put to be served, got {status} {body:?}"
                );
                assert_eq!(
                    fixture.listed(case).await,
                    vec![("successCriteriaAlarm".to_string(), ALARM.to_string())],
                    "case {case:?}: the stored source reads back"
                );
            }
        }
    }
}

/// RULE, at its edge: the requirement is the SUCCESS-CRITERIA alarm's, because that alarm
/// decides whether a run passed. An observability alarm is carried for visibility only, so a
/// role with no CloudWatch permission at all attaches one — and the same role is still refused
/// the success-criteria source in the same list.
#[tokio::test]
async fn an_observability_source_needs_no_cloudwatch_permission() {
    let fixture = configured("observability only", "rh-observability").await;
    let (status, body) = fixture
        .put(json!([{"observabilityAlarm": {"alarmArn": ALARM}}]))
        .await;
    assert_eq!(
        status, 200,
        "an observability source is attached under a role with no grants, got {status} {body:?}"
    );
    assert_eq!(
        fixture.listed("observability only").await,
        vec![("observabilityAlarm".to_string(), ALARM.to_string())],
        "the observability source reads back"
    );

    // One success-criteria source anywhere in the list brings the requirement back, and the
    // refusal leaves what was already stored untouched.
    let (status, body) = fixture
        .put(json!([
            {"observabilityAlarm": {"alarmArn": OTHER_ALARM}},
            {"successCriteriaAlarm": {"alarmArn": ALARM}},
        ]))
        .await;
    assert_missing(
        "a list carrying a success-criteria source",
        SUCCESS_CRITERIA_ALARM_ACTIONS[0],
        status,
        &body,
    );
    assert_eq!(
        fixture.listed("after the refusal").await,
        vec![("observabilityAlarm".to_string(), ALARM.to_string())],
        "the refused put wrote none of its sources"
    );
}

/// RULE: what a put stores reads back through the listing — under the member its type names,
/// with the alarm's name, Region and account taken from the ARN — and a source is keyed by its
/// alarm, so a put naming an alarm the test already carries UPDATES that one source.
#[tokio::test]
async fn stored_sources_read_back_through_the_listing() {
    let fixture = configured("round trip", "rh-roundtrip").await;
    fixture.grant("reader", "\"cloudwatch:*\"").await;

    // The rows vary what the rule generalises over: the type of each source, how many the
    // call states, and the Region, account and alarm name the ARN carries.
    let rows: [Round; 4] = [
        Round {
            case: "one success-criteria source",
            sources: success_criteria(ALARM),
            expected: vec![("successCriteriaAlarm", ALARM)],
        },
        Round {
            case: "a second alarm, of the other type",
            sources: json!([{"observabilityAlarm": {"alarmArn": OTHER_ALARM}}]),
            expected: vec![
                ("successCriteriaAlarm", ALARM),
                ("observabilityAlarm", OTHER_ALARM),
            ],
        },
        Round {
            case: "the first alarm again, now observability",
            sources: json!([{"observabilityAlarm": {"alarmArn": ALARM}}]),
            expected: vec![
                ("observabilityAlarm", ALARM),
                ("observabilityAlarm", OTHER_ALARM),
            ],
        },
        Round {
            case: "three sources at once, in other Regions and accounts",
            sources: json!([
                {"successCriteriaAlarm": {"alarmArn": ALARM}},
                {"successCriteriaAlarm": {
                    "alarmArn": "arn:aws:cloudwatch:eu-central-1:123456789012:alarm:orders-5xx"
                }},
                {"observabilityAlarm": {
                    "alarmArn":
                        "arn:aws-us-gov:cloudwatch:us-gov-west-1:210987654321:alarm:tier:1:p99"
                }},
            ]),
            expected: vec![
                ("successCriteriaAlarm", ALARM),
                ("observabilityAlarm", OTHER_ALARM),
                (
                    "successCriteriaAlarm",
                    "arn:aws:cloudwatch:eu-central-1:123456789012:alarm:orders-5xx",
                ),
                (
                    "observabilityAlarm",
                    "arn:aws-us-gov:cloudwatch:us-gov-west-1:210987654321:alarm:tier:1:p99",
                ),
            ],
        },
    ];

    for Round {
        case,
        sources,
        expected,
    } in rows
    {
        let (status, body) = fixture.put(sources).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the put to be served, got {status} {body:?}"
        );
        let listed = fixture.listed(case).await;
        let expected: Vec<(String, String)> = expected
            .into_iter()
            .map(|(member, alarm)| (member.to_string(), alarm.to_string()))
            .collect();
        assert_eq!(
            listed, expected,
            "case {case:?}: expected {expected:?}, got {listed:?}"
        );
    }

    // Every summary derives the alarm's name, Region and owning account from its ARN.
    let (status, body) = fixture.list(None).await;
    assert_eq!(status, 200, "ListTestSources expected 200, got {body:?}");
    for source in body["testSources"]
        .as_array()
        .expect("a testSources array")
        .iter()
    {
        let summary = source
            .as_object()
            .and_then(|object| object.values().next())
            .expect("one member");
        let arn = summary["alarmArn"].as_str().expect("an alarmArn");
        let fields: Vec<&str> = arn.splitn(6, ':').collect();
        let region = fields[3];
        let account = fields[4];
        let name = fields[5]
            .strip_prefix("alarm:")
            .expect("an alarm resource segment");
        assert_eq!(
            (
                summary["alarmName"].as_str(),
                summary["region"].as_str(),
                summary["accountId"].as_str()
            ),
            (Some(name), Some(region), Some(account)),
            "case {arn:?}: the summary reports the fields of the alarm ARN, got {summary:?}"
        );
        assert!(
            summary["createdAt"].is_number() || summary["createdAt"].is_string(),
            "case {arn:?}: the summary reports when the source was configured, got {summary:?}"
        );
    }

    // `type` "filter[s] sources by type": each value reports its own sources, and no value
    // reports them all.
    for (filter, expected) in [
        ("SUCCESS_CRITERIA", "successCriteriaAlarm"),
        ("OBSERVABILITY", "observabilityAlarm"),
    ] {
        let (status, body) = fixture.list(Some(filter)).await;
        assert_eq!(
            status, 200,
            "case {filter:?}: ListTestSources expected 200, got {status} {body:?}"
        );
        let listed = reported(filter, &body);
        assert!(
            !listed.is_empty() && listed.iter().all(|(member, _)| member == expected),
            "case {filter:?}: expected only {expected} sources, got {listed:?}"
        );
    }
}

/// RULE: a reader of a test's sources reports at most 25 of them, so the 26th is refused with
/// the quota error the operation models and nothing is written. A source naming an alarm the
/// test already carries is an update, so it never counts against the ceiling twice.
#[tokio::test]
async fn a_test_holds_no_more_sources_than_a_listing_can_report() {
    let fixture = configured("the ceiling", "rh-ceiling").await;
    fixture.grant("reader", "\"cloudwatch:*\"").await;

    // Five sources per call (`testSources` is modelled `@length 1..5`), five calls.
    for call in 0..5 {
        let sources: Vec<Value> = (0..5)
            .map(|index| {
                json!({"observabilityAlarm": {
                    "alarmArn": format!(
                        "arn:aws:cloudwatch:{REGION}:000000000000:alarm:bulk-{call}-{index}"
                    )
                }})
            })
            .collect();
        let (status, body) = fixture.put(json!(sources)).await;
        assert_eq!(
            status, 200,
            "call {call}: filling the test expected 200, got {status} {body:?}"
        );
    }
    assert_eq!(
        fixture.listed("full").await.len(),
        25,
        "the test holds the 25 sources the five calls stored"
    );

    // Re-stating one it already carries is an update, so it is still served at the ceiling.
    let (status, body) = fixture
        .put(json!([{"successCriteriaAlarm": {
            "alarmArn": format!("arn:aws:cloudwatch:{REGION}:000000000000:alarm:bulk-0-0")
        }}]))
        .await;
    assert_eq!(
        status, 200,
        "an update at the ceiling is served, got {status} {body:?}"
    );

    // One MORE alarm would take it past the ceiling.
    let (status, body) = fixture.put(success_criteria(ALARM)).await;
    assert_eq!(
        status, 402,
        "the 26th source expected HTTP 402, got {status} {body:?}"
    );
    assert_eq!(
        error_code(&body),
        "ServiceQuotaExceededException",
        "the 26th source is refused with the quota error, got {body:?}"
    );
    let listed = fixture.listed("at the ceiling").await;
    assert_eq!(
        listed.len(),
        25,
        "the refused put wrote nothing, got {listed:?}"
    );
    assert!(
        !listed.iter().any(|(_, alarm)| alarm == ALARM),
        "the refused put's source is not stored, got {listed:?}"
    );
}

/// RULE: both operations address the test by the pair (`serviceArn`, `testId`), so a value
/// naming no stored service and an id naming no test of it are each refused 404 — the service
/// by the identifier its ARN carries, the test by the rule the pair states — rather than
/// answered with an empty list.
#[tokio::test]
async fn an_unknown_service_or_test_is_refused() {
    let fixture = configured("unknown subjects", "rh-unknown").await;
    let absent_service =
        format!("arn:aws:resiliencehub:{REGION}:000000000000:service/Absent:ffffff");
    let absent_test = "00000000-0000-4000-8000-000000000000".to_string();

    // Each row is one reader of the pair, against one half of it that names nothing.
    let rows: [(&str, bool, String, String, &str); 4] = [
        (
            "a put on an unknown service",
            true,
            absent_service.clone(),
            fixture.test_id.clone(),
            "Service not found: ffffff",
        ),
        (
            "a listing of an unknown service",
            false,
            absent_service.clone(),
            fixture.test_id.clone(),
            "Service not found: ffffff",
        ),
        (
            "a put naming an unknown test",
            true,
            fixture.service_arn.clone(),
            absent_test.clone(),
            TEST_NOT_FOUND_MESSAGE,
        ),
        (
            "a listing of an unknown test",
            false,
            fixture.service_arn.clone(),
            absent_test,
            TEST_NOT_FOUND_MESSAGE,
        ),
    ];

    for (case, is_put, service_arn, test_id, message) in rows {
        let (status, body) = if is_put {
            v2(
                &fixture.router,
                "/v2/put-test-sources",
                Some(json!({
                    "serviceArn": service_arn,
                    "testId": test_id,
                    "testSources": success_criteria(ALARM),
                })),
            )
            .await
        } else {
            v2(
                &fixture.router,
                &format!("/v2/tests/{test_id}/sources?serviceArn={service_arn}"),
                None,
            )
            .await
        };
        assert_eq!(
            status, 404,
            "case {case:?}: expected HTTP 404, got {status} {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {case:?}: expected a ResourceNotFoundException, got {body:?}"
        );
        assert_eq!(
            body["message"].as_str(),
            Some(message),
            "case {case:?}: expected message {message:?}, got {:?}",
            body["message"]
        );
    }
}

/// One row of the removal table: the sources one `DeleteTestSources` call states, and every
/// source the listing reports once that call has been applied.
struct Removal {
    case: &'static str,
    sources: Value,
    expected: Vec<(&'static str, &'static str)>,
}

/// Assert `fixture` reports exactly `expected`, through the unfiltered listing and through each
/// value of the `type` filter — the filtered listing being the subset of the CURRENT set
/// carrying that type, and an empty subset an empty `testSources` list rather than a stale entry.
async fn assert_reports(fixture: &Configured, case: &str, expected: &[(&str, &str)]) {
    let expected_all: Vec<(String, String)> = expected
        .iter()
        .map(|(member, alarm)| (member.to_string(), alarm.to_string()))
        .collect();
    let listed = fixture.listed(case).await;
    assert_eq!(
        listed, expected_all,
        "case {case:?}: expected the listing to report {expected_all:?}, got {listed:?}"
    );

    // The two values of the modelled `TestSourceType` enum, each with the summary member a
    // source of that type is reported under (`smithy_query(query="shape",
    // shape="TestSourceType")` / `TestSourceSummary`).
    for (filter, member) in [
        ("SUCCESS_CRITERIA", "successCriteriaAlarm"),
        ("OBSERVABILITY", "observabilityAlarm"),
    ] {
        let (status, body) = fixture.list(Some(filter)).await;
        assert_eq!(
            status, 200,
            "case {case:?} filtered {filter:?}: expected HTTP 200, got {status} {body:?}"
        );
        assert!(
            body["testSources"].is_array(),
            "case {case:?} filtered {filter:?}: testSources is present even when empty, \
             got {body:?}"
        );
        let listed = reported(case, &body);
        let expected_filtered: Vec<(String, String)> = expected_all
            .iter()
            .filter(|(reported_member, _)| reported_member == member)
            .cloned()
            .collect();
        assert_eq!(
            listed, expected_filtered,
            "case {case:?} filtered {filter:?}: expected {expected_filtered:?}, got {listed:?}"
        );
    }
}

/// RULE: a listing reports the monitoring sources a test carries NOW, so a source
/// `DeleteTestSources` removed is a member of no later listing — unfiltered or filtered by
/// `type`, where a subset with no current source of that type is an empty `testSources` list —
/// while every source the removal did not name stays attached, and removing a source the test
/// does not carry is a no-op.
///
/// The rows vary what the rule generalises over: how many sources one call removes, which type
/// each carries, whether the call names a source the test holds, and whether it restates one
/// alarm twice.
#[tokio::test]
async fn a_removed_source_is_a_member_of_no_later_listing() {
    let fixture = configured("removal", "rh-removal").await;
    fixture.grant("reader", "\"cloudwatch:*\"").await;

    let (status, body) = fixture
        .put(json!([
            {"successCriteriaAlarm": {"alarmArn": ALARM}},
            {"observabilityAlarm": {"alarmArn": OTHER_ALARM}},
            {"successCriteriaAlarm": {"alarmArn": THIRD_ALARM}},
        ]))
        .await;
    assert_eq!(
        status, 200,
        "configuring the three sources expected 200, got {status} {body:?}"
    );
    assert_reports(
        &fixture,
        "before any removal",
        &[
            ("successCriteriaAlarm", ALARM),
            ("observabilityAlarm", OTHER_ALARM),
            ("successCriteriaAlarm", THIRD_ALARM),
        ],
    )
    .await;

    let rows: [Removal; 5] = [
        Removal {
            case: "a source the test does not carry",
            sources: json!([{"observabilityAlarm": {"alarmArn": UNATTACHED_ALARM}}]),
            expected: vec![
                ("successCriteriaAlarm", ALARM),
                ("observabilityAlarm", OTHER_ALARM),
                ("successCriteriaAlarm", THIRD_ALARM),
            ],
        },
        Removal {
            case: "one of three, leaving the others attached",
            sources: success_criteria(ALARM),
            expected: vec![
                ("observabilityAlarm", OTHER_ALARM),
                ("successCriteriaAlarm", THIRD_ALARM),
            ],
        },
        Removal {
            case: "one alarm restated twice in the same call",
            sources: json!([
                {"successCriteriaAlarm": {"alarmArn": THIRD_ALARM}},
                {"successCriteriaAlarm": {"alarmArn": THIRD_ALARM}},
            ]),
            expected: vec![("observabilityAlarm", OTHER_ALARM)],
        },
        Removal {
            // A test carries at most one source per alarm, whichever type it is, so the alarm
            // names the source to remove.
            case: "the last source, stated under the other member",
            sources: success_criteria(OTHER_ALARM),
            expected: vec![],
        },
        Removal {
            case: "a removal against a test carrying nothing",
            sources: success_criteria(ALARM),
            expected: vec![],
        },
    ];

    for Removal {
        case,
        sources,
        expected,
    } in rows
    {
        let (status, body) = fixture.delete(sources).await;
        assert_eq!(
            status, 200,
            "case {case:?}: DeleteTestSources expected HTTP 200, got {status} {body:?}"
        );
        assert_reports(&fixture, case, &expected).await;
    }

    // What a removal took away a later put configures again, at the end of the creation order.
    let (status, body) = fixture.put(success_criteria(ALARM)).await;
    assert_eq!(
        status, 200,
        "re-configuring a removed source expected 200, got {status} {body:?}"
    );
    assert_reports(
        &fixture,
        "re-configured after removal",
        &[("successCriteriaAlarm", ALARM)],
    )
    .await;
}

/// RULE, at the shape a partial removal leaves: the sources the call did not name are reported
/// unchanged, and the type whose only source was removed reports an empty list.
#[tokio::test]
async fn a_partial_removal_leaves_the_sources_it_did_not_name() {
    let fixture = configured("partial removal", "rh-partial").await;
    fixture.grant("reader", "\"cloudwatch:*\"").await;

    let (status, body) = fixture
        .put(json!([
            {"successCriteriaAlarm": {"alarmArn": ALARM}},
            {"observabilityAlarm": {"alarmArn": OTHER_ALARM}},
        ]))
        .await;
    assert_eq!(
        status, 200,
        "configuring both sources expected 200, got {status} {body:?}"
    );

    let (status, body) = fixture.delete(success_criteria(ALARM)).await;
    assert_eq!(
        status, 200,
        "removing the success-criteria source expected 200, got {status} {body:?}"
    );

    // The observability source is reported, with every member it carried before the removal.
    let (status, body) = fixture.list(None).await;
    assert_eq!(
        status, 200,
        "ListTestSources expected 200, got {status} {body:?}"
    );
    let sources = body["testSources"]
        .as_array()
        .unwrap_or_else(|| panic!("no testSources array in {body:?}"));
    assert_eq!(
        sources.len(),
        1,
        "only the source that was not removed is reported, got {body:?}"
    );
    let summary = &sources[0]["observabilityAlarm"];
    assert_eq!(
        (
            summary["alarmArn"].as_str(),
            summary["alarmName"].as_str(),
            summary["region"].as_str(),
            summary["accountId"].as_str()
        ),
        (
            Some(OTHER_ALARM),
            Some("OrdersFiveHundreds"),
            Some(REGION),
            Some("000000000000")
        ),
        "the surviving source reports its own alarm's fields, got {body:?}"
    );

    // The type whose only source was removed reports an empty list, not a stale entry.
    for (filter, expected) in [("SUCCESS_CRITERIA", 0usize), ("OBSERVABILITY", 1usize)] {
        let (status, body) = fixture.list(Some(filter)).await;
        assert_eq!(
            status, 200,
            "case {filter:?}: expected HTTP 200, got {status} {body:?}"
        );
        let listed = body["testSources"]
            .as_array()
            .unwrap_or_else(|| panic!("case {filter:?}: no testSources array in {body:?}"));
        assert_eq!(
            listed.len(),
            expected,
            "case {filter:?}: expected {expected} source(s), got {listed:?}"
        );
    }
}

/// RULE: `DeleteTestSources` addresses the test by the same pair (`serviceArn`, `testId`) the
/// put and the listing do, so a value naming no stored service and an id naming no test of it
/// are each refused 404 — and a refused call removes nothing.
#[tokio::test]
async fn a_removal_on_an_unknown_service_or_test_is_refused() {
    let fixture = configured("unknown removal subjects", "rh-unknown-removal").await;
    fixture.grant("reader", "\"cloudwatch:*\"").await;
    let (status, body) = fixture.put(success_criteria(ALARM)).await;
    assert_eq!(
        status, 200,
        "configuring the source expected 200, got {status} {body:?}"
    );

    let rows: [(&str, String, String, &str); 2] = [
        (
            "a removal on an unknown service",
            format!("arn:aws:resiliencehub:{REGION}:000000000000:service/Absent:ffffff"),
            fixture.test_id.clone(),
            "Service not found: ffffff",
        ),
        (
            "a removal naming an unknown test",
            fixture.service_arn.clone(),
            "00000000-0000-4000-8000-000000000000".to_string(),
            TEST_NOT_FOUND_MESSAGE,
        ),
    ];

    for (case, service_arn, test_id, message) in rows {
        let (status, body) = v2(
            &fixture.router,
            "/v2/delete-test-sources",
            Some(json!({
                "serviceArn": service_arn,
                "testId": test_id,
                "testSources": success_criteria(ALARM),
            })),
        )
        .await;
        assert_eq!(
            status, 404,
            "case {case:?}: expected HTTP 404, got {status} {body:?}"
        );
        assert_eq!(
            error_code(&body),
            "ResourceNotFoundException",
            "case {case:?}: expected a ResourceNotFoundException, got {body:?}"
        );
        assert_eq!(
            body["message"].as_str(),
            Some(message),
            "case {case:?}: expected message {message:?}, got {:?}",
            body["message"]
        );
        let listed = fixture.listed(case).await;
        assert_eq!(
            listed,
            vec![("successCriteriaAlarm".to_string(), ALARM.to_string())],
            "case {case:?}: a refused removal removes nothing, got {listed:?}"
        );
    }
}

/// RULE, where the ceiling meets the removal: the test holds the sources it carries NOW, so
/// removing one makes room for another — a put refused at the ceiling is served once a source
/// has been removed.
#[tokio::test]
async fn removing_a_source_makes_room_under_the_ceiling() {
    let fixture = configured("room under the ceiling", "rh-room").await;
    fixture.grant("reader", "\"cloudwatch:*\"").await;

    // Five sources per call (`testSources` is modelled `@length 1..5`), five calls.
    for call in 0..5 {
        let sources: Vec<Value> = (0..5)
            .map(|index| {
                json!({"observabilityAlarm": {
                    "alarmArn": format!(
                        "arn:aws:cloudwatch:{REGION}:000000000000:alarm:room-{call}-{index}"
                    )
                }})
            })
            .collect();
        let (status, body) = fixture.put(json!(sources)).await;
        assert_eq!(
            status, 200,
            "call {call}: filling the test expected 200, got {status} {body:?}"
        );
    }

    let (status, body) = fixture.put(success_criteria(ALARM)).await;
    assert_eq!(
        status, 402,
        "a source past the ceiling expected HTTP 402, got {status} {body:?}"
    );

    let (status, body) = fixture
        .delete(json!([{"observabilityAlarm": {
            "alarmArn": format!("arn:aws:cloudwatch:{REGION}:000000000000:alarm:room-0-0")
        }}]))
        .await;
    assert_eq!(
        status, 200,
        "removing one source expected 200, got {status} {body:?}"
    );

    let (status, body) = fixture.put(success_criteria(ALARM)).await;
    assert_eq!(
        status, 200,
        "the same put is served once a source has been removed, got {status} {body:?}"
    );
    let listed = fixture.listed("after making room").await;
    assert_eq!(
        listed.len(),
        25,
        "the test holds 25 sources again, got {listed:?}"
    );
    assert!(
        listed
            .iter()
            .any(|(member, alarm)| member == "successCriteriaAlarm" && alarm == ALARM),
        "the newly configured source is reported, got {listed:?}"
    );
    assert!(
        !listed
            .iter()
            .any(|(_, alarm)| alarm.ends_with(":alarm:room-0-0")),
        "the removed source is reported by no later listing, got {listed:?}"
    );
}
