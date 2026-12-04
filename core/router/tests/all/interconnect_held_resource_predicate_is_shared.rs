// SPDX-License-Identifier: CC0-1.0

//! ONE predicate decides which stored Interconnect connections are resources the account
//! still HOLDS.
//!
//! The rule under test: **a stored connection record counts as a resource of the account
//! until it reaches the terminal state a completed delete settles into; from that state on
//! it is no longer a resource, while the record itself stays readable by its identifier —
//! so every site that asks "is this still a resource of the account?" gets one answer.**
//! The model documents the two ends of that span on `ConnectionState`
//! (`smithy_query(query="shape",shape="ConnectionState")`): "`deleted`: The connection has
//! been deleted", against the states of a connection that exists ("`requested`",
//! "`pending`", "`available`"). The owning crate's `state` module owns that predicate,
//! together with the single spelling of the terminal state.
//!
//! Two sites ask it, and this suite drives the rule through an operation of each:
//!
//! * `CreateConnection`, whose per-account connection quota counts the connections the
//!   account holds — so a record in the terminal state consumes no place, and deleting a
//!   connection frees one as soon as the delete has settled;
//! * the ARN-addressed tag WRITERS, `TagResource` and `UntagResource`, which write only
//!   onto a record that is still a resource of the account — so one in the terminal state
//!   takes no write and is refused as an ARN naming no resource, with that refusal
//!   leaving the record's tag set exactly as it was.
//!
//! Because both ask the same question, "consumes a quota place" and "takes a tag write"
//! are the same answer for any record, and each row below checks them against a third,
//! independent account of what the store holds: the listing, which reports every record —
//! including a terminal one, because a READER reports what the record holds rather than
//! whether the resource is still there.
//!
//! The rows differ along what the rule generalises over: the state the record is in (one
//! the create has just minted and the clock still owes a transition, one the clock has
//! carried to the end of that progression, and the terminal one a settled delete leaves),
//! the writer that makes the tag write (adding a key, removing a held one), and the
//! Environment and bandwidth the record sits on. A non-terminal row asserts nothing about
//! WHICH live state its record is in — the predicate asks only whether it is the terminal
//! one — so no case is decided by how far the clock happened to have carried a record.
//!
//! Nothing here is timed: a row that needs a state the service OWES looks again until the
//! record reports it ([`wait_for_state`]), under a deadline generous enough that only a
//! service that never reaches the state can exhaust it, so a loaded host makes this suite
//! slower and never makes it wrong.
//!
//! This suite lives here, beside the other suites of the assembled emulator, because the
//! owning crate roots its integration tests at a hand-declared `tests/all.rs`, which a fix
//! may not edit; the router's `tests/all/` picks a new suite up with nothing to declare.
//! Every call goes through a router with Interconnect mounted beside the service that owns
//! the account's Direct Connect gateways on one engine, exactly as the production router
//! mounts them, so each assertion exercises the real wire path.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_interconnect_interconnect::state::{
    arn_resource_absent_message, connection_quota_exceeded_message, DELETED_CONNECTION_STATE,
    MAX_CONNECTIONS,
};

/// The signing name the Interconnect model gives the service, which is the credential
/// scope the router picks the claiming service by.
const SIGNING_NAME: &str = "interconnect";

/// The signing name and `awsJson1_1` target prefix of the service that owns the account's
/// Direct Connect gateways, one of which is what an attach point IS.
const DIRECT_CONNECT_SIGNING_NAME: &str = "directconnect";
const DIRECT_CONNECT_TARGET_PREFIX: &str = "OvertureService";

/// The Region every call here is signed for. One Region on purpose: the quota is the
/// ACCOUNT's, and the listing this suite counts the store by reports the records of the
/// Region it is called in, so both accounts of the store are taken of the same records.
const REGION: &str = "us-east-1";

/// The `DirectConnectGatewayState` that service documents as ready for use, which is the
/// only state a gateway is an attach point in.
const GATEWAY_READY_STATE: &str = "available";

/// The name of the gateway every row attaches its connection to.
const GATEWAY_NAME: &str = "ic-held-resource-predicate";

/// The `Environment$state` that says an Environment carries no connections, so no row is
/// built on one.
const UNAVAILABLE_ENVIRONMENT_STATE: &str = "unavailable";

/// "available: The connection has been fully provisioned between AWS and the Partner" —
/// the end of the progression the clock carries a new connection along, which owes nothing
/// further.
const PROVISIONED_STATE: &str = "available";

/// An email address of the shape an Environment declaring the `email`
/// `RemoteAccountIdentifierType` asks a create for.
const PARTNER_EMAIL: &str = "interconnect-held@example.test";

/// The description every connection here is created with (`ConnectionDescription` is
/// `^[-a-zA-Z0-9_ ]+$`).
const DESCRIPTION: &str = "held resource predicate";

/// The tag every subject is created holding, which the removing writer takes off it.
const HELD_KEY: &str = "held-by";
const HELD_VALUE: &str = "the-suite";

/// The tag the adding writer puts on, which no subject holds already.
const FRESH_KEY: &str = "written-by";
const FRESH_VALUE: &str = "the-writer";

/// The largest page a listing can be asked for (`MaxResults` is `@range(min: 1,
/// max: 100)`), so counting the store takes as few calls as the model allows.
const PAGE_SIZE: usize = 100;

/// How long a wait for a state this service OWES runs before the case fails. Generous on
/// purpose: every span here is a stored due instant that nothing sleeps for, so what a row
/// waits for is the STATE and a loaded host must not be what decides a case.
const LOOK_BUDGET: Duration = Duration::from_secs(60);

/// How often such a wait looks again.
const LOOK_INTERVAL: Duration = Duration::from_millis(5);

/// The state a row's record is in when both sites are asked about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Record {
    /// The record the create has just minted, which the clock still owes the rest of the
    /// provisioning progression.
    JustCreated,
    /// The record once the clock has carried it to the end of that progression.
    Provisioned,
    /// The record a settled `DeleteConnection` leaves: the terminal state.
    Deleted,
}

impl Record {
    /// Whether this is the terminal state — the one that makes the record no longer a
    /// resource of the account.
    fn terminal(self) -> bool {
        self == Record::Deleted
    }
}

/// The ARN-addressed tag writer a row makes its write with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Writer {
    /// `TagResource`, adding a key the record does not hold.
    Add,
    /// `UntagResource`, removing the key the record was created holding.
    Remove,
}

impl Writer {
    fn operation(self) -> &'static str {
        match self {
            Writer::Add => "TagResource",
            Writer::Remove => "UntagResource",
        }
    }

    /// The request that makes this write on `arn`.
    fn request(self, arn: &str) -> Value {
        match self {
            Writer::Add => json!({ "arn": arn, "tags": { FRESH_KEY: FRESH_VALUE } }),
            Writer::Remove => json!({ "arn": arn, "tagKeys": [HELD_KEY] }),
        }
    }
}

/// One row: the state the record is in, and the writer that asks the second site about it.
#[derive(Debug, Clone)]
struct Row {
    record: Record,
    writer: Writer,
    environment: Value,
    bandwidth: String,
}

impl Row {
    fn environment_id(&self) -> String {
        text(&self.environment, "environmentId")
    }

    fn label(&self) -> String {
        format!(
            "{:?} record / {} on {} at {}",
            self.record,
            self.writer.operation(),
            self.environment_id(),
            self.bandwidth
        )
    }
}

/// Every state under test, against every writer, on the live catalog of the Region: the
/// cross product, so neither site is asked about a state the other is not.
const RECORDS: [Record; 3] = [Record::JustCreated, Record::Provisioned, Record::Deleted];
const WRITERS: [Writer; 2] = [Writer::Add, Writer::Remove];

/// A router with Interconnect and the service owning the account's Direct Connect gateways
/// mounted over ONE engine, as the assembled emulator mounts them.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    // The Authorization header below still carries the credential scope the router routes
    // by; the signature itself is not what this suite is about.
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_interconnect_interconnect::EmulatedService::new(Arc::clone(&engine)),
    );
    router.register_service(
        service_com_amazonaws_directconnect_overtureservice::EmulatedService::new(engine),
    );
    router
}

/// `POST /` for one operation of `signing_name`, signed for [`REGION`].
async fn post(
    router: &MultiServiceRouter,
    signing_name: &str,
    target: &str,
    json_version: &str,
    body: Value,
) -> (u16, Value) {
    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host;x-amz-date;x-amz-target, Signature=not-verified"
    );
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{signing_name}.localhost"))
        .header(
            "content-type",
            format!("application/x-amz-json-{json_version}"),
        )
        .header("x-amz-target", target)
        .header("authorization", authorization)
        .body(bytes::Bytes::from(
            serde_json::to_vec(&body).expect("the request body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let decoded = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, decoded)
}

/// One Interconnect operation (`awsJson1_0`), as a `(status, body)` pair.
async fn ic(router: &MultiServiceRouter, operation: &str, body: Value) -> (u16, Value) {
    post(
        router,
        SIGNING_NAME,
        &format!("Interconnect.{operation}"),
        "1.0",
        body,
    )
    .await
}

/// One Interconnect operation, required to succeed.
async fn ic_ok(router: &MultiServiceRouter, operation: &str, body: Value) -> Value {
    let (status, decoded) = ic(router, operation, body).await;
    assert_eq!(
        status, 200,
        "case {operation:?}: expected HTTP 200, got {status} with {decoded:?}"
    );
    decoded
}

/// One Direct Connect operation (`awsJson1_1`), required to succeed.
async fn dx_ok(router: &MultiServiceRouter, operation: &str, body: Value) -> Value {
    let (status, decoded) = post(
        router,
        DIRECT_CONNECT_SIGNING_NAME,
        &format!("{DIRECT_CONNECT_TARGET_PREFIX}.{operation}"),
        "1.1",
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {operation:?}: expected HTTP 200, got {status} with {decoded:?}"
    );
    decoded
}

/// A string member, or `""` when absent — so a missing member fails an assertion rather
/// than panicking the suite.
fn text(value: &Value, member: &str) -> String {
    value[member].as_str().unwrap_or_default().to_string()
}

/// The wire error code of an error body.
fn code(body: &Value) -> String {
    text(body, "__type")
}

/// The `message` an error body carries, under either casing the envelope may use.
fn message(body: &Value) -> String {
    body["message"]
        .as_str()
        .or_else(|| body["Message"].as_str())
        .unwrap_or_default()
        .to_string()
}

/// Create one Direct Connect gateway and look until that service reports it ready for use,
/// answering its server-minted id.
async fn ready_gateway(router: &MultiServiceRouter) -> String {
    let created = dx_ok(
        router,
        "CreateDirectConnectGateway",
        json!({ "directConnectGatewayName": GATEWAY_NAME }),
    )
    .await;
    let id = text(
        &created["directConnectGateway"],
        "directConnectGatewayId",
    );
    let started = Instant::now();
    loop {
        let described = dx_ok(
            router,
            "DescribeDirectConnectGateways",
            json!({ "directConnectGatewayId": id }),
        )
        .await;
        let state = described["directConnectGateways"]
            .as_array()
            .and_then(|gateways| gateways.first().cloned())
            .map(|gateway| text(&gateway, "directConnectGatewayState"))
            .unwrap_or_default();
        if state == GATEWAY_READY_STATE {
            return id;
        }
        assert!(
            started.elapsed() < LOOK_BUDGET,
            "setup {id:?}: expected the gateway to be ready for use within {LOOK_BUDGET:?}, it is \
             still {state:?}"
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// `Environment$bandwidths.available` ("the list of currently available bandwidths") for
/// one listed Environment.
fn available_bandwidths(environment: &Value) -> Vec<String> {
    environment["bandwidths"]["available"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .iter()
        .map(|bandwidth| bandwidth.as_str().unwrap_or_default().to_string())
        .collect()
}

/// The identifying information an Environment that declares a `remoteIdentifierType` asks a
/// create for, or nothing at all for one that declares none.
fn remote_account_for(environment: &Value) -> Option<Value> {
    match environment["remoteIdentifierType"].as_str()? {
        "account" => Some(json!({ "identifier": engine::EMULATOR_ACCOUNT_ID })),
        "email" => Some(json!({ "identifier": PARTNER_EMAIL })),
        _ => None,
    }
}

/// The `(Environment, bandwidth)` pairs a connection can be created on in [`REGION`], taken
/// from the live catalog rather than from a copy of it, so the rows differ in where the
/// record sits as well as in what they ask about it.
async fn placements(router: &MultiServiceRouter) -> Vec<(Value, String)> {
    let listed = ic_ok(router, "ListEnvironments", json!({})).await;
    let mut out = Vec::new();
    for environment in listed["environments"]
        .as_array()
        .cloned()
        .unwrap_or_default()
    {
        if text(&environment, "state") == UNAVAILABLE_ENVIRONMENT_STATE {
            continue;
        }
        for bandwidth in available_bandwidths(&environment) {
            out.push((environment.clone(), bandwidth));
        }
    }
    assert!(
        !out.is_empty(),
        "setup: expected {REGION:?} to publish an Environment a connection can be created on"
    );
    out
}

/// The table: every state under test against every writer, each row on a placement of its
/// own from the live catalog.
async fn rows(router: &MultiServiceRouter) -> Vec<Row> {
    let placements = placements(router).await;
    let mut rows = Vec::new();
    for record in RECORDS {
        for writer in WRITERS {
            let (environment, bandwidth) = placements[rows.len() % placements.len()].clone();
            rows.push(Row {
                record,
                writer,
                environment,
                bandwidth,
            });
        }
    }
    rows
}

/// ONE `CreateConnection` body: the placement, an attach point that is a gateway of the
/// account, and the `tags` member when the caller wants the record to hold one.
fn create_request(row: &Row, gateway: &str, held_tag: bool) -> Value {
    let mut request = Map::new();
    request.insert("environmentId".to_string(), json!(row.environment_id()));
    request.insert("bandwidth".to_string(), json!(row.bandwidth));
    request.insert(
        "attachPoint".to_string(),
        json!({ "directConnectGateway": gateway }),
    );
    request.insert("description".to_string(), json!(DESCRIPTION));
    if let Some(remote_account) = remote_account_for(&row.environment) {
        request.insert("remoteAccount".to_string(), remote_account);
    }
    if held_tag {
        request.insert("tags".to_string(), json!({ HELD_KEY: HELD_VALUE }));
    }
    Value::Object(request)
}

/// `GetConnection`, as a `(status, body)` pair so an unreadable record is readable here.
async fn get_connection(router: &MultiServiceRouter, identifier: &str) -> (u16, Value) {
    ic(router, "GetConnection", json!({ "identifier": identifier })).await
}

/// The stored `Connection` for `identifier`, which every state of a stored record answers.
async fn read_back(router: &MultiServiceRouter, case: &str, identifier: &str) -> Value {
    let (status, body) = get_connection(router, identifier).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected the record to stay readable by its identifier, got {status} with \
         {body:?}"
    );
    body["connection"].clone()
}

/// Look until the record reports `wanted`, answering the `Connection` it reported it as.
///
/// The suite's poll-until: it looks AGAIN until the condition holds, or until a deadline
/// generous enough that only a service that never reaches the state can exhaust it. Nothing
/// is slept out and no span is assumed to have passed.
async fn wait_for_state(
    router: &MultiServiceRouter,
    case: &str,
    identifier: &str,
    wanted: &str,
) -> Value {
    let started = Instant::now();
    loop {
        let connection = read_back(router, case, identifier).await;
        let state = text(&connection, "state");
        if state == wanted {
            return connection;
        }
        assert!(
            started.elapsed() < LOOK_BUDGET,
            "case {case:?}: expected the record to reach {wanted:?} within {LOOK_BUDGET:?}, it is \
             still {state:?}"
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// `DeleteConnection` and then look until the record has settled into the terminal state.
async fn delete_and_settle(router: &MultiServiceRouter, case: &str, identifier: &str) {
    ic_ok(
        router,
        "DeleteConnection",
        json!({ "identifier": identifier }),
    )
    .await;
    wait_for_state(router, case, identifier, DELETED_CONNECTION_STATE).await;
}

/// What the store holds, counted from the LISTING rather than from either site under test:
/// `(resources, records)` — the records that are still resources of the account, and every
/// record the store holds, terminal ones included.
async fn counts(router: &MultiServiceRouter) -> (usize, usize) {
    let mut resources = 0;
    let mut records = 0;
    let mut token: Option<String> = None;
    loop {
        let mut request = Map::new();
        request.insert("maxResults".to_string(), json!(PAGE_SIZE));
        if let Some(token) = &token {
            request.insert("nextToken".to_string(), json!(token));
        }
        let listed = ic_ok(router, "ListConnections", Value::Object(request)).await;
        for summary in listed["connections"]
            .as_array()
            .cloned()
            .unwrap_or_default()
        {
            records += 1;
            if text(&summary, "state") != DELETED_CONNECTION_STATE {
                resources += 1;
            }
        }
        token = listed["nextToken"].as_str().map(str::to_string);
        if token.is_none() {
            return (resources, records);
        }
    }
}

/// The tag set `ListTagsForResource` reports for `arn` — a REPORTING operation, which
/// answers from the record the store holds whatever state it is in.
async fn listed_tags(router: &MultiServiceRouter, case: &str, arn: &str) -> Value {
    let (status, body) = ic(router, "ListTagsForResource", json!({ "arn": arn })).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from ListTagsForResource, got {status} with {body:?}"
    );
    body["tags"].clone()
}

/// Whether the reported tag set carries `key` with `value`.
fn holds(tags: &Value, key: &str, value: &str) -> bool {
    tags[key].as_str() == Some(value)
}

/// RULE: ONE predicate says whether a stored connection is still a resource of the account
/// — every state but the terminal one a settled delete leaves is, and that one is not — and
/// both the account's connection quota and the ARN-addressed tag writers ask exactly that
/// question, so a record consumes a quota place precisely while it takes a tag write, and
/// the listing and the identifier-addressed read report the record either way.
#[tokio::test]
async fn the_quota_and_the_tag_writers_ask_one_question_of_a_stored_record() {
    let router = emulator();
    let gateway = ready_gateway(&router).await;
    let rows = rows(&router).await;
    // The table spans every state under test against every writer, so a row quietly
    // dropping out of it fails here rather than passing vacuously.
    assert_eq!(
        rows.len(),
        RECORDS.len() * WRITERS.len(),
        "the table must cover every state against every writer, got {} rows",
        rows.len()
    );

    // Fill the account to ONE short of its quota, so each row's own record is what takes
    // the last place and the quota's answer is about that record alone.
    let filler = create_request(&rows[0], &gateway, false);
    for index in 0..MAX_CONNECTIONS - 1 {
        let (status, body) = ic(&router, "CreateConnection", filler.clone()).await;
        assert_eq!(
            status, 200,
            "setup \"filler {index}\": expected HTTP 200 while filling the account to its quota, \
             got {status} with {body:?}"
        );
    }

    for row in &rows {
        let case = row.label();

        // The row's own record, created holding one tag so the removing writer has a key to
        // take off it. It takes the account's last quota place.
        let subject = ic_ok(
            &router,
            "CreateConnection",
            create_request(row, &gateway, true),
        )
        .await;
        let subject = subject["connection"].clone();
        let id = text(&subject, "id");
        let arn = text(&subject, "arn");

        // Drive the record into the row's state. A non-terminal row asks for nothing: the
        // predicate does not distinguish the live states, so which one the clock has
        // carried the record to by now cannot decide the case.
        match row.record {
            Record::JustCreated => {}
            Record::Provisioned => {
                wait_for_state(&router, &case, &id, PROVISIONED_STATE).await;
            }
            Record::Deleted => delete_and_settle(&router, &case, &id).await,
        }

        // The record is readable by its identifier in every state, terminal included: a
        // READER reports what the store holds rather than whether the resource is there.
        let record = read_back(&router, &case, &id).await;
        let state = text(&record, "state");
        assert_eq!(
            state == DELETED_CONNECTION_STATE,
            row.record.terminal(),
            "case {case:?}: expected the record to be {} the terminal state, it reports {state:?}",
            if row.record.terminal() { "in" } else { "outside" }
        );

        // What the STORE holds, counted independently of either site: the terminal record
        // is still a record and is no longer a resource, so the account is back under its
        // quota by exactly that one record while the store still holds it.
        let expected_resources = if row.record.terminal() {
            MAX_CONNECTIONS - 1
        } else {
            MAX_CONNECTIONS
        };
        let (resources, records) = counts(&router).await;
        assert_eq!(
            resources, expected_resources,
            "case {case:?}: expected the store to hold {expected_resources} resources, it lists \
             {resources} of {records} records"
        );
        assert!(
            records >= MAX_CONNECTIONS,
            "case {case:?}: expected every record to stay listed, got {records} records for \
             {resources} resources"
        );

        // SITE ONE — the quota count on `CreateConnection`: it counts the resources the
        // account holds, so the row's record consumes the last place precisely while it is
        // one.
        let (status, body) = ic(&router, "CreateConnection", filler.clone()).await;
        let mut replacement: Option<String> = None;
        if row.record.terminal() {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the place the terminal record no longer holds to be \
                 usable, got {status} with {body:?}"
            );
            let created = text(&body["connection"], "id");
            assert_ne!(
                created, id,
                "case {case:?}: expected a freshly allocated identifier, got the deleted {id:?}"
            );
            // Backed by real state: the connection the accepted create reports reads back.
            let read = read_back(&router, &case, &created).await;
            assert_eq!(
                text(&read, "id"),
                created,
                "case {case:?}: expected the created connection to read back, got {read:?}"
            );
            replacement = Some(created);
        } else {
            assert_eq!(
                status, 402,
                "case {case:?}: expected the quota refusal's modelled status while the record is a \
                 resource, got {status} with {body:?}"
            );
            assert!(
                code(&body).contains("ServiceQuotaExceededException"),
                "case {case:?}: expected ServiceQuotaExceededException, got {:?}",
                code(&body)
            );
            assert_eq!(
                message(&body),
                connection_quota_exceeded_message(),
                "case {case:?}: expected this service's quota wording, got {:?}",
                message(&body)
            );
            let (after_resources, _) = counts(&router).await;
            assert_eq!(
                after_resources, expected_resources,
                "case {case:?}: expected the refused create to store nothing, the store now lists \
                 {after_resources} resources"
            );
        }

        // SITE TWO — the ARN-addressed tag writer: it writes only onto a record that is
        // still a resource of the account, so it takes the write precisely when the quota
        // counted the record, and refuses it precisely when the quota did not.
        let (status, body) = ic(&router, row.writer.operation(), row.writer.request(&arn)).await;
        let tags = listed_tags(&router, &case, &arn).await;
        if row.record.terminal() {
            assert_eq!(
                status, 400,
                "case {case:?}: expected the write onto a record that is no longer a resource to \
                 be refused with HTTP 400, got {status} with {body:?}"
            );
            assert!(
                code(&body).contains("InterconnectClientException"),
                "case {case:?}: expected InterconnectClientException, got {:?}",
                code(&body)
            );
            assert_eq!(
                message(&body),
                arn_resource_absent_message(),
                "case {case:?}: expected this service's one wording for an ARN naming no resource, \
                 got {:?}",
                message(&body)
            );
            // A refused write leaves the record's tag set exactly as it was, and the
            // reporting operation still answers from that record.
            assert!(
                holds(&tags, HELD_KEY, HELD_VALUE),
                "case {case:?}: expected the refused write to leave the held tag in place, got \
                 {tags:?}"
            );
            assert!(
                tags[FRESH_KEY].is_null(),
                "case {case:?}: expected the refused write to add nothing, got {tags:?}"
            );
        } else {
            assert_eq!(
                status, 200,
                "case {case:?}: expected the write onto a record that is still a resource to \
                 succeed, got {status} with {body:?}"
            );
            match row.writer {
                Writer::Add => {
                    assert!(
                        holds(&tags, FRESH_KEY, FRESH_VALUE),
                        "case {case:?}: expected the added tag to be reported, got {tags:?}"
                    );
                    assert!(
                        holds(&tags, HELD_KEY, HELD_VALUE),
                        "case {case:?}: expected the add to leave the held tag alone, got {tags:?}"
                    );
                }
                Writer::Remove => {
                    assert!(
                        tags[HELD_KEY].is_null(),
                        "case {case:?}: expected the removed tag to be gone, got {tags:?}"
                    );
                }
            }
        }

        // Leave the account one short of its quota again, so the next row's record is once
        // more the one that takes the last place: whatever this row left as a resource is
        // deleted and settled.
        if let Some(created) = replacement {
            delete_and_settle(&router, &case, &created).await;
        }
        if !row.record.terminal() {
            delete_and_settle(&router, &case, &id).await;
        }
        let (resources, _) = counts(&router).await;
        assert_eq!(
            resources,
            MAX_CONNECTIONS - 1,
            "case {case:?}: expected the account to be one short of its quota again, it lists \
             {resources} resources"
        );
    }
}
