// SPDX-License-Identifier: CC0-1.0

//! The external access an Amazon SQS queue's own access policy grants, as `ListFindings`
//! and `GetAnalyzedResource` report it.
//!
//! Every case goes through the real router: an `http::Request` is dispatched to the mounted
//! services, so the wire routing, the boundary constraint validation, the handler and the
//! response serialization all run exactly as they do in the emulator binary. Nothing
//! reaches into a `state` module directly — each queue is created and given its `Policy`
//! attribute through Amazon SQS's OWN API (`CreateQueue`, `SetQueueAttributes`), its ARN is
//! the one `GetQueueAttributes` reports, and the findings are only believed as the analyzer
//! reports them.
//!
//! RULE under test: an external access analyzer analyzes every resource of its own
//! account IN ITS OWN REGION of a type this emulator holds — a queue among them — and
//! reports for it one finding per principal OUTSIDE that account that an
//! `Allow` statement of its resource-based policy grants access to, marked `isPublic` when
//! the statement admits every principal with nothing in its `Condition` binding the caller;
//! a resource that grants no such access, including one holding no resource-based policy at
//! all, is an analyzed resource reported with no finding rather than a resource the analyzer
//! never looked at.
//!
//! The table spans what that rule generalises over for a queue: the principal forms the IAM
//! grammar keys (`AWS` as an account id, as an account root ARN and as a role ARN,
//! `Service`, and the `*` wildcard), `Allow` against `Deny`, a wildcard principal bound by a
//! condition against an unbound one, one action against several, one statement against two,
//! a principal inside the account against one outside it, and a queue carrying no policy at
//! all. The Region scoping and the round trip through `GetAnalyzedResource` are their own
//! tests.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{label, wire_reason};

/// How long a case keeps LOOKING for the analyzer's answer about a scanned resource before
/// giving up — generous, so a loaded or slow host cannot decide the outcome.
const ANALYSIS_DEADLINE: Duration = Duration::from_secs(30);

/// AWS's fixed `ValidationException` message for a request to an operation "supported only
/// for external access analyzers" that names an analyzer of another family, as the recorded
/// responses carry it. Written out here as a literal, so a row cannot be satisfied by
/// reading the crate's own constant back.
const INVALID_ANALYZER_TYPE: &str = "Invalid analyzer type";

/// The fixed `message` of the modelled `ResourceNotFoundException` this service refuses an
/// ARN it analyzed nothing for with, as the recorded responses carry it.
const NOT_FOUND_MESSAGE: &str = "Resource not found";

/// The Region every call is signed for unless a case names another; it is the Region the
/// analyzer's ARN carries and the Region whose namespace holds the queues.
const REGION: &str = "us-east-1";

/// A second Region, so a case can hold the same queue policy in a Region the analyzer under
/// test was not created in.
const OTHER_REGION: &str = "eu-west-1";

/// An account that is not this emulator's own — the external one a finding reports.
const EXTERNAL_ACCOUNT: &str = "111111111111";

/// A second external account, so a case can report two findings that differ only in which
/// account they name.
const OTHER_ACCOUNT: &str = "222222222222";

/// The `ResourceType` a queue's finding carries, from the model's `ResourceType` enum
/// (`smithy_query(query="shape", shape="ResourceType")`).
const QUEUE_RESOURCE_TYPE: &str = "AWS::SQS::Queue";

/// Two actions of the queue's own service, which is the only service a queue policy may
/// name actions of.
const SEND_MESSAGE: &str = "sqs:SendMessage";
const RECEIVE_MESSAGE: &str = "sqs:ReceiveMessage";

/// The `FindingStatus` a finding whose access is still granted and which no archive rule has
/// archived carries.
const STATUS_ACTIVE: &str = "ACTIVE";

/// The account every analyzer and every queue here belongs to: the emulator's own, which is
/// the zone of trust an account analyzer monitors.
fn own_account() -> String {
    engine::emulator_account_id().to_string()
}

/// An emulator holding the analyzer service beside the services that own the resources it
/// analyzes: a queue's policy is read out of Amazon SQS's own store, and the IAM store is
/// mounted because Amazon SQS asks it whether a principal of this account named by a queue
/// policy exists.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Nothing here is signed: the `Authorization` header carries only the credential
        // scope, which is where a service reads the Region and the caller's access key id.
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_accessanalyzer_accessanalyzer::EmulatedService::new(Arc::clone(
                &engine,
            )),
        );
        router.register_service(
            service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        router.register_service(service_com_amazonaws_sqs_amazonsqs::EmulatedService::new(
            engine,
        ));
        Self { router }
    }

    /// One restJson1 call to the analyzer service, signed for `region`.
    async fn analyzer_call(
        &self,
        region: &str,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> Value {
        let payload = match body {
            Some(body) => serde_json::to_vec(&body).expect("the request body serializes"),
            None => Vec::new(),
        };
        let host = format!("access-analyzer.{region}.amazonaws.com");
        let request = http::Request::builder()
            .method(method)
            .uri(format!("https://{host}{path}"))
            .header("host", host)
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/access-analyzer/\
                     aws4_request, SignedHeaders=host, Signature=0000"
                ),
            )
            .header("content-type", "application/json")
            .body(bytes::Bytes::from(payload))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed: Value = if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        json!({"status": status, "body": parsed})
    }

    /// Create an analyzer in `region` and answer the ARN it reports.
    async fn analyzer(&self, case: &str, region: &str, name: &str) -> String {
        self.analyzer_of_type(case, region, name, "ACCOUNT").await
    }

    /// Create an analyzer of `r#type` in `region` and answer the ARN it reports.
    async fn analyzer_of_type(
        &self,
        case: &str,
        region: &str,
        name: &str,
        r#type: &str,
    ) -> String {
        let reply = self
            .analyzer_call(
                region,
                "PUT",
                "/analyzer",
                Some(json!({"analyzerName": name, "type": r#type})),
            )
            .await;
        assert_eq!(
            reply["status"], 200,
            "case {case:?}: CreateAnalyzer must succeed, got {reply:?}"
        );
        reply["body"]["arn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: expected an arn in {reply:?}"))
            .to_string()
    }

    /// The findings `ListFindings` reports for `analyzer_arn`, with `filter` applied when one
    /// is given.
    async fn findings(
        &self,
        case: &str,
        region: &str,
        analyzer_arn: &str,
        filter: Option<Value>,
    ) -> Vec<Value> {
        let mut body = json!({"analyzerArn": analyzer_arn});
        if let Some(filter) = filter {
            body["filter"] = filter;
        }
        let reply = self
            .analyzer_call(region, "POST", "/finding", Some(body))
            .await;
        assert_eq!(
            reply["status"], 200,
            "case {case:?}: ListFindings must succeed, got {reply:?}"
        );
        reply["body"]["findings"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: expected a findings list in {reply:?}"))
            .clone()
    }

    /// What `GetAnalyzedResource` reports about `resource_arn`, or `Value::Null` when it
    /// reports no record at all. `GET /analyzed-resource?analyzerArn=…&resourceArn=…`, both
    /// members `@httpQuery`.
    async fn analyzed_resource(
        &self,
        case: &str,
        region: &str,
        analyzer_arn: &str,
        resource_arn: &str,
    ) -> Value {
        let reply = self
            .analyzed_resource_reply(region, analyzer_arn, resource_arn)
            .await;
        assert_eq!(
            reply["status"], 200,
            "case {case:?}: GetAnalyzedResource must succeed, got {reply:?}"
        );
        reply["body"]["resource"].clone()
    }

    /// The whole `GetAnalyzedResource` reply — status and body — so a case can assert on a
    /// refusal as well as on a record.
    async fn analyzed_resource_reply(
        &self,
        region: &str,
        analyzer_arn: &str,
        resource_arn: &str,
    ) -> Value {
        self.analyzer_call(
            region,
            "GET",
            &format!(
                "/analyzed-resource?analyzerArn={}&resourceArn={}",
                label(analyzer_arn),
                label(resource_arn)
            ),
            None,
        )
        .await
    }

    /// `POST /resource/scan`: the on-demand scan of one resource's policies.
    async fn start_resource_scan(
        &self,
        region: &str,
        analyzer_arn: &str,
        resource_arn: &str,
    ) -> Value {
        self.analyzer_call(
            region,
            "POST",
            "/resource/scan",
            Some(json!({"analyzerArn": analyzer_arn, "resourceArn": resource_arn})),
        )
        .await
    }

    /// `GET /analyzer/{analyzerName}`: the analyzer as the service reports it back.
    async fn get_analyzer(&self, region: &str, name: &str) -> Value {
        self.analyzer_call(region, "GET", &format!("/analyzer/{name}"), None)
            .await
    }

    /// One Amazon SQS call, signed for `region`.
    async fn sqs(&self, region: &str, operation: &str, body: Value) -> (u16, Value) {
        let host = format!("sqs.{region}.amazonaws.com");
        let request = http::Request::builder()
            .method("POST")
            .uri(format!("https://{host}/"))
            .header("host", host)
            .header("content-type", "application/x-amz-json-1.0")
            .header("x-amz-target", format!("AmazonSQS.{operation}"))
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/sqs/aws4_request, \
                     SignedHeaders=host;x-amz-target, Signature=0000"
                ),
            )
            .body(bytes::Bytes::from(
                serde_json::to_vec(&body).expect("the request body serializes"),
            ))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let parsed = serde_json::from_slice(response.body()).unwrap_or(Value::Null);
        (status, parsed)
    }

    /// Create a queue in `region`, put `policy` on it through `SetQueueAttributes` when the
    /// case carries one, and answer the ARN Amazon SQS reports for it.
    async fn queue(&self, case: &str, region: &str, name: &str, policy: Option<&str>) -> String {
        let (status, created) = self
            .sqs(region, "CreateQueue", json!({"QueueName": name}))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: CreateQueue must succeed, got {status} with {created}"
        );
        let url = created["QueueUrl"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: CreateQueue answered {created}"))
            .to_string();
        if let Some(policy) = policy {
            let (status, answered) = self
                .sqs(
                    region,
                    "SetQueueAttributes",
                    json!({"QueueUrl": url, "Attributes": {"Policy": policy}}),
                )
                .await;
            assert_eq!(
                status, 200,
                "case {case:?}: SetQueueAttributes must succeed, got {status} with {answered}"
            );
        }
        let (status, attributes) = self
            .sqs(
                region,
                "GetQueueAttributes",
                json!({"QueueUrl": url, "AttributeNames": ["QueueArn"]}),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetQueueAttributes must succeed, got {status} with {attributes}"
        );
        attributes["Attributes"]["QueueArn"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case:?}: GetQueueAttributes answered {attributes}"))
            .to_string()
    }
}

/// A one-statement queue policy: `effect` to `principal` for `actions`, with an optional
/// `Condition`.
fn policy(effect: &str, principal: Value, actions: Value, condition: Option<Value>) -> String {
    let mut statement = json!({"Effect": effect, "Principal": principal, "Action": actions});
    if let Some(condition) = condition {
        statement["Condition"] = condition;
    }
    json!({"Version": "2012-10-17", "Statement": [statement]}).to_string()
}

/// One grant a finding reports, reduced to what the assertions read.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Grant {
    /// The principal type the statement keyed it by, and the principal itself.
    principal: (String, String),
    is_public: bool,
    actions: Vec<String>,
    /// The condition keys the statement constrains, key-ordered.
    condition: Vec<(String, String)>,
}

impl Grant {
    fn aws(value: &str, is_public: bool, actions: &[&str]) -> Self {
        Self {
            principal: ("AWS".to_string(), value.to_string()),
            is_public,
            actions: actions.iter().map(|action| action.to_string()).collect(),
            condition: Vec::new(),
        }
    }

    fn bound(mut self, key: &str, value: &str) -> Self {
        self.condition.push((key.to_string(), value.to_string()));
        self.condition.sort();
        self
    }
}

/// One finding off the wire, reduced to the same shape.
fn reduce(finding: &Value) -> Grant {
    let principal: Vec<(String, String)> = finding
        .get("principal")
        .and_then(Value::as_object)
        .map(|map| {
            let mut entries: Vec<(String, String)> = map
                .iter()
                .map(|(kind, value)| (kind.clone(), value.as_str().unwrap_or_default().to_string()))
                .collect();
            entries.sort();
            entries
        })
        .unwrap_or_default();
    assert!(
        principal.len() <= 1,
        "a finding reports one principal, got {finding:?}"
    );
    let mut condition: Vec<(String, String)> = finding
        .get("condition")
        .and_then(Value::as_object)
        .map(|map| {
            map.iter()
                .map(|(key, value)| (key.clone(), value.as_str().unwrap_or_default().to_string()))
                .collect()
        })
        .unwrap_or_default();
    condition.sort();
    Grant {
        principal: principal
            .into_iter()
            .next()
            .unwrap_or_else(|| (String::new(), String::new())),
        is_public: finding
            .get("isPublic")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        actions: finding
            .get("action")
            .and_then(Value::as_array)
            .map(|actions| {
                actions
                    .iter()
                    .map(|action| action.as_str().unwrap_or_default().to_string())
                    .collect()
            })
            .unwrap_or_default(),
        condition,
    }
}

/// One row of the table: a queue policy, and the external access the analyzer must report
/// for the queue carrying it.
struct Case {
    label: &'static str,
    /// The queue's `Policy` attribute, or `None` for a queue carrying none.
    policy: Option<String>,
    grants: Vec<Grant>,
}

/// Every row, built once so each case's policy is written beside what it must produce.
fn cases() -> Vec<Case> {
    let own = own_account();
    let external_role = format!("arn:aws:iam::{EXTERNAL_ACCOUNT}:role/peer");
    vec![
        Case {
            label: "an external account named by its id",
            policy: Some(policy(
                "Allow",
                json!({"AWS": EXTERNAL_ACCOUNT}),
                json!(SEND_MESSAGE),
                None,
            )),
            grants: vec![Grant::aws(EXTERNAL_ACCOUNT, false, &[SEND_MESSAGE])],
        },
        Case {
            label: "an external account named by its root ARN",
            policy: Some(policy(
                "Allow",
                json!({"AWS": format!("arn:aws:iam::{OTHER_ACCOUNT}:root")}),
                json!(SEND_MESSAGE),
                None,
            )),
            // The bare id and the `:root` ARN are the two spellings of one account, so the
            // finding names it the one way.
            grants: vec![Grant::aws(OTHER_ACCOUNT, false, &[SEND_MESSAGE])],
        },
        Case {
            label: "a role of an external account",
            policy: Some(policy(
                "Allow",
                json!({"AWS": external_role.clone()}),
                json!([SEND_MESSAGE, RECEIVE_MESSAGE]),
                None,
            )),
            grants: vec![Grant::aws(
                &external_role,
                false,
                &[SEND_MESSAGE, RECEIVE_MESSAGE],
            )],
        },
        Case {
            label: "every principal, with nothing binding the caller",
            policy: Some(policy(
                "Allow",
                json!("*"),
                json!(SEND_MESSAGE),
                None,
            )),
            grants: vec![Grant::aws("*", true, &[SEND_MESSAGE])],
        },
        Case {
            label: "every principal, bound by a source-account condition",
            policy: Some(policy(
                "Allow",
                json!({"AWS": "*"}),
                json!(SEND_MESSAGE),
                Some(json!({"StringEquals": {"aws:SourceAccount": own.clone()}})),
            )),
            // The wildcard still reaches principals outside the account, so the access is
            // reported; the condition binds the caller, so it is not public.
            grants: vec![
                Grant::aws("*", false, &[SEND_MESSAGE]).bound("aws:SourceAccount", &own)
            ],
        },
        Case {
            label: "the account's own root",
            policy: Some(policy(
                "Allow",
                json!({"AWS": own.clone()}),
                json!(SEND_MESSAGE),
                None,
            )),
            grants: Vec::new(),
        },
        Case {
            label: "an Amazon Web Services service principal",
            policy: Some(policy(
                "Allow",
                json!({"Service": "sns.amazonaws.com"}),
                json!(SEND_MESSAGE),
                None,
            )),
            grants: Vec::new(),
        },
        Case {
            label: "an external account denied",
            policy: Some(policy(
                "Deny",
                json!({"AWS": EXTERNAL_ACCOUNT}),
                json!(SEND_MESSAGE),
                None,
            )),
            grants: Vec::new(),
        },
        Case {
            label: "two statements naming two external accounts",
            policy: Some(
                json!({
                    "Version": "2012-10-17",
                    "Statement": [
                        {
                            "Effect": "Allow",
                            "Principal": {"AWS": EXTERNAL_ACCOUNT},
                            "Action": SEND_MESSAGE,
                        },
                        {
                            "Effect": "Allow",
                            "Principal": {"AWS": OTHER_ACCOUNT},
                            "Action": RECEIVE_MESSAGE,
                        },
                    ],
                })
                .to_string(),
            ),
            grants: vec![
                Grant::aws(EXTERNAL_ACCOUNT, false, &[SEND_MESSAGE]),
                Grant::aws(OTHER_ACCOUNT, false, &[RECEIVE_MESSAGE]),
            ],
        },
        Case {
            label: "a queue carrying no policy at all",
            policy: None,
            grants: Vec::new(),
        },
    ]
}

/// The whole table: each queue policy, on its own emulator, produces exactly the findings
/// the rule says it does — and every finding is about that queue, with the queue's
/// resource type, owner account and `ACTIVE` status.
#[tokio::test]
async fn a_queue_policy_reports_the_external_access_it_grants() {
    for (index, case) in cases().into_iter().enumerate() {
        let label = case.label;
        let emulator = Emulator::new();
        let queue_arn = emulator
            .queue(
                label,
                REGION,
                &format!("probe-{index}"),
                case.policy.as_deref(),
            )
            .await;
        let analyzer = emulator.analyzer(label, REGION, &format!("probe-{index}")).await;

        let findings = emulator.findings(label, REGION, &analyzer, None).await;
        let mut observed: Vec<Grant> = findings.iter().map(reduce).collect();
        observed.sort();
        let mut expected = case.grants.clone();
        expected.sort();
        assert_eq!(
            observed, expected,
            "case {label:?}: expected {expected:?}, got {findings:?}"
        );

        for finding in &findings {
            assert_eq!(
                finding.get("resource").and_then(Value::as_str),
                Some(queue_arn.as_str()),
                "case {label:?}: a finding must be about the queue, got {finding:?}"
            );
            assert_eq!(
                finding.get("resourceType").and_then(Value::as_str),
                Some(QUEUE_RESOURCE_TYPE),
                "case {label:?}: expected the queue's resource type, got {finding:?}"
            );
            assert_eq!(
                finding.get("resourceOwnerAccount").and_then(Value::as_str),
                Some(own_account().as_str()),
                "case {label:?}: expected the owning account, got {finding:?}"
            );
            assert_eq!(
                finding.get("status").and_then(Value::as_str),
                Some(STATUS_ACTIVE),
                "case {label:?}: expected an active finding, got {finding:?}"
            );
            // "It is populated for Amazon S3 bucket findings" (`FindingSummary$sources`):
            // a queue's finding carries none.
            assert!(
                finding.get("sources").is_none_or(Value::is_null),
                "case {label:?}: a queue finding carries no sources, got {finding:?}"
            );
            assert!(
                finding
                    .get("id")
                    .and_then(Value::as_str)
                    .is_some_and(|id| !id.is_empty()),
                "case {label:?}: a finding carries an id, got {finding:?}"
            );
        }
    }
}

/// Two reads of one analyzer report the same findings with the same ids: nothing of a
/// finding is minted per call, so a client that lists twice sees one finding rather than
/// two.
#[tokio::test]
async fn listing_a_queue_s_findings_twice_reports_the_same_ids() {
    let case = "repeated listing";
    let emulator = Emulator::new();
    emulator
        .queue(
            case,
            REGION,
            "stable",
            Some(&policy(
                "Allow",
                json!({"AWS": EXTERNAL_ACCOUNT}),
                json!(SEND_MESSAGE),
                None,
            )),
        )
        .await;
    let analyzer = emulator.analyzer(case, REGION, "stable").await;

    let first = emulator.findings(case, REGION, &analyzer, None).await;
    let second = emulator.findings(case, REGION, &analyzer, None).await;
    let ids = |findings: &[Value]| -> Vec<String> {
        findings
            .iter()
            .map(|finding| {
                finding
                    .get("id")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            })
            .collect()
    };
    assert_eq!(
        ids(&first),
        ids(&second),
        "case {case:?}: expected the same ids on both reads, got {first:?} then {second:?}"
    );
    assert_eq!(
        first.len(),
        1,
        "case {case:?}: expected one finding, got {first:?}"
    );
}

/// An analyzer is a Regional resource: it reports the queues of its OWN Region, and a queue
/// of another Region is the analyzer of that Region's to report.
#[tokio::test]
async fn an_analyzer_reports_the_queues_of_its_own_region() {
    let case = "regional scoping";
    let emulator = Emulator::new();
    let public = policy("Allow", json!("*"), json!(SEND_MESSAGE), None);
    let home_queue = emulator
        .queue(case, REGION, "home", Some(&public))
        .await;
    let away_queue = emulator
        .queue(case, OTHER_REGION, "away", Some(&public))
        .await;
    assert_ne!(
        home_queue, away_queue,
        "case {case:?}: the two queues are two resources"
    );

    for (region, expected) in [(REGION, &home_queue), (OTHER_REGION, &away_queue)] {
        // An analyzer name is unique to the account, so each Region's analyzer is named for
        // the Region it was created in.
        let analyzer = emulator
            .analyzer(case, region, &format!("regional-{region}"))
            .await;
        let findings = emulator.findings(case, region, &analyzer, None).await;
        let resources: Vec<&str> = findings
            .iter()
            .filter_map(|finding| finding.get("resource").and_then(Value::as_str))
            .collect();
        assert_eq!(
            resources,
            vec![expected.as_str()],
            "case {case:?}: the {region} analyzer reports the {region} queue, got {findings:?}"
        );
    }
}

/// What the analyzer reports ABOUT the queue it analyzed, read back through
/// `GetAnalyzedResource`, and the `filter` that selects a queue's findings out of a listing.
#[tokio::test]
async fn an_analyzed_queue_is_reported_through_its_own_record_and_filter() {
    let case = "analyzed queue";
    let emulator = Emulator::new();
    let queue_arn = emulator
        .queue(
            case,
            REGION,
            "reported",
            Some(&policy(
                "Allow",
                json!("*"),
                json!([SEND_MESSAGE, RECEIVE_MESSAGE]),
                None,
            )),
        )
        .await;
    let analyzer = emulator.analyzer(case, REGION, "reported").await;

    let record = emulator
        .analyzed_resource(case, REGION, &analyzer, &queue_arn)
        .await;
    assert_eq!(
        record.get("resourceArn").and_then(Value::as_str),
        Some(queue_arn.as_str()),
        "case {case:?}: expected the queue's own record, got {record:?}"
    );
    assert_eq!(
        record.get("resourceType").and_then(Value::as_str),
        Some(QUEUE_RESOURCE_TYPE),
        "case {case:?}: expected the queue's resource type, got {record:?}"
    );
    assert_eq!(
        record.get("isPublic").and_then(Value::as_bool),
        Some(true),
        "case {case:?}: the wildcard grant is public, got {record:?}"
    );
    let mut actions: Vec<&str> = record
        .get("actions")
        .and_then(Value::as_array)
        .map(|actions| actions.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    actions.sort_unstable();
    assert_eq!(
        actions,
        vec![RECEIVE_MESSAGE, SEND_MESSAGE],
        "case {case:?}: expected the statement's actions, got {record:?}"
    );

    // A criterion naming the finding's `resourceType` selects the queue's findings, which is
    // what a client filtering a listing by resource type asks for.
    let selected = emulator
        .findings(
            case,
            REGION,
            &analyzer,
            Some(json!({"resourceType": {"eq": [QUEUE_RESOURCE_TYPE]}})),
        )
        .await;
    assert_eq!(
        selected.len(),
        1,
        "case {case:?}: expected the queue's one finding, got {selected:?}"
    );
    let rejected = emulator
        .findings(
            case,
            REGION,
            &analyzer,
            Some(json!({"resourceType": {"neq": [QUEUE_RESOURCE_TYPE]}})),
        )
        .await;
    assert!(
        rejected.is_empty(),
        "case {case:?}: expected no finding of another resource type, got {rejected:?}"
    );
}

// ---------------------------------------------------------------------------
// The on-demand scan and the read of what it analyzed
// ---------------------------------------------------------------------------

/// What one row expects of the record `GetAnalyzedResource` reports for the scanned queue.
#[derive(Debug, PartialEq, Eq)]
struct Record {
    is_public: bool,
    /// Every action the record reports, sorted: WHICH actions it reports is the rule, not
    /// the order they come in.
    actions: Vec<String>,
    /// How the access is shared, which `AnalyzedResource$sharedVia` is "populated for Amazon
    /// S3 bucket findings": a queue's record reports none.
    shared_via: Vec<String>,
    /// "The current status of the finding generated from the analyzed resource"
    /// (`AnalyzedResource$status`): absent for a resource the analysis found no finding for.
    status: Option<String>,
}

impl Record {
    /// A queue the analyzer analyzed that grants nothing outside the account: reported, with
    /// none of the members that speak about a finding.
    fn granting_nothing() -> Self {
        Self {
            is_public: false,
            actions: Vec::new(),
            shared_via: Vec::new(),
            status: None,
        }
    }

    /// A queue whose policy grants the external access its findings report.
    fn granting(is_public: bool, actions: &[&str]) -> Self {
        Self {
            is_public,
            actions: actions.iter().map(|action| action.to_string()).collect(),
            shared_via: Vec::new(),
            status: Some(STATUS_ACTIVE.to_string()),
        }
    }
}

/// One record off the wire, reduced to the same shape.
fn reduce_record(record: &Value) -> Record {
    fn sorted(record: &Value, member: &str) -> Vec<String> {
        let mut values: Vec<String> = record
            .get(member)
            .and_then(Value::as_array)
            .map(|values| {
                values
                    .iter()
                    .map(|value| value.as_str().unwrap_or_default().to_string())
                    .collect()
            })
            .unwrap_or_default();
        values.sort();
        values
    }
    Record {
        is_public: record
            .get("isPublic")
            .and_then(Value::as_bool)
            .unwrap_or_else(|| panic!("isPublic is a required member, got {record:?}")),
        actions: sorted(record, "actions"),
        shared_via: sorted(record, "sharedVia"),
        status: record
            .get("status")
            .filter(|status| !status.is_null())
            .map(|status| status.as_str().unwrap_or_default().to_string()),
    }
}

/// Look again until `GetAnalyzedResource` serves the record for `resource_arn`, and answer
/// it.
///
/// The wait is for the CONDITION, not for a span: the loop re-reads until the record is
/// served or [`ANALYSIS_DEADLINE`] passes, so no case depends on how fast the host runs.
async fn record_once_served(
    case: &str,
    emulator: &Emulator,
    analyzer_arn: &str,
    resource_arn: &str,
) -> Value {
    let deadline = Instant::now() + ANALYSIS_DEADLINE;
    loop {
        let reply = emulator
            .analyzed_resource_reply(REGION, analyzer_arn, resource_arn)
            .await;
        if reply["status"] == 200 {
            return reply["body"]["resource"].clone();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the analyzer never reported a record for {resource_arn:?}, last \
             read {reply:?}"
        );
        ::tokio::task::yield_now().await;
    }
}

/// RULE: a resource of the analyzer's own account and Region, of a type this emulator
/// analyzes, is an ANALYZED resource whatever its resource-based policy grants and whether
/// or not it holds one at all — so a scan of it is observable through
/// `GetAnalyzedResource`, which reports the resource with `isPublic` false and none of the
/// members that speak about a finding when it grants nothing outside the account; only an
/// ARN naming no such resource is refused as not found.
///
/// Rows differ along what the policy grants and whether there is a policy at all: no
/// `Policy` attribute (the recorded case), a grant to a service principal, a grant to the
/// analyzer's own account, a `Deny` to an external account, a named external account, and
/// every principal.
#[tokio::test]
async fn an_on_demand_scan_of_a_queue_is_observable_whatever_its_policy_grants() {
    let own = own_account();
    // (case, the queue's `Policy` attribute, the record expected for it)
    let cases: Vec<(&str, Option<String>, Record)> = vec![
        (
            "a queue carrying no Policy attribute at all",
            None,
            Record::granting_nothing(),
        ),
        (
            "a queue granting only a service principal",
            // A service acting on the account's own behalf is not an entity outside it, so
            // the analysis found no external access about the queue.
            Some(policy(
                "Allow",
                json!({"Service": "sns.amazonaws.com"}),
                json!(SEND_MESSAGE),
                None,
            )),
            Record::granting_nothing(),
        ),
        (
            "a queue granting only the analyzer's own account",
            Some(policy(
                "Allow",
                json!({"AWS": format!("arn:aws:iam::{own}:root")}),
                json!(SEND_MESSAGE),
                None,
            )),
            Record::granting_nothing(),
        ),
        (
            "a queue denying an external account",
            Some(policy(
                "Deny",
                json!({"AWS": EXTERNAL_ACCOUNT}),
                json!(SEND_MESSAGE),
                None,
            )),
            Record::granting_nothing(),
        ),
        (
            "a queue granting a named external account",
            Some(policy(
                "Allow",
                json!({"AWS": EXTERNAL_ACCOUNT}),
                json!(SEND_MESSAGE),
                None,
            )),
            Record::granting(false, &[SEND_MESSAGE]),
        ),
        (
            "a queue granting every principal",
            Some(policy(
                "Allow",
                json!("*"),
                json!([SEND_MESSAGE, RECEIVE_MESSAGE]),
                None,
            )),
            Record::granting(true, &[RECEIVE_MESSAGE, SEND_MESSAGE]),
        ),
    ];

    for (index, (case, queue_policy, expected)) in cases.into_iter().enumerate() {
        let emulator = Emulator::new();
        let queue_arn = emulator
            .queue(case, REGION, &format!("scanned-{index}"), queue_policy.as_deref())
            .await;
        let analyzer = emulator
            .analyzer(case, REGION, &format!("scanned-{index}"))
            .await;

        // The on-demand scan the client asks for: "Immediately starts a scan of the
        // policies applied to the specified resource."
        let scan = emulator
            .start_resource_scan(REGION, &analyzer, &queue_arn)
            .await;
        assert_eq!(
            scan["status"], 200,
            "case {case:?}: StartResourceScan must be accepted, got {scan:?}"
        );

        let record = record_once_served(case, &emulator, &analyzer, &queue_arn).await;
        assert_eq!(
            reduce_record(&record),
            expected,
            "case {case:?}: expected {expected:?}, got {record:?}"
        );
        assert_eq!(
            record.get("resourceArn").and_then(Value::as_str),
            Some(queue_arn.as_str()),
            "case {case:?}: the record must name the scanned queue, got {record:?}"
        );
        assert_eq!(
            record.get("resourceType").and_then(Value::as_str),
            Some(QUEUE_RESOURCE_TYPE),
            "case {case:?}: expected the queue's resource type, got {record:?}"
        );
        assert_eq!(
            record.get("resourceOwnerAccount").and_then(Value::as_str),
            Some(own.as_str()),
            "case {case:?}: the record must name the owning account, got {record:?}"
        );
        assert!(
            record.get("error").is_none_or(Value::is_null),
            "case {case:?}: an analyzable queue reports no error, got {record:?}"
        );
        // The three `@required` instants of `AnalyzedResource`, in the `date-time` form the
        // model declares for this service's `Timestamp`.
        for instant in ["createdAt", "analyzedAt", "updatedAt"] {
            assert!(
                record
                    .get(instant)
                    .and_then(Value::as_str)
                    .is_some_and(|text| text.contains('T') && text.ends_with('Z')),
                "case {case:?}: {instant} must be an RFC 3339 instant, got {record:?}"
            );
        }

        // Reading it again reports the same record: nothing of it is minted per call.
        let again = emulator
            .analyzed_resource(case, REGION, &analyzer, &queue_arn)
            .await;
        assert_eq!(
            again, record,
            "case {case:?}: two reads must report the same record, got {again:?}"
        );

        // The control the rule keeps: an ARN of the same form naming no queue of this
        // account is still refused as not found.
        let absent_arn = format!("arn:aws:sqs:{REGION}:{own}:never-created-{index}");
        let absent = emulator
            .analyzed_resource_reply(REGION, &analyzer, &absent_arn)
            .await;
        assert_eq!(
            absent["status"], 404,
            "case {case:?}: an ARN naming no queue is refused as not found, got {absent:?}"
        );
        assert_eq!(
            absent["body"]["message"].as_str(),
            Some(NOT_FOUND_MESSAGE),
            "case {case:?}: expected the fixed text {NOT_FOUND_MESSAGE:?}, got {absent:?}"
        );
        assert_eq!(
            absent["body"]["resourceId"].as_str(),
            Some(absent_arn.as_str()),
            "case {case:?}: the refusal must carry the ARN asked about, got {absent:?}"
        );
    }
}

/// RULE: the operations this service documents as "supported only for external access
/// analyzers" — the on-demand scan and the read of what it analyzed — refuse an analyzer of
/// any other family with `ValidationException` (HTTP 400), the modelled
/// field-validation reason, no `fieldList` (no single member is at fault) and this refusal
/// class's own fixed text, which reports the analyzer's TYPE as what is wrong; the refused
/// analyzer is left exactly as it was.
///
/// Rows span every analyzer family that is not an external access analyzer, and both
/// operations.
#[tokio::test]
async fn the_external_access_only_operations_refuse_another_analyzer_family() {
    let case = "analyzer family";
    let emulator = Emulator::new();
    let queue_arn = emulator.queue(case, REGION, "family", None).await;

    // Every `Type` the model declares that configures unused or internal access — the
    // complement of the external access types (`ACCOUNT`, `ORGANIZATION`).
    let configured: &[&str] = &[
        "ACCOUNT_UNUSED_ACCESS",
        "ORGANIZATION_UNUSED_ACCESS",
        "ACCOUNT_INTERNAL_ACCESS",
        "ORGANIZATION_INTERNAL_ACCESS",
    ];

    for analyzer_type in configured {
        let name = analyzer_type.to_lowercase();
        let analyzer = emulator
            .analyzer_of_type(case, REGION, &name, analyzer_type)
            .await;

        let scan = emulator
            .start_resource_scan(REGION, &analyzer, &queue_arn)
            .await;
        let read = emulator
            .analyzed_resource_reply(REGION, &analyzer, &queue_arn)
            .await;
        for (operation, reply) in [("StartResourceScan", &scan), ("GetAnalyzedResource", &read)] {
            let row = format!("{operation} against {analyzer_type}");
            assert_eq!(
                reply["status"], 400,
                "case {row:?}: expected HTTP 400, got {reply:?}"
            );
            assert_eq!(
                reply["body"]["message"].as_str(),
                Some(INVALID_ANALYZER_TYPE),
                "case {row:?}: expected the fixed text {INVALID_ANALYZER_TYPE:?}, got {reply:?}"
            );
            assert_eq!(
                reply["body"]["reason"].as_str(),
                Some(wire_reason("fieldValidationFailed")),
                "case {row:?}: expected the modelled reason, got {reply:?}"
            );
            assert!(
                reply["body"]["fieldList"].is_null(),
                "case {row:?}: no single member is at fault, so there is no fieldList, got \
                 {reply:?}"
            );
            // The text is about the analyzer's type, not about this request: neither the
            // operation, nor the analyzer, nor the type it turned out to be is in it.
            let message = reply["body"]["message"].as_str().unwrap_or_default();
            for leaked in [operation, name.as_str(), *analyzer_type] {
                assert!(
                    !message.contains(leaked),
                    "case {row:?}: the text must carry no request content, but {message:?} \
                     contains {leaked:?}"
                );
            }
        }

        // The refusals changed nothing: the analyzer still reports the family it was
        // created with, and is still active.
        let read_back = emulator.get_analyzer(REGION, &name).await;
        assert_eq!(
            read_back["body"]["analyzer"]["type"].as_str(),
            Some(*analyzer_type),
            "case {analyzer_type:?}: a refused call leaves the analyzer's type alone, got \
             {read_back:?}"
        );
        assert_eq!(
            read_back["body"]["analyzer"]["status"].as_str(),
            Some(STATUS_ACTIVE),
            "case {analyzer_type:?}: a refused call leaves the analyzer active, got \
             {read_back:?}"
        );
    }

    // The positive control: an EXTERNAL access analyzer serves both operations for the same
    // policy-less queue.
    let external = emulator.analyzer(case, REGION, "external").await;
    let scan = emulator
        .start_resource_scan(REGION, &external, &queue_arn)
        .await;
    assert_eq!(
        scan["status"], 200,
        "case {case:?}: an external access analyzer scans the queue, got {scan:?}"
    );
    let record = record_once_served(case, &emulator, &external, &queue_arn).await;
    assert_eq!(
        reduce_record(&record),
        Record::granting_nothing(),
        "case {case:?}: the policy-less queue is analyzed and grants nothing, got {record:?}"
    );
}
