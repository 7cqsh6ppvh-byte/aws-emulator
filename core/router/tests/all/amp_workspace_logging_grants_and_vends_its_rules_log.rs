// SPDX-License-Identifier: CC0-1.0

//! A workspace's rules-and-alerting LOGGING CONFIGURATION, read from the side the
//! configuration is defined by: what it leaves on the CloudWatch Logs group it names.
//!
//! Two rules under test, each spanning the two services the answer lies between — Amazon
//! Managed Service for Prometheus accepts the configuration, CloudWatch Logs holds the group,
//! its resource policy and the records delivered into it — so only a cross-service suite can
//! see either of them. The amp crate's own suites reach the control plane alone.
//!
//! * **The delivery grant.** A logging configuration in force is a vended-log delivery into a
//!   group of the ACCOUNT's, so the destination group carries a RESOURCE-scoped policy holding
//!   exactly ONE statement that admits the log-delivery service principal: `Allow` for
//!   `delivery.logs.amazonaws.com` over the writes one delivery makes
//!   (`logs:CreateLogStream`, `logs:PutLogEvents`), on every log stream under that group, and
//!   scoped by condition to this account and to the group's own Region. Deleting the
//!   configuration withdraws it; creating it again leaves one statement, not two. The rows
//!   differ along what the rule generalises over: the Region the group and the workspace live
//!   in, and the form of the group's name.
//! * **The vended rules log.** With the configuration in force the workspace's ruler
//!   evaluates the rules its rule groups namespaces declare and delivers a record for each
//!   evaluation that FAILS — naming the rule — into the group the configuration CURRENTLY
//!   names, while an evaluation that succeeds leaves no record at all. An update that
//!   repoints the configuration therefore moves the records to the new group and the first
//!   group stops receiving them.
//!
//! Everything waited for here is owed to the clock, so every wait is for the CONDITION, with
//! a budget far longer than the spans either service chooses: a loaded host is slower without
//! the rules being any different.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_amp_amazonprometheusservice::state::{
    unix_millis, Sample, TimeSeries, METRIC_NAME_LABEL,
};
use smithy_server_runtime::MultiServiceRouter;

/// CloudWatch Logs' `X-Amz-Target` prefix and the signing name its credential scope carries.
const LOGS_TARGET_PREFIX: &str = "Logs_20140328";
const LOGS_SIGNING_NAME: &str = "logs";

/// The signing name Amazon Managed Service for Prometheus is addressed under.
const APS_SIGNING_NAME: &str = "aps";

/// The service principal the grant admits, and the writes it admits for it: the vended-logs
/// contract CloudWatch Logs publishes for a destination group.
const DELIVERY_PRINCIPAL: &str = "delivery.logs.amazonaws.com";
const DELIVERY_ACTIONS: &[&str] = &["logs:CreateLogStream", "logs:PutLogEvents"];

/// How long a wait for a clock-owed outcome may take, and how often it looks again.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);
const POLL: Duration = Duration::from_millis(25);

/// The rules file a workspace's namespace holds. Two groups, so the suite spans both ways a
/// rule's input comes about: the first evaluates over the series written to the workspace's
/// data plane, the second over the series its OWN recording rules record. In each, one rule
/// can never be evaluated — a one-to-one vector match whose match group is empty, so both of
/// its sides select both series — beside rules that always evaluate. Each group states its
/// own evaluation interval, which is the interval its rules are evaluated on.
const RULES_FILE: &str = concat!(
    "groups:\n",
    "  - name: written\n",
    "    interval: 1s\n",
    "    rules:\n",
    "      - record: ambiguous:ratio\n",
    "        expr: requests / on () requests\n",
    "      - record: healthy:total\n",
    "        expr: sum(requests)\n",
    "  - name: recorded\n",
    "    interval: 1s\n",
    "    rules:\n",
    "      - record: pair\n",
    "        expr: vector(1)\n",
    "        labels:\n",
    "          side: left\n",
    "      - record: pair\n",
    "        expr: vector(2)\n",
    "        labels:\n",
    "          side: right\n",
    "      - record: ambiguous:pair\n",
    "        expr: pair / on () pair\n",
);

/// The rules of that file whose evaluation fails — one over the written series and one over
/// the recorded ones — and the rules whose evaluation succeeds.
const FAILING_RULES: &[&str] = &["ambiguous:ratio", "ambiguous:pair"];
const SUCCEEDING_RULES: &[&str] = &["healthy:total", "pair"];

/// The series the recording rules of that file record, and the rule group they are in.
const RECORDED_METRIC: &str = "pair";
const RECORDED_GROUP: &str = "recorded";

/// The metric the seeded series carry, in two series that differ in one label.
const SEEDED_METRIC: &str = "requests";

/// Amazon Managed Service for Prometheus and CloudWatch Logs on ONE engine, the shape
/// `core/router/src/lib.rs` mounts them in.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Signing is not the subject here, so requests are unauthenticated; the credential
        // scope still travels, because it is what names the Region and the service.
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_cloudwatchlogs_logs_20140328::EmulatedService::new(Arc::clone(
                &engine,
            )),
        );
        router.register_service(
            service_com_amazonaws_amp_amazonprometheusservice::EmulatedService::new(Arc::clone(
                &engine,
            )),
        );
        Self { router, engine }
    }

    /// A SigV4 `Authorization` whose credential scope names `signing_name` and `region`,
    /// which is what routes the request and names the Region it acts in.
    fn authorization(signing_name: &str, region: &str) -> String {
        format!(
            "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/{signing_name}/\
             aws4_request, SignedHeaders=host, Signature=0123456789abcdef"
        )
    }

    /// One CloudWatch Logs awsJson call, answering `(status, body)`.
    async fn logs(&self, region: &str, operation: &str, request: &Value) -> (u16, Value) {
        let http_request = http::Request::builder()
            .method("POST")
            .uri("/")
            .header("host", format!("{LOGS_SIGNING_NAME}.{region}.amazonaws.com"))
            .header("content-type", "application/x-amz-json-1.1")
            .header("x-amz-target", format!("{LOGS_TARGET_PREFIX}.{operation}"))
            .header(
                "authorization",
                Self::authorization(LOGS_SIGNING_NAME, region),
            )
            .body(Bytes::from(
                serde_json::to_vec(request).expect("the request serializes"),
            ))
            .expect("a well-formed request");
        let response = self.router.dispatch(http_request).await;
        let status = response.status().as_u16();
        let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
        (status, parsed)
    }

    /// One CloudWatch Logs call that must succeed.
    async fn logs_ok(&self, case: &str, region: &str, operation: &str, request: &Value) -> Value {
        let (status, parsed) = self.logs(region, operation, request).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from logs {operation}, got {status} with {parsed}"
        );
        parsed
    }

    /// One Amazon Managed Service for Prometheus REST call, answering `(status, body)`.
    async fn aps(
        &self,
        region: &str,
        method: &str,
        path: &str,
        request: Option<&Value>,
    ) -> (u16, Value) {
        let body = request
            .map(|value| serde_json::to_vec(value).expect("the request serializes"))
            .unwrap_or_default();
        let http_request = http::Request::builder()
            .method(method)
            .uri(path)
            .header("host", format!("{APS_SIGNING_NAME}.{region}.amazonaws.com"))
            .header("content-type", "application/json")
            .header("authorization", Self::authorization(APS_SIGNING_NAME, region))
            .body(Bytes::from(body))
            .expect("a well-formed request");
        let response = self.router.dispatch(http_request).await;
        let status = response.status().as_u16();
        let parsed = if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        (status, parsed)
    }

    /// Create the log group `name` and answer the ARN CloudWatch Logs reports for it, which
    /// is the form a logging configuration names its destination by (it covers everything
    /// under the group).
    async fn log_group(&self, case: &str, region: &str, name: &str) -> String {
        self.logs_ok(case, region, "CreateLogGroup", &json!({"logGroupName": name}))
            .await;
        let described = self
            .logs_ok(
                case,
                region,
                "DescribeLogGroups",
                &json!({"logGroupNamePrefix": name}),
            )
            .await;
        let group = described["logGroups"]
            .as_array()
            .and_then(|groups| groups.first().cloned())
            .unwrap_or_else(|| panic!("case {case:?}: CloudWatch Logs holds the group it created"));
        group["arn"]
            .as_str()
            .or_else(|| group["logGroupArn"].as_str())
            .unwrap_or_else(|| panic!("case {case:?}: the group reports an ARN, got {group}"))
            .to_string()
    }

    /// The statements of the RESOURCE-scoped policy CloudWatch Logs holds on the log group
    /// `group_arn` names — empty for a group that carries no resource policy at all.
    async fn resource_policy_statements(
        &self,
        case: &str,
        region: &str,
        group_arn: &str,
    ) -> Vec<Value> {
        let described = self
            .logs_ok(
                case,
                region,
                "DescribeResourcePolicies",
                &json!({"resourceArn": group_arn, "policyScope": "RESOURCE"}),
            )
            .await;
        described["resourcePolicies"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|policy| policy["policyDocument"].as_str())
            .filter_map(|document| serde_json::from_str::<Value>(document).ok())
            .flat_map(|document| {
                document["Statement"]
                    .as_array()
                    .cloned()
                    .unwrap_or_default()
            })
            .collect()
    }

    /// A workspace of `region`, waited to `ACTIVE` — the status every child resource of it
    /// may be created in.
    async fn active_workspace(&self, case: &str, region: &str, alias: &str) -> String {
        let (status, created) = self
            .aps(region, "POST", "/workspaces", Some(&json!({"alias": alias})))
            .await;
        assert_eq!(
            status, 202,
            "case {case:?}: expected HTTP 202 from CreateWorkspace, got {status} with {created}"
        );
        let workspace_id = created["workspaceId"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: the create reports a workspaceId"))
            .to_string();
        let deadline = Instant::now() + SETTLE_DEADLINE;
        loop {
            let (_, described) = self
                .aps(
                    region,
                    "GET",
                    &format!("/workspaces/{workspace_id}"),
                    None,
                )
                .await;
            if described["workspace"]["status"]["statusCode"] == json!("ACTIVE") {
                return workspace_id;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: the workspace never reached ACTIVE, last read {described}"
            );
            ::tokio::time::sleep(POLL).await;
        }
    }

    /// `CreateLoggingConfiguration`, answering what it answered.
    async fn create_logging(
        &self,
        region: &str,
        workspace_id: &str,
        log_group_arn: &str,
    ) -> (u16, Value) {
        self.aps(
            region,
            "POST",
            &format!("/workspaces/{workspace_id}/logging"),
            Some(&json!({"logGroupArn": log_group_arn})),
        )
        .await
    }

    /// The logging configuration a workspace holds, as `DescribeLoggingConfiguration`
    /// answers for it.
    async fn describe_logging(&self, region: &str, workspace_id: &str) -> (u16, Value) {
        self.aps(
            region,
            "GET",
            &format!("/workspaces/{workspace_id}/logging"),
            None,
        )
        .await
    }

    /// Wait for the workspace's logging configuration to report `ACTIVE`, which is the status
    /// at which it is in force.
    async fn wait_for_active_logging(&self, case: &str, region: &str, workspace_id: &str) {
        let deadline = Instant::now() + SETTLE_DEADLINE;
        loop {
            let (status, described) = self.describe_logging(region, workspace_id).await;
            if status == 200
                && described["loggingConfiguration"]["status"]["statusCode"] == json!("ACTIVE")
            {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: the logging configuration never reached ACTIVE, last read \
                 {described}"
            );
            ::tokio::time::sleep(POLL).await;
        }
    }

    /// Wait until the workspace holds no logging configuration at all, which is what the
    /// accepted deletion owes.
    async fn wait_for_no_logging(&self, case: &str, region: &str, workspace_id: &str) -> Value {
        let deadline = Instant::now() + SETTLE_DEADLINE;
        loop {
            let (status, described) = self.describe_logging(region, workspace_id).await;
            if status == 404 {
                return described;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: the logging configuration was never gone, last read {described}"
            );
            ::tokio::time::sleep(POLL).await;
        }
    }

    /// Seed the workspace's Prometheus series: two series of one metric, differing in one
    /// label, which is what makes the rules file's first rule unevaluable and its second one
    /// evaluable. Written through the store the data plane writes to, so the ruler evaluates
    /// exactly what a remote-write sender would have left.
    fn seed_series(&self, region: &str, workspace_id: &str) {
        let state = service_com_amazonaws_amp_amazonprometheusservice::state::service_state(
            &*self.engine,
        )
        .expect("the amp store is vended by this engine");
        let mut store = state.lock();
        let workspace = store
            .held_region_mut(region)
            .and_then(|regional| regional.workspaces.get_mut(workspace_id))
            .expect("the workspace the series are written to");
        let configuration = workspace.configuration.clone();
        let now = SystemTime::now();
        let at = unix_millis(now);
        let series: Vec<TimeSeries> = ["one", "two"]
            .into_iter()
            .map(|instance| TimeSeries {
                labels: BTreeMap::from([
                    (METRIC_NAME_LABEL.to_string(), SEEDED_METRIC.to_string()),
                    ("instance".to_string(), instance.to_string()),
                ]),
                samples: vec![Sample {
                    timestamp_ms: at,
                    value: 1.0,
                }],
            })
            .collect();
        workspace
            .metrics
            .accept(&series, &configuration, now)
            .expect("the seeded series are accepted");
    }

    /// Create the rule groups namespace `name` holding [`RULES_FILE`], and wait for it to
    /// report `ACTIVE`.
    async fn active_namespace(&self, case: &str, region: &str, workspace_id: &str, name: &str) {
        let (status, created) = self
            .aps(
                region,
                "POST",
                &format!("/workspaces/{workspace_id}/rulegroupsnamespaces"),
                Some(&json!({
                    "name": name,
                    "data": ::aws_smithy_types::base64::encode(RULES_FILE),
                })),
            )
            .await;
        assert_eq!(
            status, 202,
            "case {case:?}: expected HTTP 202 from CreateRuleGroupsNamespace, got {status} with \
             {created}"
        );
        let deadline = Instant::now() + SETTLE_DEADLINE;
        loop {
            let (_, described) = self
                .aps(
                    region,
                    "GET",
                    &format!("/workspaces/{workspace_id}/rulegroupsnamespaces/{name}"),
                    None,
                )
                .await;
            if described["ruleGroupsNamespace"]["status"]["statusCode"] == json!("ACTIVE") {
                return;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: the namespace never reached ACTIVE, last read {described}"
            );
            ::tokio::time::sleep(POLL).await;
        }
    }

    /// Every record the log group `group` holds, as a client reading the group sees it:
    /// `(log stream, parsed message)` pairs. A group nothing has been delivered into holds
    /// none.
    async fn delivered_records(&self, case: &str, region: &str, group: &str) -> Vec<(String, Value)> {
        let page = self
            .logs_ok(
                case,
                region,
                "FilterLogEvents",
                &json!({"logGroupName": group}),
            )
            .await;
        page["events"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|event| {
                let stream = event["logStreamName"].as_str().unwrap_or_default().to_string();
                let message = event["message"].as_str()?;
                Some((
                    stream,
                    serde_json::from_str::<Value>(message).unwrap_or(json!(message)),
                ))
            })
            .collect()
    }

    /// Wait until the group holds at least `wanted` records naming `rule`, answering every
    /// record it then holds.
    async fn wait_for_records_about(
        &self,
        case: &str,
        region: &str,
        group: &str,
        rule: &str,
        wanted: usize,
    ) -> Vec<(String, Value)> {
        let deadline = Instant::now() + SETTLE_DEADLINE;
        loop {
            let held = self.delivered_records(case, region, group).await;
            if records_about(&held, rule).count() >= wanted {
                return held;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: expected {wanted} record(s) about {rule:?} in {group}, got \
                 {held:?}"
            );
            ::tokio::time::sleep(POLL).await;
        }
    }
}

/// The records of `held` that are about the rule `rule`.
fn records_about<'records>(
    held: &'records [(String, Value)],
    rule: &'records str,
) -> impl Iterator<Item = &'records (String, Value)> {
    held.iter()
        .filter(move |(_, record)| record["name"] == json!(rule))
}

/// The ARN of the log group itself, which is the form a resource policy is attached to: the
/// reported ARN without the suffix that covers everything under the group.
fn group_arn_of(reported: &str) -> String {
    reported.strip_suffix(":*").unwrap_or(reported).to_string()
}

/// The statements of `statements` that admit the log-delivery principal.
fn delivery_statements(statements: &[Value]) -> Vec<&Value> {
    statements
        .iter()
        .filter(|statement| statement["Principal"]["Service"] == json!(DELIVERY_PRINCIPAL))
        .collect()
}

/// RULE: a logging configuration in force grants the log-delivery principal the writes one
/// delivery makes on the group it names — exactly ONE statement, scoped to every stream under
/// that group, to this account and to the group's own Region — and a configuration deleted and
/// created again on the same group still leaves exactly one.
#[tokio::test]
async fn a_logging_configuration_grants_log_delivery_on_its_destination_group() {
    // (case, Region, log group name): the rows differ in the Region the group and the
    // workspace live in and in the form of the group's name.
    let rows: &[(&str, &str, &str, &str)] = &[
        (
            "a vended-logs group in the Region the recording used",
            "us-east-1",
            "/aws/vendedlogs/amp/rules-one",
            "grant-one",
        ),
        (
            "a group of the account's own naming, in another Region",
            "eu-west-2",
            "amp.rules-two_#3/four",
            "grant-two",
        ),
    ];
    let emulator = Emulator::new();
    for (case, region, group_name, alias) in rows {
        let reported_arn = emulator.log_group(case, region, group_name).await;
        let group_arn = group_arn_of(&reported_arn);

        // Before any configuration names it, the group carries no delivery grant: the rows
        // below are not reading a policy that was already there.
        let before = emulator
            .resource_policy_statements(case, region, &group_arn)
            .await;
        assert!(
            delivery_statements(&before).is_empty(),
            "case {case:?}: a group nothing publishes into carries no delivery grant, got \
             {before:?}"
        );

        let workspace_id = emulator.active_workspace(case, region, alias).await;
        let (status, created) = emulator
            .create_logging(region, &workspace_id, &reported_arn)
            .await;
        assert_eq!(
            status, 202,
            "case {case:?}: expected HTTP 202 from CreateLoggingConfiguration, got {status} with \
             {created}"
        );
        emulator
            .wait_for_active_logging(case, region, &workspace_id)
            .await;

        // The configuration reports what it was created with, which is the group the grant
        // below has to be on.
        let (_, described) = emulator.describe_logging(region, &workspace_id).await;
        assert_eq!(
            (
                described["loggingConfiguration"]["logGroupArn"].clone(),
                described["loggingConfiguration"]["workspace"].clone()
            ),
            (json!(reported_arn), json!(workspace_id)),
            "case {case:?}: the configuration reports the group and workspace it was created \
             for, got {described}"
        );

        let deadline = Instant::now() + SETTLE_DEADLINE;
        let granted = loop {
            let statements = emulator
                .resource_policy_statements(case, region, &group_arn)
                .await;
            if !delivery_statements(&statements).is_empty() {
                break statements;
            }
            assert!(
                Instant::now() < deadline,
                "case {case:?}: no log-delivery grant appeared on {group_arn}, last read \
                 {statements:?}"
            );
            ::tokio::time::sleep(POLL).await;
        };
        assert_eq!(
            delivery_statements(&granted).len(),
            1,
            "case {case:?}: the group carries exactly one delivery grant, got {granted:?}"
        );
        let statement = delivery_statements(&granted)[0];
        assert_eq!(
            statement["Effect"],
            json!("Allow"),
            "case {case:?}: the grant allows, got {statement}"
        );
        for action in DELIVERY_ACTIONS {
            let covered = match &statement["Action"] {
                Value::String(single) => single == action,
                Value::Array(actions) => actions.iter().any(|value| value == &json!(action)),
                _ => false,
            };
            assert!(
                covered,
                "case {case:?}: the grant covers {action}, got {statement}"
            );
        }
        assert_eq!(
            statement["Resource"],
            json!(format!("{group_arn}:log-stream:*")),
            "case {case:?}: the grant is scoped to the streams of this group, got {statement}"
        );
        assert_eq!(
            statement["Condition"]["StringEquals"]["aws:SourceAccount"],
            json!(engine::emulator_account_id()),
            "case {case:?}: the grant is scoped to this account, got {statement}"
        );
        assert_eq!(
            statement["Condition"]["ArnLike"]["aws:SourceArn"],
            json!(format!(
                "arn:aws:logs:{region}:{}:*",
                engine::emulator_account_id()
            )),
            "case {case:?}: the grant is scoped to this Region's logging, got {statement}"
        );

        // Deleting the configuration withdraws the grant, and creating it again on the same
        // group leaves ONE statement rather than a second copy of it.
        let (deleted, body) = emulator
            .aps(
                region,
                "DELETE",
                &format!("/workspaces/{workspace_id}/logging"),
                None,
            )
            .await;
        assert_eq!(
            deleted, 202,
            "case {case:?}: expected HTTP 202 from DeleteLoggingConfiguration, got {deleted} \
             with {body}"
        );
        let gone = emulator
            .wait_for_no_logging(case, region, &workspace_id)
            .await;
        assert_eq!(
            gone["message"],
            json!("Workspace logging configuration not found."),
            "case {case:?}: a workspace holding no configuration says so, got {gone}"
        );
        let withdrawn = Instant::now() + SETTLE_DEADLINE;
        loop {
            let statements = emulator
                .resource_policy_statements(case, region, &group_arn)
                .await;
            if delivery_statements(&statements).is_empty() {
                break;
            }
            assert!(
                Instant::now() < withdrawn,
                "case {case:?}: the delivery grant was never withdrawn, last read {statements:?}"
            );
            ::tokio::time::sleep(POLL).await;
        }

        let (recreated, body) = emulator
            .create_logging(region, &workspace_id, &reported_arn)
            .await;
        assert_eq!(
            recreated, 202,
            "case {case:?}: the configuration is created again, got {recreated} with {body}"
        );
        emulator
            .wait_for_active_logging(case, region, &workspace_id)
            .await;
        let again = Instant::now() + SETTLE_DEADLINE;
        loop {
            let statements = emulator
                .resource_policy_statements(case, region, &group_arn)
                .await;
            let grants = delivery_statements(&statements);
            if grants.len() == 1 {
                break;
            }
            assert!(
                Instant::now() < again,
                "case {case:?}: the recreated configuration must leave exactly one delivery \
                 grant, last read {statements:?}"
            );
            ::tokio::time::sleep(POLL).await;
        }
    }
}

/// RULE: a `logGroupArn` that does not satisfy the member's modelled pattern is refused as a
/// validation error naming that member and the pattern, and the refusal leaves the workspace
/// holding no configuration and the group carrying no delivery grant.
#[tokio::test]
async fn a_log_group_arn_the_member_does_not_admit_leaves_nothing_behind() {
    const REGION: &str = "us-east-1";
    const GROUP: &str = "/aws/vendedlogs/amp/refused";
    // The modelled pattern of `LogGroupArn`, as the refusal states it: the anchors are how
    // the model says "the whole value", so the sentence quotes the pattern without them.
    const PATTERN: &str = r"arn:aws[a-z0-9-]*:logs:[a-z0-9-]+:[0-9]{12}:log-group:[A-Za-z0-9\.\-\_\#/]{1,512}\:\*";

    let emulator = Emulator::new();
    let case = "the refused forms";
    let reported_arn = emulator.log_group(case, REGION, GROUP).await;
    let group_arn = group_arn_of(&reported_arn);
    let workspace_id = emulator.active_workspace(case, REGION, "refused").await;

    // The rows differ along HOW the value misses the pattern: the group's own ARN without the
    // suffix that covers its streams (the recorded case), a resource of another service, an
    // account segment that is not an account id, and a value that is no ARN at all.
    let rows: &[(&str, String)] = &[
        ("the group ARN without the stream wildcard", group_arn.clone()),
        (
            "a log group of a Region with no streams suffix",
            format!(
                "arn:aws:logs:{REGION}:{}:log-group:{GROUP}",
                engine::emulator_account_id()
            ),
        ),
        (
            "another service's resource",
            "arn:aws:s3:::a-bucket".to_string(),
        ),
        (
            "an account segment that is not an account id",
            format!("arn:aws:logs:{REGION}:nobody:log-group:{GROUP}:*"),
        ),
        ("a value that is no ARN at all", GROUP.to_string()),
    ];
    for (row, log_group_arn) in rows {
        let (status, refused) = emulator
            .create_logging(REGION, &workspace_id, log_group_arn)
            .await;
        assert_eq!(
            status, 400,
            "case {row:?}: expected HTTP 400 from CreateLoggingConfiguration, got {status} with \
             {refused}"
        );
        assert_eq!(
            refused["__type"],
            json!("ValidationException"),
            "case {row:?}: the refusal is a ValidationException, got {refused}"
        );
        assert_eq!(
            refused["message"],
            json!(format!(
                "Invalid logGroupArn: Member must satisfy regular expression pattern: {PATTERN}"
            )),
            "case {row:?}: the refusal states the member and the pattern, got {refused}"
        );

        // Nothing was accepted, so the workspace holds no configuration ...
        let (described_status, described) = emulator.describe_logging(REGION, &workspace_id).await;
        assert_eq!(
            (described_status, described["message"].clone()),
            (404, json!("Workspace logging configuration not found.")),
            "case {row:?}: the refused create leaves no configuration, got {described}"
        );
        // ... and the group carries no delivery grant either.
        let statements = emulator
            .resource_policy_statements(case, REGION, &group_arn)
            .await;
        assert!(
            delivery_statements(&statements).is_empty(),
            "case {row:?}: the refused create leaves no delivery grant, got {statements:?}"
        );
    }
}

/// RULE: with the configuration in force the ruler delivers one record per FAILING rule
/// evaluation into the group the configuration currently names, naming that rule, and nothing
/// at all for a rule that evaluates — and an update that repoints the configuration moves the
/// records to the new group while the first stops receiving them.
#[tokio::test]
async fn the_ruler_delivers_its_failing_evaluations_to_the_configured_group() {
    const REGION: &str = "us-west-2";
    const FIRST_GROUP: &str = "/aws/vendedlogs/amp/rules-first";
    const SECOND_GROUP: &str = "/aws/vendedlogs/amp/rules-second";
    const NAMESPACE: &str = "rules";
    let case = "the vended rules log";

    let emulator = Emulator::new();
    let first_arn = emulator.log_group(case, REGION, FIRST_GROUP).await;
    let second_arn = emulator.log_group(case, REGION, SECOND_GROUP).await;
    let workspace_id = emulator.active_workspace(case, REGION, "ruler").await;
    emulator.seed_series(REGION, &workspace_id);

    let (status, created) = emulator
        .create_logging(REGION, &workspace_id, &first_arn)
        .await;
    assert_eq!(
        status, 202,
        "case {case:?}: expected HTTP 202 from CreateLoggingConfiguration, got {status} with \
         {created}"
    );
    emulator
        .wait_for_active_logging(case, REGION, &workspace_id)
        .await;
    emulator
        .active_namespace(case, REGION, &workspace_id, NAMESPACE)
        .await;

    // Each failing rule is evaluated again on its group's own interval, so the group holds
    // more than one record about each of them — the written-series rule and the
    // recorded-series rule alike.
    let mut held = Vec::new();
    for rule in FAILING_RULES {
        held = emulator
            .wait_for_records_about(case, REGION, FIRST_GROUP, rule, 2)
            .await;
    }
    for rule in FAILING_RULES {
        for (stream, record) in records_about(&held, rule) {
            assert_eq!(
                stream, &workspace_id,
                "case {case:?}: the records are in the workspace's own stream, got {stream:?}"
            );
            assert_eq!(
                record["level"],
                json!("warn"),
                "case {case:?}: a record is a warning, got {record}"
            );
            assert_eq!(
                record["rule_groups_namespace"],
                json!(NAMESPACE),
                "case {case:?}: a record names the namespace the rule is declared in, got \
                 {record}"
            );
            assert!(
                record["err"]
                    .as_str()
                    .is_some_and(|detail| detail.contains("duplicate series")),
                "case {case:?}: a record says why the evaluation failed, got {record}"
            );
        }
    }
    // The rules that EVALUATE are not reported at all: only a failing evaluation is.
    for rule in SUCCEEDING_RULES {
        assert_eq!(
            records_about(&held, rule).count(),
            0,
            "case {case:?}: the rule {rule:?} evaluates, so it leaves no record, got {held:?}"
        );
    }

    // What the recording rules recorded is the workspace's own data from here on, which is
    // what made the second group's rule evaluable: the series are there to be read back.
    let (status, answered) = emulator
        .aps(
            REGION,
            "GET",
            &format!("/workspaces/{workspace_id}/api/v1/query?query={RECORDED_METRIC}"),
            None,
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the recorded series are queryable, got {status} with {answered}"
    );
    let sides: Vec<String> = answered["data"]["result"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .filter_map(|element| element["metric"]["side"].as_str().map(str::to_string))
        .collect();
    assert_eq!(
        sides,
        vec!["left".to_string(), "right".to_string()],
        "case {case:?}: the group {RECORDED_GROUP:?} recorded one series per rule, got \
         {answered}"
    );

    // Repointed at the second group, the ruler delivers there — and the first group stops
    // receiving records.
    let (updated, body) = emulator
        .aps(
            REGION,
            "PUT",
            &format!("/workspaces/{workspace_id}/logging"),
            Some(&json!({"logGroupArn": second_arn})),
        )
        .await;
    assert_eq!(
        updated, 202,
        "case {case:?}: expected HTTP 202 from UpdateLoggingConfiguration, got {updated} with \
         {body}"
    );
    emulator
        .wait_for_active_logging(case, REGION, &workspace_id)
        .await;
    emulator
        .wait_for_records_about(case, REGION, SECOND_GROUP, FAILING_RULES[0], 1)
        .await;

    // From the first record delivered to the new group on, the old group is settled: a later
    // evaluation of the same rule adds records THERE and none here.
    let settled = emulator
        .delivered_records(case, REGION, FIRST_GROUP)
        .await
        .len();
    emulator
        .wait_for_records_about(case, REGION, SECOND_GROUP, FAILING_RULES[0], 3)
        .await;
    let after = emulator.delivered_records(case, REGION, FIRST_GROUP).await;
    assert_eq!(
        after.len(),
        settled,
        "case {case:?}: the group the configuration left stops receiving records, got {after:?}"
    );
    for rule in SUCCEEDING_RULES {
        assert_eq!(
            records_about(&after, rule).count(),
            0,
            "case {case:?}: the rule {rule:?} leaves no record in either group, got {after:?}"
        );
    }
}
