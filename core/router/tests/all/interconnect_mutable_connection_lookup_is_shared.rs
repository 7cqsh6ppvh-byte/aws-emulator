// SPDX-License-Identifier: CC0-1.0

//! ONE Region-scoped resolution serves every Interconnect call that MUTATES the
//! connection it names.
//!
//! The rule under test: **a mutating connection operation acts on exactly the stored
//! connection its handle names inside the Region the request was signed for; a handle
//! whose connection was created through another Region's endpoint names nothing there,
//! so the call is refused exactly as a handle that was never issued is and writes
//! nothing.** This service's endpoints are regional
//! (`smithy_query(query="service_info")` gives
//! `endpointResolution.urlTemplates = https://interconnect.{Region}.{dnsSuffix}`, and
//! `ListEnvironments` is documented as listing the environments "that can produce
//! connections that will land in the called AWS region"), so a connection belongs to the
//! Region whose endpoint created it.
//!
//! That is what the one mutable resolution in the owning crate's `state` module buys:
//! the identifier is looked up in the connection store and kept only while the record
//! belongs to the Region the request was signed for, so no writer of a connection can
//! scope the store differently from its siblings. This suite drives that one resolution
//! through EVERY operation that writes a connection through it — `UpdateConnection` (in
//! both of the members it changes), `DeleteConnection` and `AcceptConnectionProposal`.
//!
//! The rows differ along what the rule generalises over: the operation that mutates, the
//! member it changes, the Region the connection lives in, the Region the call is made
//! from (every other Region under test, plus one that holds no connection at all), the
//! handle the operation addresses the record by (a `ConnectionId` and an
//! `activationKey`), the Environment and the bandwidth the connection carries, and the
//! gateway it is attached to.
//!
//! Nothing here is timed. A new connection is created in a non-terminal state and the
//! clock carries it along the provisioning progression on its own, so every row looks
//! again until its connection reports the state at the END of that progression
//! ([`wait_for_state`]) before it reads the record its refused writes must leave alone:
//! what a row waits for is the STATE, and the state it waits for owes nothing further, so
//! no case here can be decided by how far the clock happened to have carried a connection
//! or by how fast the host ran. The invariant that makes those waits enough — a connection
//! the clock has finished with answers every read with the same record — is pinned by the
//! second case below.
//!
//! This suite lives here, beside the other suites of the assembled emulator, because the
//! owning crate roots its integration tests at a hand-declared `tests/all.rs`, which a
//! fix may not edit; the router's `tests/all/` picks a new suite up with nothing to
//! declare. Every call goes through a router with Interconnect mounted beside the service
//! that owns the account's Direct Connect gateways on one engine, exactly as the
//! production router mounts them, so each assertion exercises the real wire path.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_interconnect_interconnect::state::{
    connection_absent_message, connection_not_retrievable_message,
    proposal_not_retrievable_message,
};

/// The signing name the Interconnect model gives the service, which is the credential
/// scope the router picks the claiming service by.
const SIGNING_NAME: &str = "interconnect";

/// The signing name and `awsJson1_1` target prefix of the service that owns the
/// account's Direct Connect gateways, one of which is what an attach point IS.
const DIRECT_CONNECT_SIGNING_NAME: &str = "directconnect";
const DIRECT_CONNECT_TARGET_PREFIX: &str = "OvertureService";

/// The Regions the rows create their connections in: a connection belongs to the Region
/// it was created in, so each row's record is reachable through exactly one of these.
const REGIONS: [&str; 2] = ["us-east-1", "eu-west-1"];

/// A Region no row creates anything in, so its endpoint holds no connection at all.
const EMPTY_REGION: &str = "ap-southeast-2";

/// A well-formed `ConnectionId` (`^(mcc|lmcc)-[a-z0-9]{8}$`) that no create allocates:
/// the baseline every out-of-Region call is compared against.
const NEVER_ALLOCATED_ID: &str = "mcc-00000000";

/// A well-formed `ActivationKey` — base64 text, which is the encoding the member's
/// captured parameters are written in — that no create ever mints.
const NEVER_ISSUED_KEY: &str = "bm8tc3VjaC1wcm9wb3NhbA==";

/// "available: The connection has been fully provisioned between AWS and the Partner" —
/// the terminal state of the progression a new connection is carried along, which owes
/// nothing further, so a connection that reports it is one only a WRITE can move. EVERY
/// row waits for it before it reads the record its refused writes must leave alone, so
/// nothing here is decided by how far the clock happened to have carried a connection by
/// the time the row was reached. It is also one of the two states the service permits an
/// update from, so a row that asks for a change is not racing the progression either.
const PROVISIONED_STATE: &str = "available";

/// "deleting: The connection is being deleted."
const DELETING_STATE: &str = "deleting";

/// "deleted: The connection has been deleted."
const DELETED_STATE: &str = "deleted";

/// "updating: The connection is being updated."
const UPDATING_STATE: &str = "updating";

/// "pending: The connection has been accepted and is being provisioned between AWS and
/// the Partner" — the state an accepted proposal's connection enters.
const ACCEPTED_STATE: &str = "pending";

/// The `DirectConnectGatewayState` that service documents as ready for use, which is the
/// only state a gateway is an attach point in.
const GATEWAY_READY_STATE: &str = "available";

/// The `Environment$state` that says an Environment carries no connections, so no row is
/// built on one.
const UNAVAILABLE_ENVIRONMENT_STATE: &str = "unavailable";

/// An email address of the shape an Environment declaring the `email`
/// `RemoteAccountIdentifierType` asks a create for.
const PARTNER_EMAIL: &str = "interconnect-scope@example.test";

/// The description every row's connection is created with.
const CREATED_DESCRIPTION: &str = "one region scoped lookup";

/// The description the renaming row asks `UpdateConnection` for.
const RENAMED_DESCRIPTION: &str = "renamed in region";

/// The description the acceptance row asks `AcceptConnectionProposal` for.
const ACCEPTED_DESCRIPTION: &str = "accepted in region";

/// How long a wait for a state this service OWES runs before the case fails. Generous on
/// purpose: every span here is a stored due instant that nothing sleeps for, so what a
/// row waits for is the STATE and a loaded host must not be what decides a case.
const LOOK_BUDGET: Duration = Duration::from_secs(60);

/// How often such a wait looks again.
const LOOK_INTERVAL: Duration = Duration::from_millis(5);

/// How many times the quiescence case below reads a connection the clock has finished
/// with. More than one, because what it asserts is that repeated reads answer the SAME
/// record; a count rather than a span, so the case does not depend on the clock at all.
const READS_AFTER_PROVISIONING: usize = 4;

/// The write a row makes on its connection: every operation of this service that
/// resolves the record it mutates through the one Region-scoped mutable lookup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mutation {
    /// `UpdateConnection` changing the description.
    Rename,
    /// `UpdateConnection` changing the bandwidth.
    Rebandwidth,
    /// `DeleteConnection`: the teardown.
    Teardown,
    /// `AcceptConnectionProposal`, which addresses the record by `activationKey`.
    Acceptance,
}

/// Every mutation, so a row is built for each one in each Region.
const MUTATIONS: [Mutation; 4] = [
    Mutation::Rename,
    Mutation::Rebandwidth,
    Mutation::Teardown,
    Mutation::Acceptance,
];

impl Mutation {
    /// The operation that makes this write.
    fn operation(self) -> &'static str {
        match self {
            Mutation::Rename | Mutation::Rebandwidth => "UpdateConnection",
            Mutation::Teardown => "DeleteConnection",
            Mutation::Acceptance => "AcceptConnectionProposal",
        }
    }

    /// The request that makes this write on `handle`.
    fn request(self, row: &Row, handle: &Handle) -> Value {
        match self {
            Mutation::Rename => json!({
                "identifier": handle.identifier,
                "description": RENAMED_DESCRIPTION,
            }),
            Mutation::Rebandwidth => json!({
                "identifier": handle.identifier,
                "bandwidth": row.asked_for,
            }),
            Mutation::Teardown => json!({ "identifier": handle.identifier }),
            Mutation::Acceptance => json!({
                "activationKey": handle.activation_key,
                "attachPoint": { "directConnectGateway": row.gateway },
                "description": ACCEPTED_DESCRIPTION,
            }),
        }
    }

    /// How this operation words a handle that names no connection it can reach: each
    /// operation's own not-found wording, which is what makes the out-of-Region answer
    /// indistinguishable from the one a handle that was never issued gets.
    fn absent_message(self, handle: &Handle) -> String {
        match self {
            Mutation::Rename | Mutation::Rebandwidth => {
                connection_absent_message(&handle.identifier)
            }
            Mutation::Teardown => connection_not_retrievable_message(&handle.identifier),
            Mutation::Acceptance => proposal_not_retrievable_message(),
        }
    }

    /// The `ConnectionState` the call that makes this write reports.
    fn reported_state(self, before: &str) -> String {
        match self {
            // A description change re-provisions nothing, so the record stays in the
            // state the change found it in.
            Mutation::Rename => before.to_string(),
            Mutation::Rebandwidth => UPDATING_STATE.to_string(),
            Mutation::Teardown => DELETING_STATE.to_string(),
            Mutation::Acceptance => ACCEPTED_STATE.to_string(),
        }
    }
}

/// The two handles an operation of this service addresses a connection by: the
/// `ConnectionId` the identifier-addressed writers take, and the `activationKey` the
/// acceptance takes.
#[derive(Debug, Clone)]
struct Handle {
    identifier: String,
    activation_key: String,
}

/// One row: a connection to create, and the write to make on it.
#[derive(Debug, Clone)]
struct Row {
    region: &'static str,
    environment: Value,
    gateway: String,
    created_with: String,
    asked_for: String,
    mutation: Mutation,
}

impl Row {
    fn environment_id(&self) -> String {
        text(&self.environment, "environmentId")
    }

    fn label(&self) -> String {
        format!(
            "{:?} via {} in {} on {} / {} -> {}",
            self.mutation,
            self.mutation.operation(),
            self.region,
            self.environment_id(),
            self.created_with,
            self.asked_for
        )
    }

    /// The Regions this row's connection is NOT reachable through: every other Region
    /// under test, and one that holds no connection at all.
    fn elsewhere(&self) -> Vec<&'static str> {
        REGIONS
            .into_iter()
            .chain([EMPTY_REGION])
            .filter(|region| *region != self.region)
            .collect()
    }
}

/// A router with Interconnect and the service owning the account's Direct Connect
/// gateways mounted over ONE engine, as the assembled emulator mounts them.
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

/// `POST /` for one operation of `signing_name`, signed for `region`.
async fn post_in(
    router: &MultiServiceRouter,
    region: &str,
    signing_name: &str,
    target: &str,
    json_version: &str,
    body: Value,
) -> (u16, Value) {
    let authorization = format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{region}/{signing_name}/aws4_request, \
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

/// One Interconnect operation (`awsJson1_0`) signed for `region`, as a `(status, body)`
/// pair.
async fn ic_in(
    router: &MultiServiceRouter,
    region: &str,
    operation: &str,
    body: Value,
) -> (u16, Value) {
    post_in(
        router,
        region,
        SIGNING_NAME,
        &format!("Interconnect.{operation}"),
        "1.0",
        body,
    )
    .await
}

/// One Interconnect operation signed for `region`, required to succeed.
async fn ic_ok_in(
    router: &MultiServiceRouter,
    region: &str,
    operation: &str,
    body: Value,
) -> Value {
    let (status, decoded) = ic_in(router, region, operation, body).await;
    assert_eq!(
        status, 200,
        "case {operation:?} in {region:?}: expected HTTP 200, got {status} with {decoded:?}"
    );
    decoded
}

/// One Direct Connect operation (`awsJson1_1`) signed for `region`, required to succeed.
async fn dx_ok_in(
    router: &MultiServiceRouter,
    region: &str,
    operation: &str,
    body: Value,
) -> Value {
    let (status, decoded) = post_in(
        router,
        region,
        DIRECT_CONNECT_SIGNING_NAME,
        &format!("{DIRECT_CONNECT_TARGET_PREFIX}.{operation}"),
        "1.1",
        body,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {operation:?} in {region:?}: expected HTTP 200, got {status} with {decoded:?}"
    );
    decoded
}

/// Create one Direct Connect gateway through `region`'s endpoint and look until that
/// service reports it ready for use, answering its server-minted id.
async fn ready_gateway(router: &MultiServiceRouter, region: &str, name: &str) -> String {
    let created = dx_ok_in(
        router,
        region,
        "CreateDirectConnectGateway",
        json!({ "directConnectGatewayName": name }),
    )
    .await;
    let id = text(
        &created["directConnectGateway"],
        "directConnectGatewayId",
    );
    let started = Instant::now();
    loop {
        let described = dx_ok_in(
            router,
            region,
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

/// The identifying information an Environment that declares a `remoteIdentifierType`
/// asks a create for, or nothing at all for one that declares none.
fn remote_account_for(environment: &Value) -> Option<Value> {
    match environment["remoteIdentifierType"].as_str()? {
        "account" => Some(json!({ "identifier": engine::EMULATOR_ACCOUNT_ID })),
        "email" => Some(json!({ "identifier": PARTNER_EMAIL })),
        _ => None,
    }
}

/// One Environment of `region`'s own catalog a connection can be created on, offering at
/// least two bandwidths so a row has a change to ask for.
async fn placeable_environment(router: &MultiServiceRouter, region: &str) -> Value {
    let listed = ic_ok_in(router, region, "ListEnvironments", json!({})).await;
    listed["environments"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .find(|environment| {
            text(environment, "state") != UNAVAILABLE_ENVIRONMENT_STATE
                && available_bandwidths(environment).len() >= 2
        })
        .unwrap_or_else(|| {
            panic!(
                "case {region:?}: expected the Region to publish an Environment a connection can \
                 be created on"
            )
        })
}

/// The table: every mutation, in every Region, on that Region's own live catalog and its
/// own gateway.
async fn table(router: &MultiServiceRouter) -> Vec<Row> {
    let mut rows = Vec::new();
    for (seed, region) in REGIONS.into_iter().enumerate() {
        let environment = placeable_environment(router, region).await;
        let offered = available_bandwidths(&environment);
        let gateway = ready_gateway(router, region, &format!("ic-scope-{region}")).await;
        for (step, mutation) in MUTATIONS.into_iter().enumerate() {
            // The rows differ in the bandwidth the connection carries and in the one a
            // change asks for, both taken from the live catalog of the row's own Region.
            let created_with = offered[(seed + step) % offered.len()].clone();
            let asked_for = offered
                .iter()
                .find(|bandwidth| **bandwidth != created_with)
                .cloned()
                .unwrap_or_else(|| created_with.clone());
            rows.push(Row {
                region,
                environment: environment.clone(),
                gateway: gateway.clone(),
                created_with,
                asked_for,
                mutation,
            });
        }
    }
    rows
}

/// `CreateConnection` for one row, answering the stored `Connection`.
async fn create(router: &MultiServiceRouter, row: &Row) -> Value {
    let mut request = Map::new();
    request.insert("environmentId".to_string(), json!(row.environment_id()));
    request.insert("bandwidth".to_string(), json!(row.created_with));
    request.insert(
        "attachPoint".to_string(),
        json!({ "directConnectGateway": row.gateway }),
    );
    request.insert("description".to_string(), json!(CREATED_DESCRIPTION));
    if let Some(remote_account) = remote_account_for(&row.environment) {
        request.insert("remoteAccount".to_string(), remote_account);
    }
    let created = ic_ok_in(router, row.region, "CreateConnection", Value::Object(request)).await;
    created["connection"].clone()
}

/// `GetConnection` through the Region that holds the record, answering the stored
/// `Connection`.
async fn read_back(router: &MultiServiceRouter, row: &Row, identifier: &str) -> Value {
    let fetched = ic_ok_in(
        router,
        row.region,
        "GetConnection",
        json!({ "identifier": identifier }),
    )
    .await;
    fetched["connection"].clone()
}

/// Look until the connection reports `wanted`, answering the record it reported it as.
///
/// The suite's poll-until: it looks AGAIN until the condition holds, or until a deadline
/// generous enough that only a service that never reaches the state can reach it. Nothing
/// is slept out and no span is assumed to have passed, so a loaded host makes this slower
/// and never makes it wrong.
async fn wait_for_state(
    router: &MultiServiceRouter,
    row: &Row,
    identifier: &str,
    wanted: &str,
) -> Value {
    let case = row.label();
    let started = Instant::now();
    loop {
        let connection = read_back(router, row, identifier).await;
        let state = text(&connection, "state");
        if state == wanted {
            return connection;
        }
        assert!(
            started.elapsed() < LOOK_BUDGET,
            "case {case:?}: expected the connection to reach {wanted:?} within {LOOK_BUDGET:?}, it \
             is still {state:?}"
        );
        tokio::time::sleep(LOOK_INTERVAL).await;
    }
}

/// Assert `(status, body)` is the refusal a handle that names no connection this endpoint
/// can reach gets: the modelled `ResourceNotFoundException` under the status this service
/// answers a fault in the request with, worded `expected`.
fn assert_absent(case: &str, status: u16, body: &Value, expected: &str) {
    assert_eq!(
        status, 400,
        "case {case:?}: expected HTTP 400 for a handle this endpoint cannot reach, got {status} \
         with {body:?}"
    );
    assert!(
        code(body).contains("ResourceNotFoundException"),
        "case {case:?}: expected ResourceNotFoundException, got {:?}",
        body["__type"]
    );
    let reported = message(body);
    assert_eq!(
        reported, expected,
        "case {case:?}: expected this operation's own not-found wording, got {reported:?}"
    );
}

/// Assert the record `row`'s write left behind holds what that write asked for, so the
/// resolution reached the row's own connection and not merely something.
fn assert_applied(case: &str, row: &Row, identifier: &str, record: &Value) {
    assert_eq!(
        text(record, "id"),
        identifier,
        "case {case:?}: expected the write to answer for the connection it was made on, got {:?}",
        record["id"]
    );
    match row.mutation {
        Mutation::Rename => assert_eq!(
            text(record, "description"),
            RENAMED_DESCRIPTION,
            "case {case:?}: expected the renamed description, got {:?}",
            record["description"]
        ),
        Mutation::Rebandwidth => assert_eq!(
            text(record, "bandwidth"),
            row.asked_for,
            "case {case:?}: expected the bandwidth the change asked for, got {:?}",
            record["bandwidth"]
        ),
        Mutation::Teardown => {
            let state = text(record, "state");
            assert!(
                state == DELETING_STATE || state == DELETED_STATE,
                "case {case:?}: expected the torn-down record to report {DELETING_STATE:?} or \
                 {DELETED_STATE:?}, got {state:?}"
            );
        }
        Mutation::Acceptance => assert_eq!(
            text(record, "description"),
            ACCEPTED_DESCRIPTION,
            "case {case:?}: expected the description the acceptance set, got {:?}",
            record["description"]
        ),
    }
}

/// RULE: every operation that writes a connection resolves it through ONE Region-scoped
/// lookup — the handle must name a stored connection that belongs to the Region the
/// request was signed for — so the Region that created the connection is the only one
/// whose endpoint writes it, every other endpoint refuses exactly as it refuses a handle
/// that was never issued, and a refused write leaves the record untouched.
#[tokio::test]
async fn every_mutating_connection_call_resolves_in_one_region_scope() {
    let router = emulator();
    let rows = table(&router).await;
    // The table spans every mutating operation in every Region, so one quietly dropping
    // out of it fails here rather than passing vacuously.
    assert_eq!(
        rows.len(),
        REGIONS.len() * MUTATIONS.len(),
        "case \"the mutation table\": expected every mutation in every Region, got {} rows",
        rows.len()
    );

    // Every row's connection is created first, so the spans the clock owes them all run
    // together rather than one after another.
    let mut handles: Vec<Handle> = Vec::new();
    for row in &rows {
        let created = create(&router, row).await;
        handles.push(Handle {
            identifier: text(&created, "id"),
            activation_key: text(&created, "activationKey"),
        });
    }

    for (row, handle) in rows.iter().zip(&handles) {
        let case = row.label();
        // Every row looks until its connection has reached the TERMINAL state the clock
        // owes a new connection, and takes THAT record as the one the refused writes must
        // leave alone. A connection is created in a non-terminal state and the clock
        // carries it along the provisioning progression on its own, so a record read
        // mid-progression is one the clock is still moving: the comparison below would
        // then be deciding whether the clock or a write had moved the state — an answer
        // that depends on how fast the host got here rather than on the rule under test.
        // What a row waits for is the STATE, looked for again until it holds, never a
        // span; and the state it waits for owes nothing further, so from here only a
        // write can move the record.
        let before = wait_for_state(&router, row, &handle.identifier, PROVISIONED_STATE).await;

        // Every OTHER endpoint holds nothing this handle names: the refusal is the one
        // this very operation answers a handle that was never issued with, status, code
        // and wording alike.
        let never_issued = Handle {
            identifier: NEVER_ALLOCATED_ID.to_string(),
            activation_key: NEVER_ISSUED_KEY.to_string(),
        };
        for region in row.elsewhere() {
            let (status, body) = ic_in(
                &router,
                region,
                row.mutation.operation(),
                row.mutation.request(row, handle),
            )
            .await;
            assert_absent(
                &format!("{case} attempted from {region}"),
                status,
                &body,
                &row.mutation.absent_message(handle),
            );

            let (baseline_status, baseline_body) = ic_in(
                &router,
                region,
                row.mutation.operation(),
                row.mutation.request(row, &never_issued),
            )
            .await;
            assert_absent(
                &format!("{case} on a handle that was never issued, from {region}"),
                baseline_status,
                &baseline_body,
                &row.mutation.absent_message(&never_issued),
            );
        }

        // The refused writes wrote nothing: the record the holding Region reads is still
        // the one those calls tried to change.
        let untouched = read_back(&router, row, &handle.identifier).await;
        assert_eq!(
            text(&untouched, "description"),
            CREATED_DESCRIPTION,
            "case {case:?}: expected the out-of-Region writes to leave the description alone, got \
             {:?}",
            untouched["description"]
        );
        assert_eq!(
            text(&untouched, "bandwidth"),
            row.created_with,
            "case {case:?}: expected the out-of-Region writes to leave the bandwidth alone, got \
             {:?}",
            untouched["bandwidth"]
        );
        assert_eq!(
            text(&untouched, "state"),
            text(&before, "state"),
            "case {case:?}: expected the out-of-Region writes to leave the state alone, got {:?}",
            untouched["state"]
        );

        // And the Region that created the connection resolves it: the write is applied to
        // that very record, reports the state this write hands it, and reads back.
        let answered = ic_ok_in(
            &router,
            row.region,
            row.mutation.operation(),
            row.mutation.request(row, handle),
        )
        .await;
        let reported = answered["connection"].clone();
        assert_applied(&case, row, &handle.identifier, &reported);
        let expected_state = row.mutation.reported_state(&text(&before, "state"));
        assert_eq!(
            text(&reported, "state"),
            expected_state,
            "case {case:?}: expected the write to report {expected_state:?}, got {:?}",
            reported["state"]
        );
        let persisted = read_back(&router, row, &handle.identifier).await;
        assert_applied(&format!("{case} read back"), row, &handle.identifier, &persisted);
    }
}

/// RULE: the state at the end of the progression the clock carries a new connection along
/// owes nothing further, so once a connection reports it, reading the connection again —
/// however many times — answers the very same record: only a write moves it from there.
///
/// That is the invariant the suite above holds a refused write to. Its rows wait for this
/// state and then assert that the out-of-Region writes left the record alone, which says
/// something about those writes only because the clock has no move of its own left to
/// make; so the invariant is pinned here, one row per Region, over a COUNT of reads rather
/// than any span of time.
#[tokio::test]
async fn a_provisioned_connection_answers_every_read_with_the_same_record() {
    let router = emulator();
    let rows = table(&router).await;
    // One connection per Region, counted as the loop goes so a table that stopped
    // producing them would fail here rather than leave this case asserting nothing at all.
    let mut pinned = 0usize;
    for row in rows.iter().filter(|row| row.mutation == Mutation::Rename) {
        let case = row.label();
        let created = create(&router, row).await;
        let identifier = text(&created, "id");
        let provisioned = wait_for_state(&router, row, &identifier, PROVISIONED_STATE).await;
        for look in 1..=READS_AFTER_PROVISIONING {
            let again = read_back(&router, row, &identifier).await;
            assert_eq!(
                again, provisioned,
                "case {case:?} read {look}: expected the provisioned record to read back \
                 unchanged, got {again:?}"
            );
        }
        pinned += 1;
    }
    assert_eq!(
        pinned,
        REGIONS.len(),
        "case \"the quiescence table\": expected one provisioned connection per Region, got \
         {pinned}"
    );
}
