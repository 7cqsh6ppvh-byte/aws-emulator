// SPDX-License-Identifier: CC0-1.0

//! The migration plan a client builds with its FIRST calls to this service, end to end over
//! HTTP on a store nothing has called.
//!
//! THE RULE UNDER TEST: the account gate refuses exactly an account this service is not
//! initialized in, and the ONE account this emulator presents credentials for — the account
//! every request to it is signed for — is an onboarded account, so it is initialized in this
//! service from the moment its store exists. A client's first gated call is therefore
//! answered by the operation's own contract, with no `InitializeService` ahead of it, and the
//! modelled `UninitializedAccountException` (HTTP 400) is left for an account this service
//! holds no initialization of: an account an `accountID` member names other than the served
//! one, and the served account once that record is taken back out. `InitializeService` is the
//! idempotent repeat of that onboarding — it still answers 204 and still changes nothing
//! about what the served account is answered.
//!
//! The rows differ along what the rule generalises over: WHICH entry point of the plan is
//! called first (a wave create, an application create, a listing, a read, an update and a
//! delete naming an id nothing holds, across waves, applications, connectors, replication
//! configuration templates and source servers), the FORM of the request (members present or
//! absent, a one-character name, the modelled maximum name length, tags, an explicit
//! `accountID`), and WHICH account the request names (none, the served account, an account
//! this emulator does not serve).
//!
//! Every assertion goes through the router's `dispatch`, so it exercises the same restJson1
//! deserialize → handle → serialize path a client drives, and every record a create answers
//! is read back through this service's own listings. The harness (`Mgn`, `error_code`, the
//! account constants) is the one `application_lifecycle.rs` defines; where the gate sits in
//! the order a request is answered in is `initialization_precedes_every_resource_answer.rs`.

use serde_json::{json, Value};

use crate::application_lifecycle::{error_code, Mgn, EMULATOR_ACCOUNT, OTHER_ACCOUNT};

/// The modelled refusal of an account this service is not initialized in, and the status the
/// model states for it (`smithy_query(query="operation",operation="CreateWave")`:
/// `UninitializedAccountException`, `httpError` 400).
const UNINITIALIZED: &str = "UninitializedAccountException";
const UNINITIALIZED_STATUS: u16 = 400;

/// `^wave-[0-9a-zA-Z]{17}$` — the model's `WaveID` pattern (`@length` 22..22).
fn is_wave_id(value: &str) -> bool {
    value.len() == 22
        && value.starts_with("wave-")
        && value[5..].chars().all(|c| c.is_ascii_alphanumeric())
}

/// `^app-[0-9a-zA-Z]{17}$` — the model's `ApplicationID` pattern (`@length` 21..21).
fn is_application_id(value: &str) -> bool {
    value.len() == 21
        && value.starts_with("app-")
        && value[4..].chars().all(|c| c.is_ascii_alphanumeric())
}

/// The ids a listing reports under `member`, in the order it reported them.
fn listed_ids(listing: &Value, member: &str) -> Vec<String> {
    listing["items"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item[member].as_str().map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// The request forms the plan is built in: the wave's members and the application's members,
/// differing in how much of each record the request supplies and whether it names the account
/// it acts on. The recorded `{"name": "<fresh name>"}` is the first row.
fn plan_forms() -> Vec<(&'static str, Value, Value)> {
    vec![
        (
            "names only, the account left to the signature",
            json!({"name": "cutover-wave"}),
            json!({"name": "billing"}),
        ),
        (
            "names, descriptions and tags",
            json!({"name": "wave two", "description": "the second wave", "tags": {"env": "dev"}}),
            json!({"name": "app two", "description": "the second app", "tags": {"tier": "web"}}),
        ),
        (
            "the served account named explicitly",
            json!({"name": "explicit-account-wave", "accountID": EMULATOR_ACCOUNT}),
            json!({"name": "explicit-account-app", "accountID": EMULATOR_ACCOUNT}),
        ),
        (
            "single-character names, an empty description",
            json!({"name": "w", "description": ""}),
            json!({"name": "a", "description": ""}),
        ),
        (
            // `WaveName` and `ApplicationName` are `@length` 1..256
            // (`smithy_query(query="shape",shape="WaveName,ApplicationName")`), so this row is
            // the longest name either create accepts.
            "names at the modelled maximum length",
            json!({"name": "w".repeat(256)}),
            json!({"name": "a".repeat(256)}),
        ),
    ]
}

/// RULE: a client's FIRST call to this service builds its migration plan — nothing is
/// onboarded first — and every record it creates is the record this service's own listings
/// report.
#[tokio::test]
async fn the_migration_plan_is_built_from_a_clients_first_call() {
    for (case, wave_request, application_request) in plan_forms() {
        // One fresh emulator per row: the rule is about the FIRST call of a store nothing has
        // called, which only an untouched store can be asked.
        let mgn = Mgn::new();

        let (status, wave) = mgn.call("CreateWave", &wave_request).await;
        assert_eq!(
            status, 201,
            "case {case:?}: the first call of a fresh emulator must create a wave, got {status} \
             with {wave:?}"
        );
        assert_ne!(
            error_code(&wave),
            UNINITIALIZED,
            "case {case:?}: a client's first call must not be told to onboard the account, got \
             {wave:?}"
        );
        let wave_id = wave["waveID"].as_str().unwrap_or_default().to_string();
        assert!(
            is_wave_id(&wave_id),
            "case {case:?}: the minted waveID must be in the modelled shape, got {wave_id:?}"
        );

        let (status, waves) = mgn
            .call("ListWaves", &json!({"filters": {"waveIDs": [wave_id.clone()]}}))
            .await;
        assert_eq!(
            (status, listed_ids(&waves, "waveID").as_slice()),
            (200, [wave_id.clone()].as_slice()),
            "case {case:?}: the created wave must be the one the listing reports, got {status} \
             with {waves:?}"
        );

        let (status, application) = mgn.call("CreateApplication", &application_request).await;
        assert_eq!(
            status, 201,
            "case {case:?}: CreateApplication expected 201, got {status} with {application:?}"
        );
        let application_id = application["applicationID"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            is_application_id(&application_id),
            "case {case:?}: the minted applicationID must be in the modelled shape, got \
             {application_id:?}"
        );

        let (status, listed) = mgn
            .call(
                "ListApplications",
                &json!({"filters": {"applicationIDs": [application_id.clone()]}}),
            )
            .await;
        assert_eq!(
            (status, listed_ids(&listed, "applicationID").as_slice()),
            (200, [application_id.clone()].as_slice()),
            "case {case:?}: the created application must be the one the listing reports, got \
             {status} with {listed:?}"
        );

        // And `InitializeService` after the fact is the idempotent repeat of an onboarding
        // that has happened: it answers the modelled success and the plan keeps running.
        mgn.initialize().await;
        let (status, second) = mgn
            .call("CreateApplication", &json!({"name": "after-the-repeat"}))
            .await;
        assert_eq!(
            status, 201,
            "case {case:?}: a repeat of the onboarding must leave the plan served, got {status} \
             with {second:?}"
        );
    }
}

/// One gated entry point: the case, the operation, a well-formed request for it, the status
/// the served account owes it, and whether the operation's model carries an `accountID`
/// member at all (`smithy_query(query="operation",...)`) — only such an operation can be
/// asked about an account other than the one this emulator serves.
struct Entry {
    case: &'static str,
    operation: &'static str,
    body: Value,
    served_status: u16,
    addresses_an_account: bool,
}

/// The gated entry points this suite spans: one per resource family and per kind of answer,
/// each well formed, so the only thing that can refuse it is the account gate.
fn entries() -> Vec<Entry> {
    vec![
        Entry {
            case: "CreateWave, a fresh name",
            operation: "CreateWave",
            body: json!({"name": "first-wave"}),
            served_status: 201,
            addresses_an_account: true,
        },
        Entry {
            case: "ListWaves, no members",
            operation: "ListWaves",
            body: json!({}),
            served_status: 200,
            addresses_an_account: true,
        },
        Entry {
            case: "CreateApplication, a fresh name",
            operation: "CreateApplication",
            body: json!({"name": "first-application", "description": "demo"}),
            served_status: 201,
            addresses_an_account: true,
        },
        Entry {
            case: "ListApplications, a page size",
            operation: "ListApplications",
            body: json!({"maxResults": 10}),
            served_status: 200,
            addresses_an_account: true,
        },
        Entry {
            // A well-formed id of a resource nothing holds: the served account gets the
            // per-resource answer, which is what shows the gate is not what answered.
            case: "UpdateApplication, an id nothing holds",
            operation: "UpdateApplication",
            body: json!({"applicationID": "app-00000000000000000", "name": "renamed"}),
            served_status: 404,
            addresses_an_account: true,
        },
        Entry {
            case: "DeleteApplication, an id nothing holds",
            operation: "DeleteApplication",
            body: json!({"applicationID": "app-00000000000000000"}),
            served_status: 404,
            addresses_an_account: true,
        },
        Entry {
            case: "DescribeSourceServers, no filters",
            operation: "DescribeSourceServers",
            body: json!({}),
            served_status: 200,
            addresses_an_account: true,
        },
        Entry {
            // `CreateConnector` models no `accountID`, so it always acts on the served
            // account. The `ssmInstanceID` satisfies the member's own pattern and names no
            // instance, so the request clears the boundary and meets the gate.
            case: "CreateConnector, a well-formed ssmInstanceID",
            operation: "CreateConnector",
            body: json!({"name": "migration-connector", "ssmInstanceID": "i-0123456789abcdefg"}),
            served_status: 201,
            addresses_an_account: false,
        },
        Entry {
            case: "ListConnectors, no filters",
            operation: "ListConnectors",
            body: json!({}),
            served_status: 200,
            addresses_an_account: false,
        },
        Entry {
            // The replication configuration template operations model no `accountID` either.
            case: "CreateReplicationConfigurationTemplate, every required member",
            operation: "CreateReplicationConfigurationTemplate",
            body: json!({
                "stagingAreaSubnetId": "subnet-0123456789abcdef",
                "associateDefaultSecurityGroup": true,
                "replicationServersSecurityGroupsIDs": [],
                "replicationServerInstanceType": "t3.small",
                "useDedicatedReplicationServer": false,
                "defaultLargeStagingDiskType": "GP3",
                "ebsEncryption": "DEFAULT",
                "bandwidthThrottling": 0,
                "dataPlaneRouting": "PRIVATE_IP",
                "createPublicIP": false,
                "stagingAreaTags": {},
            }),
            served_status: 201,
            addresses_an_account: false,
        },
    ]
}

/// RULE: on a store nothing has called, every gated entry point is the operation's own answer
/// for the account this emulator serves — whether the request names that account or names
/// none — while the same request naming an account this emulator does not serve is the
/// modelled refusal, because nothing has initialized it and this emulator holds no
/// credentials to.
#[tokio::test]
async fn the_gate_serves_the_served_account_and_refuses_every_other() {
    for entry in entries() {
        let mut named = entry.body.clone();
        named["accountID"] = json!(EMULATOR_ACCOUNT);
        let asked: Vec<(&str, Value)> = if entry.addresses_an_account {
            vec![
                ("no accountID", entry.body.clone()),
                ("the served account", named),
            ]
        } else {
            vec![("no accountID", entry.body.clone())]
        };
        for (names, body) in asked {
            // A fresh emulator per call: a create that succeeded would make a repeat of it an
            // idempotent replay or a name conflict rather than the first call under test.
            let fresh = Mgn::new();
            let (status, answer) = fresh.call(entry.operation, &body).await;
            assert_eq!(
                status, entry.served_status,
                "case {:?} ({names}): the served account must be answered {}, got {status} with \
                 {answer:?}",
                entry.case, entry.served_status
            );
            assert_ne!(
                error_code(&answer),
                UNINITIALIZED,
                "case {:?} ({names}): the served account must never be told it is uninitialized, \
                 got {answer:?}",
                entry.case
            );
        }

        if !entry.addresses_an_account {
            continue;
        }
        let mut foreign = entry.body.clone();
        foreign["accountID"] = json!(OTHER_ACCOUNT);
        let fresh = Mgn::new();
        let (status, answer) = fresh.call(entry.operation, &foreign).await;
        assert_eq!(
            (status, error_code(&answer)),
            (UNINITIALIZED_STATUS, UNINITIALIZED),
            "case {:?}: an account this emulator does not serve must be refused, got {status} \
             with {answer:?}",
            entry.case
        );
    }
}

/// RULE: the gate reads the RECORD and nothing else — taking the served account's
/// initialization back out refuses every one of those entry points, and `InitializeService`
/// records it again, so the answers above are that record's doing rather than a fixed answer
/// of the operations.
#[tokio::test]
async fn the_record_the_gate_reads_is_what_decides_every_entry_point() {
    for entry in entries() {
        let mgn = Mgn::new();
        mgn.withdraw_initialization();
        let (status, answer) = mgn.call(entry.operation, &entry.body).await;
        assert_eq!(
            (status, error_code(&answer)),
            (UNINITIALIZED_STATUS, UNINITIALIZED),
            "case {:?}: an account whose initialization was withdrawn must be refused, got \
             {status} with {answer:?}",
            entry.case
        );

        mgn.initialize().await;
        let (status, answer) = mgn.call(entry.operation, &entry.body).await;
        assert_eq!(
            status, entry.served_status,
            "case {:?}: a re-initialized account must be answered {}, got {status} with \
             {answer:?}",
            entry.case, entry.served_status
        );
        assert_ne!(
            error_code(&answer),
            UNINITIALIZED,
            "case {:?}: a re-initialized account must never be told it is uninitialized, got \
             {answer:?}",
            entry.case
        );
    }
}
