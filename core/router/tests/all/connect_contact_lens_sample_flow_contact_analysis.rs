// SPDX-License-Identifier: CC0-1.0

//! A real contact on a fresh Amazon Connect instance, graded by Amazon Connect Contact
//! Lens — the two services driven together over one assembled `MultiServiceRouter`.
//!
//! RULES under test, each end to end over the wire path a client takes:
//!
//! 1. a new Amazon Connect instance ships with the documented SET of sample `CONTACT_FLOW`
//!    flows, one per distinct sample name, so paginating `ListContactFlows` and looking a
//!    sample up by name resolves to exactly one `ContactFlowId` a contact can be started
//!    on;
//! 2. the contact that start reports reads back through `DescribeContact` — its channel,
//!    its initiation method, and its disconnect instant once it has been stopped;
//! 3. Contact Lens answers `ListRealtimeContactAnalysisSegments` for a contact with no
//!    real-time analysis with its modelled `ResourceNotFoundException` (HTTP 404) and the
//!    one fixed sentence, while the contact is open, after it is stopped, and with a
//!    well-formed page token this service never issued;
//! 4. a request that breaks a modelled input constraint is instead the modelled
//!    `InvalidRequestException` (HTTP 400) whose finding list states what is WRONG with the
//!    request first — in the order the input shape declares its members, each violated
//!    numeric member's unsupported-`format` statement beside its own finding — and the
//!    statements about the carried members nothing is wrong with after all of them.
//!
//! The tables span what each rule generalises over: which sample name is looked up, which
//! page size the list is walked with, either side of the contact's own stop, and which
//! member of the analysis request breaks which clause class.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// A SigV4 `Authorization` header whose credential scope names the signing name both
/// services share (`connect`), which is the routing key the router reads first. The
/// signature is never checked: the router here runs with request authentication off.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIAIOSFODNN7EXAMPLE/20260101/us-east-1/connect/aws4_request, \
     SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000";

/// Contact Lens's own route for the analysis read
/// (`smithy_query(query="operation",operation="ListRealtimeContactAnalysisSegments")`:
/// `POST /realtime-contact-analysis/analysis-segments`).
const ANALYSIS_URI: &str = "/realtime-contact-analysis/analysis-segments";

/// `ContactFlowType$CONTACT_FLOW`: the type of a routable inbound flow, which is what a
/// caller discovering a flow to start a contact on filters for.
const CONTACT_FLOW: &str = "CONTACT_FLOW";

/// Sample flows the Amazon Connect Administrator Guide publishes for a new instance
/// ("Sample flows"): the routing sample a task or chat contact is started on, plus samples
/// no issue cited. The emulator's own catalog is
/// `service_com_amazonaws_connect_amazonconnectservice::state::DEFAULT_CONTACT_FLOWS`,
/// whose documentation names that same source.
const SAMPLE_FLOW_NAMES: [&str; 3] = [
    "Sample queue configurations flow",
    "Sample recording behavior",
    "Sample inbound flow (first contact experience)",
];

/// `InstanceStatus$ACTIVE`, the status a created instance reaches once the clock owes it.
const ACTIVE: &str = "ACTIVE";

/// How long a suite keeps looking for a condition the clock owes before giving up —
/// generous, because what is asserted is that the condition HOLDS, never how fast the host
/// reached it.
const DEADLINE: Duration = Duration::from_secs(120);

/// How long to wait between two looks while polling for such a condition.
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// The fixed sentence Contact Lens refuses a contact with no real-time analysis with.
const NOT_FOUND_MESSAGE: &str = "Real-time contact analysis not found.";

/// The error codes the two refusals carry, as restJson1 names the modelled shapes.
const RESOURCE_NOT_FOUND: &str = "ResourceNotFoundException";
const INVALID_REQUEST: &str = "InvalidRequestException";

/// The fixed text Contact Lens puts in front of its body validator's finding list.
const FINDING_ENVELOPE: &str = "Invalid request body";

/// The modelled `@range` of the analysis read's `MaxResults` (1..100): the bounds a row sits
/// past.
const MAX_RESULTS_MINIMUM: i32 = 1;
const MAX_RESULTS_MAXIMUM: i32 = 100;

/// What one answered request carries: the status, the restJson1 error discriminator and the
/// parsed body.
struct Answer {
    status: u16,
    error_code: String,
    body: Value,
}

impl Answer {
    /// The message of an error body, under either spelling: a modelled error of these
    /// services declares `Message`, while a front door's own refusal carries `message`.
    fn message(&self) -> String {
        self.body
            .get("Message")
            .or_else(|| self.body.get("message"))
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    }
}

/// The assembled emulator: Amazon Connect and Contact Lens over ONE shared engine, which is
/// what lets the contact one service started be graded by the other.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(
            service_com_amazonaws_connect_amazonconnectservice::EmulatedService::new(Arc::clone(
                &engine,
            )),
        );
        router.register_service(
            service_com_amazonaws_connectcontactlens_amazonconnectcontactlens::EmulatedService::new(
                Arc::clone(&engine),
            ),
        );
        Self { router }
    }

    async fn send(&self, method: &str, uri: &str, body: Option<Value>) -> Answer {
        let payload = body.map_or_else(Bytes::new, |value| {
            Bytes::from(serde_json::to_vec(&value).expect("the request body serializes"))
        });
        let request = http::Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "connect.us-east-1.amazonaws.com")
            .header("content-type", "application/json")
            .header("authorization", AUTHORIZATION)
            .body(payload)
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let error_code = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let parsed = if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        Answer {
            status,
            error_code,
            body: parsed,
        }
    }

    /// `CreateInstance`, then `DescribeInstance` until the instance reports `ACTIVE`: the
    /// bootstrap a client goes through before it uses a new contact center.
    async fn active_instance(&self, alias: &str) -> String {
        let created = self
            .send(
                "PUT",
                "/instance",
                Some(json!({
                    "IdentityManagementType": "CONNECT_MANAGED",
                    "InstanceAlias": alias,
                    "InboundCallsEnabled": true,
                    "OutboundCallsEnabled": false,
                })),
            )
            .await;
        assert_eq!(
            created.status, 200,
            "setup: CreateInstance got {} {} {}",
            created.status, created.error_code, created.body
        );
        let instance_id = created.body["Id"]
            .as_str()
            .unwrap_or_else(|| panic!("setup: CreateInstance answers an Id, got {}", created.body))
            .to_string();

        // Look again until the status holds, never for a fixed time: what is asserted is
        // that the instance BECOMES active, not how quickly.
        let started = Instant::now();
        loop {
            let described = self
                .send("GET", &format!("/instance/{instance_id}"), None)
                .await;
            assert_eq!(
                described.status, 200,
                "setup: DescribeInstance got {} {} {}",
                described.status, described.error_code, described.body
            );
            let status = described.body["Instance"]["InstanceStatus"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            if status == ACTIVE {
                return instance_id;
            }
            assert!(
                started.elapsed() < DEADLINE,
                "setup: the instance never reached {ACTIVE}, last status {status:?}"
            );
            tokio::time::sleep(LOOK_AGAIN).await;
        }
    }

    /// `ListRealtimeContactAnalysisSegments` on Contact Lens.
    async fn analysis(&self, body: Value) -> Answer {
        self.send("POST", ANALYSIS_URI, Some(body)).await
    }
}

/// Every `(Name, [Id])` `ListContactFlows` reports for `flow_types`, walked to exhaustion
/// `page_size` at a time — the name lookup a client does over the PAGES.
async fn flow_ids_by_name(
    emulator: &Emulator,
    case: &str,
    instance_id: &str,
    page_size: Option<i32>,
    flow_types: &[&str],
) -> BTreeMap<String, Vec<String>> {
    let mut found: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut token: Option<String> = None;
    // The pages are bounded by the inventory, so a token that never cleared cannot loop
    // forever.
    for _ in 0..100 {
        let mut params: Vec<String> = Vec::new();
        if let Some(size) = page_size {
            params.push(format!("maxResults={size}"));
        }
        if let Some(token) = &token {
            params.push(format!("nextToken={token}"));
        }
        for flow_type in flow_types {
            params.push(format!("contactFlowTypes={flow_type}"));
        }
        let uri = format!(
            "/contact-flows-summary/{instance_id}{}{}",
            if params.is_empty() { "" } else { "?" },
            params.join("&")
        );
        let listed = emulator.send("GET", &uri, None).await;
        assert_eq!(
            listed.status, 200,
            "case {case:?}: ListContactFlows got {} {} {}",
            listed.status, listed.error_code, listed.body
        );
        for summary in listed.body["ContactFlowSummaryList"]
            .as_array()
            .unwrap_or_else(|| panic!("case {case:?}: a summary list, got {}", listed.body))
        {
            let name = summary["Name"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: a summary Name, got {summary}"))
                .to_string();
            let id = summary["Id"]
                .as_str()
                .unwrap_or_else(|| panic!("case {case:?}: a summary Id, got {summary}"))
                .to_string();
            found.entry(name).or_default().push(id);
        }
        match listed.body["NextToken"].as_str() {
            Some(next) => token = Some(next.to_string()),
            None => return found,
        }
    }
    panic!("case {case:?}: the pages never ended")
}

/// The one id the sample called `name` resolves to on `instance_id`, asserting that the
/// lookup is unambiguous.
async fn sample_flow_id(
    emulator: &Emulator,
    case: &str,
    instance_id: &str,
    page_size: Option<i32>,
    name: &str,
) -> String {
    let found = flow_ids_by_name(emulator, case, instance_id, page_size, &[CONTACT_FLOW]).await;
    let ids = found.get(name).cloned().unwrap_or_default();
    assert_eq!(
        ids.len(),
        1,
        "case {case:?}: a new instance should hold one {name:?} of type {CONTACT_FLOW}, got \
         {ids:?} among {:?}",
        found.keys().collect::<Vec<_>>()
    );
    ids[0].clone()
}

/// `StartChatContact` on `flow_id`, answering the `ContactId` it reports.
async fn start_chat(emulator: &Emulator, case: &str, instance_id: &str, flow_id: &str) -> String {
    let started = emulator
        .send(
            "PUT",
            "/contact/chat",
            Some(json!({
                "InstanceId": instance_id,
                "ContactFlowId": flow_id,
                "ParticipantDetails": { "DisplayName": "Customer Pat" },
            })),
        )
        .await;
    assert_eq!(
        started.status, 200,
        "case {case:?}: StartChatContact got {} {} {}",
        started.status, started.error_code, started.body
    );
    started.body["ContactId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: expected a ContactId, got {}", started.body))
        .to_string()
}

/// The pattern finding Contact Lens's body validator words a `@pattern` clause as: the
/// expression the WHOLE value has to satisfy, and the value the caller submitted.
fn pattern_finding(value: &str) -> String {
    format!(r#"ECMA 262 regex ".*\S.*" does not match input string "{value}""#)
}

/// The statement about the `int32` format attribute that validator does not implement, which
/// every carried integral member owes.
fn int32_finding() -> String {
    "format attribute \"int32\" not supported".to_string()
}

/// The whole message a finding list is stated as.
fn finding_message(findings: &[String]) -> String {
    format!("{FINDING_ENVELOPE}: [{}]", findings.join(", "))
}

/// RULE 1 + 2 + 3: the sample a client discovers by name on a fresh instance is a flow a
/// contact can be started on; that contact reads back through `DescribeContact`; and Contact
/// Lens reports no real-time analysis for it — before and after the contact is stopped, and
/// with a page token it never issued.
#[tokio::test]
async fn a_contact_started_on_a_sample_flow_has_no_real_time_analysis() {
    let emulator = Emulator::new();
    let instance_id = emulator.active_instance("lenssamples").await;

    // Every documented sample name resolves on its own, whatever page size the list is
    // walked with: the lookup is over the pages, not over one response.
    for name in SAMPLE_FLOW_NAMES {
        for page_size in [Some(1), Some(3), None] {
            let case = format!("{name} at maxResults={page_size:?}");
            let flow_id = sample_flow_id(&emulator, &case, &instance_id, page_size, name).await;
            let described = emulator
                .send("GET", &format!("/contact-flows/{instance_id}/{flow_id}"), None)
                .await;
            assert_eq!(
                described.status, 200,
                "case {case:?}: DescribeContactFlow got {} {} {}",
                described.status, described.error_code, described.body
            );
            assert_eq!(
                described.body["ContactFlow"]["Name"],
                json!(name),
                "case {case:?}: expected the sample's own name, got {}",
                described.body
            );
        }
    }

    // The routing sample the suite starts its contact on.
    let routing_flow = SAMPLE_FLOW_NAMES[0];
    let flow_id = sample_flow_id(&emulator, routing_flow, &instance_id, Some(2), routing_flow).await;
    let contact_id = start_chat(&emulator, routing_flow, &instance_id, &flow_id).await;

    let read = emulator
        .send("GET", &format!("/contacts/{instance_id}/{contact_id}"), None)
        .await;
    assert_eq!(
        read.status, 200,
        "case \"the open contact\": DescribeContact got {} {} {}",
        read.status, read.error_code, read.body
    );
    for (member, expected) in [
        ("Id", json!(contact_id.clone())),
        ("Channel", json!("CHAT")),
        ("InitiationMethod", json!("API")),
    ] {
        assert_eq!(
            read.body["Contact"][member], expected,
            "case \"the open contact\": expected {member} {expected}, got {}",
            read.body
        );
    }
    assert_eq!(
        read.body["Contact"]["DisconnectTimestamp"],
        Value::Null,
        "case \"the open contact\": a contact nothing has ended reports no \
         DisconnectTimestamp, got {}",
        read.body
    );

    // (case, the analysis request) — the open contact, with and without a page size, and
    // with a well-formed base64 token this service never issued.
    let open_rows: Vec<(&str, Value)> = vec![
        (
            "no page members at all",
            json!({ "InstanceId": instance_id, "ContactId": contact_id }),
        ),
        (
            "the smallest page size",
            json!({
                "InstanceId": instance_id,
                "ContactId": contact_id,
                "MaxResults": MAX_RESULTS_MINIMUM,
            }),
        ),
        (
            "an unissued page token",
            json!({
                "InstanceId": instance_id,
                "ContactId": contact_id,
                "NextToken": "c2VnbWVudHM6NDI=",
            }),
        ),
    ];
    for (case, body) in open_rows {
        let refused = emulator.analysis(body).await;
        assert_eq!(
            (refused.status, refused.error_code.as_str()),
            (404, RESOURCE_NOT_FOUND),
            "case {case:?}: expected 404 {RESOURCE_NOT_FOUND}, got {} {} {}",
            refused.status,
            refused.error_code,
            refused.body
        );
        assert_eq!(
            refused.message(),
            NOT_FOUND_MESSAGE,
            "case {case:?}: expected {NOT_FOUND_MESSAGE:?}, got {:?}",
            refused.message()
        );
    }

    // Stopping the contact changes what the contact reports, not whether it has analysis.
    let stopped = emulator
        .send(
            "POST",
            "/contact/stop",
            Some(json!({ "InstanceId": instance_id, "ContactId": contact_id })),
        )
        .await;
    assert_eq!(
        stopped.status, 200,
        "case \"the stop\": StopContact got {} {} {}",
        stopped.status, stopped.error_code, stopped.body
    );
    let reread = emulator
        .send("GET", &format!("/contacts/{instance_id}/{contact_id}"), None)
        .await;
    assert_eq!(
        reread.status, 200,
        "case \"the stopped contact\": DescribeContact got {} {} {}",
        reread.status, reread.error_code, reread.body
    );
    assert!(
        reread.body["Contact"]["DisconnectTimestamp"].as_f64().is_some(),
        "case \"the stopped contact\": expected a DisconnectTimestamp once the contact has \
         ended, got {}",
        reread.body
    );

    let after_stop = emulator
        .analysis(json!({ "InstanceId": instance_id, "ContactId": contact_id }))
        .await;
    assert_eq!(
        (after_stop.status, after_stop.error_code.as_str()),
        (404, RESOURCE_NOT_FOUND),
        "case \"after the stop\": expected 404 {RESOURCE_NOT_FOUND}, got {} {} {}",
        after_stop.status,
        after_stop.error_code,
        after_stop.body
    );
    assert_eq!(
        after_stop.message(),
        NOT_FOUND_MESSAGE,
        "case \"after the stop\": expected {NOT_FOUND_MESSAGE:?}, got {:?}",
        after_stop.message()
    );
}

/// RULE 1 + 2 + 3, for a TASK contact: the routing sample a client discovers by name is a
/// flow a task can be started on; the task reads back as a `TASK`-channel contact; and
/// Contact Lens reports no real-time analysis for it, leaving the contact readable
/// unchanged.
#[tokio::test]
async fn a_task_started_on_the_routing_sample_has_no_real_time_analysis() {
    let emulator = Emulator::new();
    let instance_id = emulator.active_instance("lenstask").await;
    let routing_flow = SAMPLE_FLOW_NAMES[0];
    let flow_id = sample_flow_id(&emulator, routing_flow, &instance_id, Some(1), routing_flow).await;

    let started = emulator
        .send(
            "PUT",
            "/contact/task",
            Some(json!({
                "InstanceId": instance_id,
                "ContactFlowId": flow_id,
                "Name": "Call the customer back",
            })),
        )
        .await;
    assert_eq!(
        started.status, 200,
        "case \"the task start\": StartTaskContact got {} {} {}",
        started.status, started.error_code, started.body
    );
    let contact_id = started.body["ContactId"]
        .as_str()
        .unwrap_or_else(|| {
            panic!(
                "case \"the task start\": expected a ContactId, got {}",
                started.body
            )
        })
        .to_string();

    let read = emulator
        .send("GET", &format!("/contacts/{instance_id}/{contact_id}"), None)
        .await;
    assert_eq!(
        read.status, 200,
        "case \"the task\": DescribeContact got {} {} {}",
        read.status, read.error_code, read.body
    );
    for (member, expected) in [
        ("Id", json!(contact_id.clone())),
        ("Channel", json!("TASK")),
        ("InitiationMethod", json!("API")),
        ("Name", json!("Call the customer back")),
    ] {
        assert_eq!(
            read.body["Contact"][member], expected,
            "case \"the task\": expected {member} {expected}, got {}",
            read.body
        );
    }

    // (case, the analysis request's page size) — the task has no analysis whichever page
    // size the caller asks for.
    for page_size in [None, Some(MAX_RESULTS_MINIMUM), Some(MAX_RESULTS_MAXIMUM)] {
        let mut body = json!({ "InstanceId": instance_id, "ContactId": contact_id });
        if let Some(size) = page_size {
            body["MaxResults"] = json!(size);
        }
        let refused = emulator.analysis(body).await;
        assert_eq!(
            (refused.status, refused.error_code.as_str()),
            (404, RESOURCE_NOT_FOUND),
            "case MaxResults={page_size:?}: expected 404 {RESOURCE_NOT_FOUND}, got {} {} {}",
            refused.status,
            refused.error_code,
            refused.body
        );
        assert_eq!(
            refused.message(),
            NOT_FOUND_MESSAGE,
            "case MaxResults={page_size:?}: expected {NOT_FOUND_MESSAGE:?}, got {:?}",
            refused.message()
        );
    }

    // The refused lookup left the contact exactly as it was.
    let reread = emulator
        .send("GET", &format!("/contacts/{instance_id}/{contact_id}"), None)
        .await;
    assert_eq!(
        reread.body["Contact"], read.body["Contact"],
        "case \"the task\": a refused analysis lookup must leave the contact unchanged"
    );
}

/// RULE 4: a constraint the request breaks is the modelled `InvalidRequestException`, whose
/// finding list states the findings about the VALUES first — in member order, a violated
/// numeric member's `format` statement beside its own finding — and the statements about the
/// carried members nothing is wrong with last.
#[tokio::test]
async fn a_broken_constraint_lists_its_findings_before_the_carried_format_statements() {
    let emulator = Emulator::new();
    let instance_id = emulator.active_instance("lensfindings").await;
    let routing_flow = SAMPLE_FLOW_NAMES[0];
    let flow_id = sample_flow_id(&emulator, routing_flow, &instance_id, None, routing_flow).await;
    let contact_id = start_chat(&emulator, routing_flow, &instance_id, &flow_id).await;

    // (case, the members merged onto the minimal analysis request, the findings in order)
    let rows: Vec<(&str, Value, Vec<String>)> = vec![
        (
            "a blank page token beside a page size",
            json!({ "NextToken": " ", "MaxResults": 10 }),
            vec![pattern_finding(" "), int32_finding()],
        ),
        (
            "a blank page token alone",
            json!({ "NextToken": "  " }),
            vec![pattern_finding("  ")],
        ),
        (
            "a blank contact id beside a page size",
            json!({ "ContactId": " ", "MaxResults": 10 }),
            vec![pattern_finding(" "), int32_finding()],
        ),
        (
            // ContactId is declared ahead of NextToken, so its finding is stated first.
            "both identifiers blank beside a page size",
            json!({ "ContactId": " ", "NextToken": "\t", "MaxResults": 5 }),
            vec![pattern_finding(" "), pattern_finding("\t"), int32_finding()],
        ),
        (
            "a page size below the modelled minimum",
            json!({ "MaxResults": MAX_RESULTS_MINIMUM - 1 }),
            vec![
                format!(
                    "numeric instance is lower than the required minimum (minimum: \
                     {MAX_RESULTS_MINIMUM}, found: {})",
                    MAX_RESULTS_MINIMUM - 1
                ),
                int32_finding(),
            ],
        ),
        (
            "a page size above the modelled maximum",
            json!({ "MaxResults": MAX_RESULTS_MAXIMUM + 1 }),
            vec![
                format!(
                    "numeric instance is greater than the required maximum (maximum: \
                     {MAX_RESULTS_MAXIMUM}, found: {})",
                    MAX_RESULTS_MAXIMUM + 1
                ),
                int32_finding(),
            ],
        ),
        (
            // The violated page size keeps its format statement beside its own finding, so
            // a later member's finding follows both.
            "a page size below the minimum beside a blank page token",
            json!({ "MaxResults": MAX_RESULTS_MINIMUM - 1, "NextToken": " " }),
            vec![
                format!(
                    "numeric instance is lower than the required minimum (minimum: \
                     {MAX_RESULTS_MINIMUM}, found: {})",
                    MAX_RESULTS_MINIMUM - 1
                ),
                int32_finding(),
                pattern_finding(" "),
            ],
        ),
    ];

    for (case, extra, findings) in rows {
        let mut body = json!({ "InstanceId": instance_id, "ContactId": contact_id });
        for (member, value) in extra.as_object().expect("the row's members") {
            body[member.as_str()] = value.clone();
        }
        let refused = emulator.analysis(body).await;
        assert_eq!(
            (refused.status, refused.error_code.as_str()),
            (400, INVALID_REQUEST),
            "case {case:?}: expected 400 {INVALID_REQUEST}, got {} {} {}",
            refused.status,
            refused.error_code,
            refused.body
        );
        let expected = finding_message(&findings);
        assert_eq!(
            refused.message(),
            expected,
            "case {case:?}: expected {expected:?}, got {:?}",
            refused.message()
        );
    }

    // A page size the model allows breaks nothing on its own, so the request reaches the
    // lookup and is answered by it rather than by the constraint stage.
    for max_results in [MAX_RESULTS_MINIMUM, 50, MAX_RESULTS_MAXIMUM] {
        let answered = emulator
            .analysis(json!({
                "InstanceId": instance_id,
                "ContactId": contact_id,
                "MaxResults": max_results,
            }))
            .await;
        assert_eq!(
            (answered.status, answered.error_code.as_str()),
            (404, RESOURCE_NOT_FOUND),
            "case MaxResults={max_results}: expected the lookup's refusal, got {} {} {}",
            answered.status,
            answered.error_code,
            answered.body
        );
    }

    // Every sample name the instance ships with is distinct, so no name lookup over the
    // inventory is ambiguous.
    let found = flow_ids_by_name(&emulator, "the whole inventory", &instance_id, None, &[]).await;
    let ambiguous: BTreeSet<&String> = found
        .iter()
        .filter(|(_, ids)| ids.len() != 1)
        .map(|(name, _)| name)
        .collect();
    assert!(
        ambiguous.is_empty(),
        "case \"the whole inventory\": every sample name must resolve to one flow, got \
         {ambiguous:?}"
    );
}
