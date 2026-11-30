// SPDX-License-Identifier: CC0-1.0

//! The appliance lifecycle, end to end over the wire.
//!
//! Every case builds the production `MultiServiceRouter`, mounts this service on one shared
//! engine and dispatches real `restJson1` requests — the same path a socket-served SDK
//! request takes — so what is pinned is the HTTP behaviour, not a handler called directly.
//!
//! The rules under test, each asserted over a SET of inputs rather than one request:
//!
//! * `CreateAppliance` MINTS an appliance with an ARN of the modelled form and PERSISTS it,
//!   so `GetAppliance` and `ListAppliances` report that stored record — whatever the create
//!   carried;
//! * the operation is `@idempotent` with an `@idempotencyToken`, so a repeat under one
//!   `ClientToken` answers with the appliance the first call minted and mints no second
//!   one;
//! * an appliance is created `PENDING` in both management status and operation mode, and
//!   the CLOCK owes it `AVAILABLE` / `RUNNING`;
//! * `UpdateAppliance` changes only the members the request carries, and every later read
//!   observes the change;
//! * `DeleteAppliance` marks the stored appliance, which goes `DELETING` and then, once the
//!   clock owes it, `DELETED` with a `DeletedAt`; `Force` skips that wait and is admitted
//!   only from the two management statuses the model names;
//! * an `ApplianceArn` this emulator holds no appliance for is REFUSED (404
//!   `ResourceNotFoundException`), never answered with a hollow 200;
//! * a listing pages the stored appliances in creation order, honours `MaxResults`, omits
//!   `NextToken` on the last page, and refuses a token it did not issue;
//! * a create past the account's appliance quota is refused with the modelled 402 and
//!   stores nothing.
//!
//! Nothing here waits: the emulator's clock is STOPPED by the harness, and a case that has
//! to cross a transition's span advances it.

use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};
use service_com_amazonaws_backupexternal_backupexternal::ops::types::{
    APPLIANCE_ENVIRONMENT_TYPE_VALUES, APPLIANCE_MANAGEMENT_STATUS_VALUES,
    APPLIANCE_OPERATION_MODE_FOR_UPDATE_VALUES,
};
use service_com_amazonaws_backupexternal_backupexternal::state;
use service_com_amazonaws_backupexternal_backupexternal::{
    ComAmazonawsBackupexternalBackupexternalState as ApplianceStore, EmulatedService,
};
use smithy_server_runtime::MultiServiceRouter;

/// The Region the caller's SigV4 credential scope names. Deliberately not the Region a
/// request carrying no scope at all would fall back to, so a case cannot pass by accident.
const REGION: &str = "eu-west-2";

/// An IAM role ARN inside `RoleArn`'s modelled pattern
/// (`^arn:aws[a-z0-9-]{0,30}:iam::[0-9]{12}:role/[a-zA-Z0-9+=,.@_/-]+$`).
const ROLE_ARN: &str = "arn:aws:iam::123456789012:role/BackupExternalRole";
/// A second role ARN, for the cases that change one.
const OTHER_ROLE_ARN: &str = "arn:aws:iam::123456789012:role/BackupExternalOtherRole";

/// How many characters the identifier an `ApplianceArn` ends with is written in, as
/// `ApplianceArn`'s modelled pattern publishes it (`:appliance:[a-zA-Z0-9-]{36}$`).
const APPLIANCE_ID_CHARS: usize = 36;

/// A backup-external emulator and the one wire path into it.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // These cases exercise the modelled behaviour, not signature verification.
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        // Every case decides its own time: with the clock stopped, no transition falls due
        // until a case advances it, so a status asserted here cannot depend on how fast the
        // host ran the case before it.
        ::service_common::clock::stop(&*engine).expect("the in-memory engine holds a clock");
        Self { router, engine }
    }

    /// Move this emulator's clock on past a transition's span, which is how a case crosses
    /// one without waiting for it.
    fn settle(&self) {
        ::service_common::clock::advance(
            &*self.engine,
            state::TRANSITION_SPAN + Duration::from_secs(1),
        )
        .expect("the in-memory engine holds a clock");
    }

    async fn call(&self, method: &str, path: &str, body: Option<Value>) -> Answer {
        let payload = body
            .map(|value| serde_json::to_vec(&value).expect("a serializable request body"))
            .unwrap_or_default();
        let request = ::http::Request::builder()
            .method(method)
            .uri(format!(
                "https://backup-external.{REGION}.amazonaws.com{path}"
            ))
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 \
                     Credential=AKIDEXAMPLE/20260112/{REGION}/backup-external/aws4_request, \
                     SignedHeaders=host, Signature=deadbeef"
                ),
            )
            .header("content-type", "application/json")
            .body(::bytes::Bytes::from(payload))
            .expect("a well-formed request");

        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let error_type = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let raw = response.body().clone();
        let document = if raw.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&raw).unwrap_or_else(|error| {
                panic!(
                    "{method} {path} answered {status} with a body that is not JSON \
                     ({error}): {:?}",
                    String::from_utf8_lossy(&raw)
                )
            })
        };
        Answer {
            status,
            error_type,
            document,
        }
    }

    async fn create(&self, body: Value) -> Answer {
        self.call("POST", "/appliances/appliance", Some(body)).await
    }

    /// Create an appliance that must be accepted, answering its `ApplianceArn`.
    async fn create_ok(&self, case: &str, body: Value) -> String {
        let answer = self.create(body).await;
        answer.expect_status(case, 201);
        answer.text(case, "ApplianceArn")
    }

    /// Create an appliance named `name` from the smallest request the model admits.
    async fn create_named(&self, name: &str) -> String {
        self.create_ok(name, create_body(name, "EC2", 1, Value::Null, None))
            .await
    }

    async fn get(&self, appliance_arn: &str) -> Answer {
        self.call(
            "GET",
            &format!("/appliances/appliance/{}", encoded(appliance_arn)),
            None,
        )
        .await
    }

    async fn get_ok(&self, case: &str, appliance_arn: &str) -> Value {
        let answer = self.get(appliance_arn).await;
        answer.expect_status(case, 200);
        answer.document
    }

    async fn list(&self, query: &str) -> Answer {
        self.call("GET", &format!("/appliances/appliance{query}"), None)
            .await
    }

    async fn list_ok(&self, case: &str, query: &str) -> Value {
        let answer = self.list(query).await;
        answer.expect_status(case, 200);
        answer.document
    }

    async fn update(&self, appliance_arn: &str, body: Value) -> Answer {
        self.call(
            "PATCH",
            &format!("/appliances/appliance/{}", encoded(appliance_arn)),
            Some(body),
        )
        .await
    }

    async fn delete(&self, appliance_arn: &str, force: Option<bool>) -> Answer {
        let query = match force {
            Some(force) => format!("?force={force}"),
            None => String::new(),
        };
        self.call(
            "DELETE",
            &format!("/appliances/appliance/{}{query}", encoded(appliance_arn)),
            None,
        )
        .await
    }

    /// Put `appliance_arn` into `management_status` directly in the store, with nothing
    /// owed by the clock.
    ///
    /// No modelled operation of this service reaches `DISCONNECTED`, `DELETE_FAILED`,
    /// `SUSPENDED` or `UPDATING` — the nodes and agents that would are not implemented yet
    /// — and the rule `DeleteApplianceInput$Force` publishes is stated over EVERY
    /// management status, so a case that spans that rule arranges the status here.
    fn force_status(&self, appliance_arn: &str, management_status: &str) {
        let store = self.engine.state::<ApplianceStore>();
        let mut held = store.lock();
        let appliance = held
            .appliances
            .get_mut(appliance_arn)
            .unwrap_or_else(|| panic!("the store holds the appliance {appliance_arn}"));
        appliance.management_status = management_status.to_string();
        appliance.pending = None;
    }

    /// The ARNs of the appliances the store holds, in creation order.
    fn held_arns(&self) -> Vec<String> {
        self.engine.state::<ApplianceStore>().lock().order.clone()
    }
}

/// One answer from the wire: its status, the error shape `restJson1` names in
/// `x-amzn-errortype`, and its JSON document.
struct Answer {
    status: u16,
    error_type: String,
    document: Value,
}

impl Answer {
    fn expect_status(&self, case: &str, expected: u16) {
        assert_eq!(
            self.status, expected,
            "case {case:?}: expected HTTP {expected}, got {} ({})",
            self.status, self.document
        );
    }

    /// The error CLASS this answer names: the shape `x-amzn-errortype` carries — the header
    /// `restJson1` resolves an error shape from — falling back to the `__type` the error
    /// envelope carries in the document, with any namespace prefix dropped.
    fn error_code(&self) -> String {
        let raw = if self.error_type.is_empty() {
            self.document["__type"].as_str().unwrap_or_default()
        } else {
            self.error_type.as_str()
        };
        raw.rsplit(['#', '/', ':'])
            .next()
            .unwrap_or(raw)
            .to_string()
    }

    /// The error message this answer carries, under either casing the protocols render the
    /// member with.
    fn message(&self) -> String {
        for key in ["Message", "message"] {
            if let Some(text) = self.document[key].as_str() {
                return text.to_string();
            }
        }
        String::new()
    }

    fn text(&self, case: &str, member: &str) -> String {
        self.document[member]
            .as_str()
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: expected a {member} in the answer, got {}",
                    self.document
                )
            })
            .to_string()
    }
}

/// Percent-encode the one reserved character an `ApplianceArn` carries so the whole ARN
/// fits the single URI label `GetAppliance`, `UpdateAppliance` and `DeleteAppliance` bind
/// it to: `:` is a path delimiter (RFC 3986 section 2.2). Written out rather than pulled
/// from an escaping crate so this test target adds no dependency, as the sibling service
/// suites that bind an ARN to a URI label do.
fn encoded(appliance_arn: &str) -> String {
    appliance_arn.replace('%', "%25").replace(':', "%3A")
}

/// The smallest well-formed `CreateAppliance` body, plus whatever a case varies.
///
/// `NetworkConfiguration` carries the four members `ApplianceNetworkConfigurationForCreate`
/// makes `@required` (`SubnetGateway`, `SubnetMask`, `DnsServers`, `NtpServers`) unless the
/// case hands in one of its own.
fn create_body(
    name: &str,
    environment_type: &str,
    node_fault_tolerance: i64,
    network_configuration: Value,
    client_token: Option<&str>,
) -> Value {
    let mut body = json!({
        "ApplianceName": name,
        "EnvironmentType": environment_type,
        "ApplianceIamRoleArn": ROLE_ARN,
        "NodeFaultTolerance": node_fault_tolerance,
        "NetworkConfiguration": if network_configuration.is_null() {
            minimal_network_configuration()
        } else {
            network_configuration
        },
    });
    if let Some(token) = client_token {
        body["ClientToken"] = json!(token);
    }
    body
}

/// A `NetworkConfiguration` carrying only the members the model makes `@required`.
fn minimal_network_configuration() -> Value {
    json!({
        "SubnetGateway": "10.0.0.1",
        "SubnetMask": "255.255.255.0",
        "DnsServers": ["10.0.0.2"],
        "NtpServers": ["10.0.0.3"],
    })
}

/// An `ApplianceArn` of the modelled form that no create in these cases mints: a
/// pattern-valid ARN in `region` whose identifier is `id`.
fn unminted_arn(region: &str, account: &str, id: &str) -> String {
    format!("arn:aws:backup-external:{region}:{account}:appliance:{id}")
}

/// Identifiers of the modelled width (36 characters of `[a-zA-Z0-9-]`) that nothing mints.
const UNMINTED_IDS: [&str; 3] = [
    "00000000-0000-4000-8000-000000000000",
    "ffffffff-ffff-4fff-bfff-ffffffffffff",
    "AAAAAAAABBBBCCCCDDDDEEEEEEEEEEEE1234",
];

/// The `Appliances` entries a listing reported.
fn listed(document: &Value) -> Vec<Value> {
    document["Appliances"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The `ApplianceArn`s a listing reported, in the order it reported them.
fn listed_arns(document: &Value) -> Vec<String> {
    listed(document)
        .iter()
        .map(|member| {
            member["ApplianceArn"]
                .as_str()
                .unwrap_or_default()
                .to_string()
        })
        .collect()
}

#[tokio::test]
async fn the_appliance_lifecycle_is_served_from_the_persisted_appliance() {
    let emulator = Emulator::new();

    // CREATE — a fresh ARN of the modelled form, carrying this Region and the emulator's
    // account, and the activation information the appliance is brought up with.
    let answer = emulator
        .create(create_body(
            "demo-appliance",
            "EC2",
            1,
            Value::Null,
            Some("tok-1"),
        ))
        .await;
    answer.expect_status("create", 201);
    let arn = answer.text("create", "ApplianceArn");
    let id = arn
        .rsplit(':')
        .next()
        .expect("the ARN's last field is its identifier")
        .to_string();
    assert_eq!(
        arn,
        format!(
            "arn:aws:backup-external:{REGION}:{}:appliance:{id}",
            engine::EMULATOR_ACCOUNT_ID
        ),
        "create: unexpected ApplianceArn {arn}"
    );
    assert_eq!(
        id.chars().count(),
        APPLIANCE_ID_CHARS,
        "create: the ARN's identifier must be {APPLIANCE_ID_CHARS} characters, got {id:?}"
    );
    let activation_token = answer.text("create", "ActivationToken");
    assert!(
        !activation_token.is_empty(),
        "create: an ActivationToken must be minted, got {}",
        answer.document
    );
    let created_at = answer.document["CreatedAt"]
        .as_f64()
        .unwrap_or_else(|| panic!("create: a CreatedAt, got {}", answer.document));
    let expires_at = answer.document["ActivationTokenExpiresAt"]
        .as_f64()
        .unwrap_or_else(|| {
            panic!(
                "create: an ActivationTokenExpiresAt, got {}",
                answer.document
            )
        });
    assert!(
        expires_at > created_at,
        "create: the activation token must expire after the appliance was created, got \
         {expires_at} against {created_at}"
    );

    // GET — every member read back out of what the create persisted. Bringing an appliance
    // up is asynchronous, so the first read still reports the transient `PENDING` status
    // and the `PENDING` operation mode that status is reached in.
    let appliance = emulator.get_ok("get while pending", &arn).await;
    assert_eq!(appliance["ApplianceArn"], json!(arn), "get: {appliance}");
    assert_eq!(
        appliance["ApplianceName"],
        json!("demo-appliance"),
        "get: {appliance}"
    );
    assert_eq!(
        appliance["EnvironmentType"],
        json!("EC2"),
        "get: {appliance}"
    );
    assert_eq!(
        appliance["ApplianceIamRoleArn"],
        json!(ROLE_ARN),
        "get: {appliance}"
    );
    assert_eq!(
        appliance["NodeFaultTolerance"],
        json!(1),
        "get: {appliance}"
    );
    assert_eq!(
        appliance["NetworkConfiguration"]["SubnetGateway"],
        json!("10.0.0.1"),
        "get: {appliance}"
    );
    assert_eq!(
        appliance["NetworkConfiguration"]["SubnetMask"],
        json!("255.255.255.0"),
        "get: {appliance}"
    );
    assert_eq!(
        appliance["NetworkConfiguration"]["DnsServers"],
        json!(["10.0.0.2"]),
        "get: {appliance}"
    );
    assert_eq!(
        appliance["NetworkConfiguration"]["NtpServers"],
        json!(["10.0.0.3"]),
        "get: {appliance}"
    );
    assert_eq!(
        appliance["ApplianceManagementStatus"],
        json!(state::STATUS_PENDING),
        "get: an appliance that has not been brought up is PENDING, got {appliance}"
    );
    assert_eq!(
        appliance["ApplianceOperationMode"],
        json!(state::MODE_PENDING),
        "get: an appliance that has not been brought up is in the PENDING mode, got \
         {appliance}"
    );
    assert_eq!(
        appliance["HealthStatus"],
        json!(state::HEALTH_UNKNOWN),
        "get: an appliance that has not been brought up has reported no health, got \
         {appliance}"
    );
    assert_eq!(
        appliance["CreatedAt"].as_f64(),
        Some(created_at),
        "get: the creation time must be the one the create answered, got {appliance}"
    );
    assert!(
        appliance["DeletedAt"].is_null(),
        "get: an appliance that is not deleted carries no DeletedAt, got {appliance}"
    );
    assert!(
        appliance["ActivationToken"].is_null(),
        "get: GetAppliance models no ActivationToken member, got {appliance}"
    );

    // LIST — the appliance appears once, with the same name and the same status a read
    // reports.
    let page = emulator.list_ok("list while pending", "").await;
    assert_eq!(listed_arns(&page), vec![arn.clone()], "list: {page}");
    assert_eq!(
        listed(&page)[0]["ApplianceManagementStatus"],
        json!(state::STATUS_PENDING),
        "list: a listing reports the status a read reports, got {page}"
    );
    assert!(
        page["NextToken"].is_null(),
        "list: the final page carries no NextToken, got {page}"
    );

    // The clock owes PENDING -> AVAILABLE: once it is due, every reader reports it, and the
    // appliance has left the operation mode it was brought up in.
    emulator.settle();
    let appliance = emulator.get_ok("get after settling", &arn).await;
    assert_eq!(
        appliance["ApplianceManagementStatus"],
        json!(state::STATUS_AVAILABLE),
        "get after settling: {appliance}"
    );
    assert_eq!(
        appliance["ApplianceOperationMode"],
        json!(state::MODE_RUNNING),
        "get after settling: {appliance}"
    );
    assert_eq!(
        appliance["HealthStatus"],
        json!(state::HEALTH_HEALTHY),
        "get after settling: an appliance that is up reports its health, got {appliance}"
    );
    let page = emulator.list_ok("list after settling", "").await;
    assert_eq!(
        listed(&page)[0]["ApplianceManagementStatus"],
        json!(state::STATUS_AVAILABLE),
        "list after settling: {page}"
    );

    // UPDATE — the answer comes out of the mutated record, and the next read observes it.
    let answer = emulator
        .update(
            &arn,
            json!({ "ApplianceName": "demo-renamed", "ApplianceOperationMode": "PAUSED" }),
        )
        .await;
    answer.expect_status("update", 200);
    assert_eq!(
        answer.document["ApplianceArn"],
        json!(arn),
        "update: {}",
        answer.document
    );
    assert_eq!(
        answer.document["ApplianceName"],
        json!("demo-renamed"),
        "update: {}",
        answer.document
    );
    assert_eq!(
        answer.document["ApplianceOperationMode"],
        json!("PAUSED"),
        "update: {}",
        answer.document
    );
    let appliance = emulator.get_ok("get after update", &arn).await;
    assert_eq!(
        appliance["ApplianceName"],
        json!("demo-renamed"),
        "get after update: {appliance}"
    );
    assert_eq!(
        appliance["ApplianceOperationMode"],
        json!("PAUSED"),
        "get after update: {appliance}"
    );
    assert_eq!(
        appliance["ApplianceIamRoleArn"],
        json!(ROLE_ARN),
        "get after update: a member the update left out must not change, got {appliance}"
    );

    // DELETE — the appliance is marked, waits for the deletion to be confirmed, and then
    // the clock owes it DELETED with the instant it fell due.
    let answer = emulator.delete(&arn, None).await;
    answer.expect_status("delete", 200);
    assert_eq!(
        answer.document["ApplianceArn"],
        json!(arn),
        "delete: {}",
        answer.document
    );
    assert_eq!(
        answer.document["ApplianceManagementStatus"],
        json!(state::STATUS_DELETING),
        "delete: a deletion waits to be confirmed, got {}",
        answer.document
    );
    let appliance = emulator.get_ok("get while deleting", &arn).await;
    assert_eq!(
        appliance["ApplianceManagementStatus"],
        json!(state::STATUS_DELETING),
        "get while deleting: {appliance}"
    );
    assert!(
        appliance["DeletedAt"].is_null(),
        "get while deleting: an appliance that is not deleted yet carries no DeletedAt, got \
         {appliance}"
    );

    emulator.settle();
    let appliance = emulator.get_ok("get after deletion", &arn).await;
    assert_eq!(
        appliance["ApplianceManagementStatus"],
        json!(state::STATUS_DELETED),
        "get after deletion: {appliance}"
    );
    let deleted_at = appliance["DeletedAt"]
        .as_f64()
        .unwrap_or_else(|| panic!("get after deletion: a DeletedAt, got {appliance}"));
    assert!(
        deleted_at >= created_at,
        "get after deletion: the appliance cannot have been deleted before it was created, \
         got {deleted_at} against {created_at}"
    );
    let page = emulator.list_ok("list after deletion", "").await;
    assert_eq!(
        listed(&page)[0]["ApplianceManagementStatus"],
        json!(state::STATUS_DELETED),
        "list after deletion: a listing reports no deleted appliance as live, got {page}"
    );
    assert!(
        listed(&page)[0]["DeletedAt"].is_f64(),
        "list after deletion: a deleted appliance carries the instant it was deleted, got \
         {page}"
    );

    // An appliance that is gone can no longer be changed.
    let answer = emulator
        .update(&arn, json!({ "ApplianceName": "demo-again" }))
        .await;
    answer.expect_status("update after deletion", 409);
    assert_eq!(
        answer.error_code(),
        "ConflictException",
        "update after deletion: got {}",
        answer.document
    );
}

#[tokio::test]
async fn whatever_a_create_carries_is_read_back_out_of_the_stored_appliance() {
    let emulator = Emulator::new();

    /// The forms a `CreateAppliance` request varies along: the environment the appliance
    /// runs in (both values `ApplianceEnvironmentType` carries), the number of node
    /// failures it tolerates, the network configuration (the required members alone, and
    /// every optional member too, with several servers in each list) and the tags.
    struct Row {
        case: &'static str,
        environment_type: &'static str,
        node_fault_tolerance: i64,
        network_configuration: Value,
        tags: Value,
    }

    let rows = [
        Row {
            case: "an EC2 appliance tolerating no node failure, no tags",
            environment_type: "EC2",
            node_fault_tolerance: 0,
            network_configuration: minimal_network_configuration(),
            tags: Value::Null,
        },
        Row {
            case: "a VMWARE appliance with every optional network member and one tag",
            environment_type: "VMWARE",
            node_fault_tolerance: 1,
            network_configuration: json!({
                "SubnetGateway": "192.168.10.1",
                "SubnetMask": "255.255.0.0",
                "DnsServers": ["192.168.10.2", "192.168.10.3"],
                "NtpServers": ["192.168.10.4", "192.168.10.5", "192.168.10.6"],
                "DomainName": "corp.example.internal",
                "SearchDomains": ["corp.example.internal", "example.internal"],
            }),
            tags: json!({ "env": "dev" }),
        },
        Row {
            case: "an EC2 appliance tolerating five node failures, several tags",
            environment_type: "EC2",
            node_fault_tolerance: 5,
            network_configuration: json!({
                "SubnetGateway": "172.16.0.1",
                "SubnetMask": "255.255.255.128",
                "DnsServers": ["172.16.0.2"],
                "NtpServers": ["172.16.0.3"],
                "DomainName": "lab.example.internal",
            }),
            tags: json!({ "env": "prod", "team": "backup", "cost.center": "1234" }),
        },
    ];

    // Every value `ApplianceEnvironmentType` carries is covered by the table above, read
    // from the model's own vocabulary rather than written out here.
    for value in APPLIANCE_ENVIRONMENT_TYPE_VALUES {
        assert!(
            rows.iter().any(|row| row.environment_type == *value),
            "the table must span every EnvironmentType the model carries; {value} is missing"
        );
    }

    for (index, row) in rows.iter().enumerate() {
        let name = format!("appliance-{index}");
        let mut body = create_body(
            &name,
            row.environment_type,
            row.node_fault_tolerance,
            row.network_configuration.clone(),
            None,
        );
        if !row.tags.is_null() {
            body["Tags"] = row.tags.clone();
        }
        let arn = emulator.create_ok(row.case, body).await;

        let appliance = emulator.get_ok(row.case, &arn).await;
        assert_eq!(
            appliance["ApplianceName"],
            json!(name),
            "case {:?}: got {appliance}",
            row.case
        );
        assert_eq!(
            appliance["EnvironmentType"],
            json!(row.environment_type),
            "case {:?}: got {appliance}",
            row.case
        );
        assert_eq!(
            appliance["NodeFaultTolerance"],
            json!(row.node_fault_tolerance),
            "case {:?}: got {appliance}",
            row.case
        );
        for member in [
            "SubnetGateway",
            "SubnetMask",
            "DnsServers",
            "NtpServers",
            "DomainName",
            "SearchDomains",
        ] {
            let expected = row.network_configuration.get(member).cloned();
            match expected {
                Some(expected) => assert_eq!(
                    appliance["NetworkConfiguration"][member], expected,
                    "case {:?}: NetworkConfiguration.{member} must be read back, got \
                     {appliance}",
                    row.case
                ),
                None => assert!(
                    appliance["NetworkConfiguration"][member].is_null(),
                    "case {:?}: NetworkConfiguration.{member} was never set, got {appliance}",
                    row.case
                ),
            }
        }
        if row.tags.is_null() {
            assert!(
                appliance["Tags"]
                    .as_object()
                    .is_none_or(serde_json::Map::is_empty),
                "case {:?}: an appliance created with no Tags holds none, got {appliance}",
                row.case
            );
        } else {
            assert_eq!(
                appliance["Tags"], row.tags,
                "case {:?}: the tags a create carried must be read back, got {appliance}",
                row.case
            );
        }

        // A listing reports the same appliance from the same record.
        let page = emulator.list_ok(row.case, "").await;
        let member = listed(&page)
            .into_iter()
            .find(|member| member["ApplianceArn"] == json!(arn))
            .unwrap_or_else(|| panic!("case {:?}: the listing must hold {arn}, got {page}", row.case));
        assert_eq!(
            member["ApplianceName"],
            json!(name),
            "case {:?}: got {member}",
            row.case
        );
        assert_eq!(
            member["EnvironmentType"],
            json!(row.environment_type),
            "case {:?}: got {member}",
            row.case
        );
    }
}

#[tokio::test]
async fn one_client_token_mints_one_appliance() {
    let emulator = Emulator::new();

    // The forms a `ClientToken` takes: a plain token, one at `ClientToken`'s modelled
    // minimum length (1), one at its maximum (64), and one carrying the punctuation its
    // `^[!-~]+$` pattern admits.
    let tokens = [
        "tok-1",
        "t",
        &"z".repeat(64),
        "~token!/with:punctuation+and=signs~",
    ];

    for token in tokens {
        let case = format!("the token {token:?}");
        let body = create_body(
            &format!("appliance-for-{}", token.len()),
            "EC2",
            1,
            Value::Null,
            Some(token),
        );
        let first = emulator.create(body.clone()).await;
        first.expect_status(&case, 201);
        let held_before = emulator.held_arns().len();

        // The repeat answers with the appliance the first call minted — the same ARN, the
        // same creation time and the SAME activation token, because it is read back out of
        // the stored record rather than minted again.
        let second = emulator.create(body).await;
        second.expect_status(&case, 201);
        for member in [
            "ApplianceArn",
            "ActivationToken",
            "CreatedAt",
            "ActivationTokenExpiresAt",
        ] {
            assert_eq!(
                second.document[member], first.document[member],
                "case {case:?}: a repeat under one ClientToken must answer with the same \
                 {member}, got {} against {}",
                second.document, first.document
            );
        }
        assert_eq!(
            emulator.held_arns().len(),
            held_before,
            "case {case:?}: a repeat under one ClientToken must mint no second appliance"
        );
    }

    // Each token minted exactly one appliance, and two different tokens two different
    // appliances.
    assert_eq!(
        emulator.held_arns().len(),
        tokens.len(),
        "each distinct ClientToken mints its own appliance"
    );

    // A create carrying NO ClientToken is not a repeat of anything: two such calls with
    // identical members mint two appliances.
    let body = create_body("untokened", "EC2", 1, Value::Null, None);
    let first = emulator.create_ok("no client token, first", body.clone()).await;
    let second = emulator.create_ok("no client token, second", body).await;
    assert_ne!(
        first, second,
        "two creates carrying no ClientToken must mint two appliances"
    );
}

#[tokio::test]
async fn an_appliance_this_emulator_does_not_hold_is_refused() {
    let emulator = Emulator::new();
    // One appliance exists, so a refusal below is about the ARN that was named and not
    // about an empty store.
    let held = emulator.create_named("held-appliance").await;

    // ARNs of the modelled form that name no appliance of this Region: identifiers nothing
    // minted, another Region's appliance, and another account's.
    let mut absent: Vec<String> = UNMINTED_IDS
        .iter()
        .map(|id| unminted_arn(REGION, engine::EMULATOR_ACCOUNT_ID, id))
        .collect();
    absent.push(unminted_arn(
        "us-east-1",
        engine::EMULATOR_ACCOUNT_ID,
        UNMINTED_IDS[0],
    ));
    absent.push(unminted_arn(REGION, "123456789012", UNMINTED_IDS[1]));
    // The appliance this emulator DOES hold, re-addressed as another Region's: an appliance
    // belongs to the Region its ARN names, so this names nothing either.
    absent.push(held.replace(REGION, "ap-south-1"));

    for arn in &absent {
        for (operation, answer) in [
            ("GetAppliance", emulator.get(arn).await),
            (
                "UpdateAppliance",
                emulator.update(arn, json!({ "ApplianceName": "renamed" })).await,
            ),
            ("DeleteAppliance", emulator.delete(arn, None).await),
        ] {
            let case = format!("{operation} on {arn}");
            answer.expect_status(&case, 404);
            assert_eq!(
                answer.error_code(),
                "ResourceNotFoundException",
                "case {case:?}: got {}",
                answer.document
            );
            assert!(
                answer.message().contains(arn),
                "case {case:?}: the report must name the resource that was not found, got \
                 {:?}",
                answer.message()
            );
            assert!(
                answer.document.get("ApplianceName").is_none(),
                "case {case:?}: a refusal must answer no appliance, got {}",
                answer.document
            );
        }
    }

    // None of those refusals touched the appliance this emulator holds.
    assert_eq!(
        emulator.held_arns(),
        vec![held.clone()],
        "a refused request must change nothing"
    );
    let appliance = emulator.get_ok("the held appliance", &held).await;
    assert_eq!(
        appliance["ApplianceName"],
        json!("held-appliance"),
        "the held appliance is unchanged: {appliance}"
    );
}

#[tokio::test]
async fn a_listing_pages_the_stored_appliances_in_creation_order() {
    let emulator = Emulator::new();
    let mut created = Vec::new();
    for index in 0..5 {
        created.push(emulator.create_named(&format!("appliance-{index}")).await);
    }

    // The page widths a caller asks for, spanning `MaxResults`' modelled range: its
    // minimum, widths that divide the store and widths that do not, the whole store, and
    // more than the store holds. A listing that names none is the last row.
    for max_results in [Some(1), Some(2), Some(3), Some(5), Some(100), None] {
        let case = format!("maxResults {max_results:?}");
        let mut walked = Vec::new();
        let mut query = match max_results {
            Some(size) => format!("?maxResults={size}"),
            None => String::new(),
        };
        let mut pages = 0;
        loop {
            let page = emulator.list_ok(&case, &query).await;
            let arns = listed_arns(&page);
            if let Some(size) = max_results {
                assert!(
                    arns.len() <= usize::try_from(size).unwrap_or(usize::MAX),
                    "case {case:?}: a page must hold at most the width asked for, got {page}"
                );
            }
            walked.extend(arns);
            pages += 1;
            assert!(
                pages <= created.len() + 1,
                "case {case:?}: the listing must end, walked {pages} pages"
            );
            match page["NextToken"].as_str() {
                Some(token) => {
                    assert!(
                        !walked.is_empty(),
                        "case {case:?}: a page that reported nothing cannot be continued, \
                         got {page}"
                    );
                    query = match max_results {
                        Some(size) => format!("?maxResults={size}&nextToken={token}"),
                        None => format!("?nextToken={token}"),
                    };
                }
                None => break,
            }
        }
        assert_eq!(
            walked, created,
            "case {case:?}: the pages together must report every stored appliance once, in \
             creation order"
        );
    }

    // A `NextToken` this listing did not issue names no page, and is refused rather than
    // served as a restart from the beginning.
    let issued = emulator
        .list_ok("one appliance per page", "?maxResults=1")
        .await["NextToken"]
        .as_str()
        .expect("a page narrower than the store carries a NextToken")
        .to_string();
    let forged = [
        ("a token of the caller's own", "notatoken".to_string()),
        ("an empty-ish token", "0".to_string()),
        (
            "an issued token with one character changed",
            format!(
                "{}{}",
                &issued[..issued.len() - 1],
                if issued.ends_with('0') { '1' } else { '0' }
            ),
        ),
        ("an issued token truncated", issued[..issued.len() - 2].to_string()),
    ];
    for (case, token) in forged {
        let answer = emulator.list(&format!("?nextToken={token}")).await;
        answer.expect_status(case, 400);
        assert_eq!(
            answer.error_code(),
            "ValidationException",
            "case {case:?}: got {}",
            answer.document
        );
        assert!(
            answer.message().contains("nextToken"),
            "case {case:?}: the report must name the member at fault, got {:?}",
            answer.message()
        );
    }

    // The token this listing DID issue still names its page.
    let page = emulator
        .list_ok("the issued token", &format!("?maxResults=1&nextToken={issued}"))
        .await;
    assert_eq!(
        listed_arns(&page),
        vec![created[1].clone()],
        "the issued token must resume where its page ended, got {page}"
    );
}

#[tokio::test]
async fn force_deletion_is_admitted_only_from_the_statuses_the_model_names() {
    // `DeleteApplianceInput$Force`: "You can force deletion only when the appliance
    // management status is `DISCONNECTED` or `DELETE_FAILED`." The rule is stated over
    // every value `ApplianceManagementStatus` carries, so the table is that whole
    // vocabulary, read from the model rather than written out here.
    for status in APPLIANCE_MANAGEMENT_STATUS_VALUES {
        let emulator = Emulator::new();
        let arn = emulator.create_named("appliance-to-force").await;
        emulator.force_status(&arn, status);

        let answer = emulator.delete(&arn, Some(true)).await;
        let case = format!("force deleting an appliance whose status is {status}");

        if state::FORCE_DELETABLE_STATUSES.contains(status) {
            // Forced deletion does not wait for the appliance to confirm it: the appliance
            // is DELETED as of this call, with nothing owed by the clock.
            answer.expect_status(&case, 200);
            assert_eq!(
                answer.document["ApplianceManagementStatus"],
                json!(state::STATUS_DELETED),
                "case {case:?}: got {}",
                answer.document
            );
            let appliance = emulator.get_ok(&case, &arn).await;
            assert_eq!(
                appliance["ApplianceManagementStatus"],
                json!(state::STATUS_DELETED),
                "case {case:?}: got {appliance}"
            );
            assert!(
                appliance["DeletedAt"].is_f64(),
                "case {case:?}: a deleted appliance carries the instant it was deleted, got \
                 {appliance}"
            );
        } else if *status == state::STATUS_DELETING || *status == state::STATUS_DELETED {
            // The operation is `@idempotent`: an appliance whose deletion was already
            // asked for is answered with the status it stands in.
            answer.expect_status(&case, 200);
            assert_eq!(
                answer.document["ApplianceManagementStatus"],
                json!(status),
                "case {case:?}: got {}",
                answer.document
            );
        } else {
            answer.expect_status(&case, 409);
            assert_eq!(
                answer.error_code(),
                "ConflictException",
                "case {case:?}: got {}",
                answer.document
            );
            assert!(
                answer.message().contains(status),
                "case {case:?}: the report must name the status the appliance stands in, \
                 got {:?}",
                answer.message()
            );
            // Nothing about the appliance changed.
            let appliance = emulator.get_ok(&case, &arn).await;
            assert_eq!(
                appliance["ApplianceManagementStatus"],
                json!(status),
                "case {case:?}: a refused force must leave the appliance alone, got \
                 {appliance}"
            );
            assert!(
                appliance["DeletedAt"].is_null(),
                "case {case:?}: a refused force must delete nothing, got {appliance}"
            );

            // The same appliance deleted WITHOUT force is accepted and waits to be
            // confirmed, which is the rule's other side.
            let answer = emulator.delete(&arn, Some(false)).await;
            answer.expect_status(&case, 200);
            assert_eq!(
                answer.document["ApplianceManagementStatus"],
                json!(state::STATUS_DELETING),
                "case {case:?}: an unforced deletion waits to be confirmed, got {}",
                answer.document
            );
        }
    }
}

#[tokio::test]
async fn an_update_changes_only_the_members_the_request_carries() {
    let emulator = Emulator::new();

    // The members an `UpdateAppliance` request may carry, one row per member plus a row
    // carrying several at once and a row carrying none: an absent member asks for no
    // change, so every row asserts both what moved and what did not.
    let rows: Vec<(&str, Value)> = vec![
        ("nothing at all", json!({})),
        ("the name alone", json!({ "ApplianceName": "renamed" })),
        (
            "the role alone",
            json!({ "ApplianceIamRoleArn": OTHER_ROLE_ARN }),
        ),
        ("the fault tolerance alone", json!({ "NodeFaultTolerance": 3 })),
        (
            "one network member alone",
            json!({ "NetworkConfiguration": { "DomainName": "updated.example.internal" } }),
        ),
        (
            "every network member",
            json!({ "NetworkConfiguration": {
                "DomainName": "all.example.internal",
                "SearchDomains": ["all.example.internal"],
                "DnsServers": ["10.1.0.2", "10.1.0.3"],
                "NtpServers": ["10.1.0.4"],
            }}),
        ),
        ("the operation mode alone", json!({ "ApplianceOperationMode": "PAUSED" })),
        (
            "the name and the mode together",
            json!({ "ApplianceName": "renamed-again", "ApplianceOperationMode": "RUNNING" }),
        ),
    ];

    for (index, (case, request)) in rows.iter().enumerate() {
        let name = format!("appliance-{index}");
        let arn = emulator
            .create_ok(
                case,
                create_body(
                    &name,
                    "VMWARE",
                    1,
                    json!({
                        "SubnetGateway": "10.0.0.1",
                        "SubnetMask": "255.255.255.0",
                        "DnsServers": ["10.0.0.2"],
                        "NtpServers": ["10.0.0.3"],
                        "DomainName": "before.example.internal",
                        "SearchDomains": ["before.example.internal"],
                    }),
                    None,
                ),
            )
            .await;
        // Brought up, so the mode a row does not change is RUNNING rather than PENDING.
        emulator.settle();

        let before = emulator.get_ok(case, &arn).await;
        let answer = emulator.update(&arn, request.clone()).await;
        answer.expect_status(case, 200);
        let after = emulator.get_ok(case, &arn).await;

        // What the update answered is what the record now holds.
        assert_eq!(
            answer.document["ApplianceArn"],
            json!(arn),
            "case {case:?}: got {}",
            answer.document
        );
        assert_eq!(
            answer.document["ApplianceName"], after["ApplianceName"],
            "case {case:?}: the answer must be read back out of the record, got {} against \
             {after}",
            answer.document
        );
        assert_eq!(
            answer.document["ApplianceOperationMode"], after["ApplianceOperationMode"],
            "case {case:?}: the answer must be read back out of the record, got {} against \
             {after}",
            answer.document
        );

        // Each top-level member either moved to what the request asked for, or stayed.
        for member in [
            "ApplianceName",
            "ApplianceIamRoleArn",
            "NodeFaultTolerance",
            "ApplianceOperationMode",
        ] {
            let expected = request.get(member).cloned().unwrap_or(before[member].clone());
            assert_eq!(
                after[member], expected,
                "case {case:?}: {member} must be {expected}, got {after}"
            );
        }
        for member in ["DomainName", "SearchDomains", "DnsServers", "NtpServers"] {
            let expected = request
                .get("NetworkConfiguration")
                .and_then(|configuration| configuration.get(member))
                .cloned()
                .unwrap_or(before["NetworkConfiguration"][member].clone());
            assert_eq!(
                after["NetworkConfiguration"][member], expected,
                "case {case:?}: NetworkConfiguration.{member} must be {expected}, got {after}"
            );
        }
        // Members no update can change stay where the create put them.
        for member in ["EnvironmentType", "CreatedAt"] {
            assert_eq!(
                after[member], before[member],
                "case {case:?}: {member} is not an update's to change, got {after}"
            );
        }
    }

    // Every mode `ApplianceOperationModeForUpdate` carries is covered by the table above,
    // read from the model's own vocabulary.
    for mode in APPLIANCE_OPERATION_MODE_FOR_UPDATE_VALUES {
        assert!(
            rows.iter().any(|(_, request)| request
                .get("ApplianceOperationMode")
                .and_then(Value::as_str)
                == Some(*mode)),
            "the table must span every ApplianceOperationModeForUpdate the model carries; \
             {mode} is missing"
        );
    }
}

#[tokio::test]
async fn the_appliance_quota_bounds_what_this_emulator_holds() {
    let emulator = Emulator::new();
    for index in 0..state::MAX_LIVE_APPLIANCES {
        emulator.create_named(&format!("appliance-{index}")).await;
    }
    let held = emulator.held_arns();
    assert_eq!(
        held.len(),
        state::MAX_LIVE_APPLIANCES,
        "the account's whole quota must be usable"
    );

    // One past the ceiling is refused with the modelled quota error, and nothing is stored.
    let answer = emulator
        .create(create_body("one-too-many", "EC2", 1, Value::Null, None))
        .await;
    answer.expect_status("one appliance past the quota", 402);
    assert_eq!(
        answer.error_code(),
        "ServiceQuotaExceededException",
        "one appliance past the quota: got {}",
        answer.document
    );
    assert!(
        answer
            .message()
            .contains(&state::MAX_LIVE_APPLIANCES.to_string()),
        "one appliance past the quota: the report must name the ceiling that was reached, \
         got {:?}",
        answer.message()
    );
    assert_eq!(
        answer.document["ResourceType"],
        json!("ACCOUNT"),
        "one appliance past the quota: the quota is counted per account, got {}",
        answer.document
    );
    assert_eq!(
        emulator.held_arns(),
        held,
        "a refused create must store nothing"
    );

    // A deleted appliance holds no capacity, so once its deletion completes the account has
    // room again.
    let answer = emulator.delete(&held[0], None).await;
    answer.expect_status("deleting one appliance", 200);
    let answer = emulator
        .create(create_body("while-deleting", "EC2", 1, Value::Null, None))
        .await;
    answer.expect_status("a create while the deletion is still owed", 402);
    emulator.settle();
    let answer = emulator
        .create(create_body("after-deleting", "EC2", 1, Value::Null, None))
        .await;
    answer.expect_status("a create once the deletion completed", 201);
}
