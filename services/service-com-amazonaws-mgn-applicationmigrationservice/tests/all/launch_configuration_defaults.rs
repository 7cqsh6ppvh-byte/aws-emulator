// SPDX-License-Identifier: CC0-1.0

//! mgn launch configuration defaults, end to end over HTTP:
//! `GetLaunchConfigurationDefaults` and `UpdateLaunchConfigurationDefaults`.
//!
//! The rules under test:
//!
//! * A source server nothing has written defaults for reports the service's own: the
//!   modelled `smallVolumeMaxSize` default of 0 and no volume configuration.
//! * An update writes the defaults and answers what the store now holds, so a later get
//!   reports exactly that. A volume configuration the request OMITS is kept; one it SENDS
//!   replaces the current one whole, so a field it leaves out is cleared and an empty
//!   configuration clears every field — and a configuration none of whose fields is set
//!   is reported as absent.
//! * A `sourceServerID` the account holds no record of is the modelled
//!   `ResourceNotFoundException` on both operations, and an uninitialized account is the
//!   modelled `UninitializedAccountException`.
//!
//! Nothing in this service registers a source server (in AWS the replication agent does,
//! and that protocol is not part of this API), so the servers are seeded straight into
//! the store, exactly as `source_server_discovery.rs` does.
//!
//! The harness (`Mgn`, `error_code`, the region and account constants) is the one
//! `application_lifecycle.rs` defines.

use serde_json::{json, Value};
use service_com_amazonaws_mgn_applicationmigrationservice::ops::types::{
    DELETE_ON_TERMINATION_VALUES, VOLUME_TYPE_VALUES,
};
use service_com_amazonaws_mgn_applicationmigrationservice::state::{
    source_server_arn, SourceServer,
};

use crate::application_lifecycle::{error_code, Mgn, EMULATOR_ACCOUNT, REGION};

/// The model's `VolumeType` values, in model order: the generated catalog rendered from
/// the enumeration shape itself, so a model that declares a further value widens the
/// cases below rather than leaving it untested.
const VOLUME_TYPES: &[&str] = VOLUME_TYPE_VALUES;

/// The model's `DeleteOnTermination` values, likewise.
const DELETE_ON_TERMINATION: &[&str] = DELETE_ON_TERMINATION_VALUES;

/// A `sourceServerID` of the shape the model requires: `^s-[0-9a-zA-Z]{17}$`, length
/// 19..19.
fn server_id(ordinal: usize) -> String {
    format!("s-{ordinal:017}")
}

/// Seed `count` source servers of the emulator's account into the store.
fn seed_source_servers(mgn: &Mgn, count: usize) {
    let store = mgn.store();
    let mut state = store.lock();
    for ordinal in 0..count {
        let source_server_id = server_id(ordinal);
        let arn = source_server_arn(REGION, &source_server_id);
        let stored = state.insert_source_server(SourceServer {
            source_server_id,
            arn,
            account_id: EMULATOR_ACCOUNT.to_string(),
            ..SourceServer::default()
        });
        assert!(stored, "seeding source server {ordinal} must store it");
    }
}

/// An initialized emulator holding one seeded source server.
async fn prepared() -> Mgn {
    let mgn = Mgn::new();
    mgn.initialize().await;
    seed_source_servers(&mgn, 1);
    mgn
}

/// A source server nothing has written defaults for reports the service's own.
#[tokio::test]
async fn an_unwritten_source_server_reports_the_services_own_defaults() {
    let mgn = Mgn::new();
    mgn.initialize().await;
    seed_source_servers(&mgn, 3);

    for ordinal in 0..3 {
        let id = server_id(ordinal);
        let (status, defaults) = mgn
            .call("GetLaunchConfigurationDefaults", &json!({"sourceServerID": id}))
            .await;
        assert_eq!(
            status, 200,
            "case {id:?}: GetLaunchConfigurationDefaults expected 200, got {status} with \
             {defaults:?}"
        );
        assert_eq!(
            defaults["sourceServerID"].as_str(),
            Some(id.as_str()),
            "case {id:?}: the answer names the server it is about, got {defaults:?}"
        );
        assert_eq!(
            defaults["smallVolumeMaxSize"],
            json!(0),
            "case {id:?}: the modelled default of smallVolumeMaxSize is 0, got {defaults:?}"
        );
        for member in ["smallVolumeConfiguration", "largeVolumeConfiguration"] {
            assert!(
                defaults[member].is_null(),
                "case {id:?}: {member} is absent until something writes it, got {defaults:?}"
            );
        }
    }
}

/// The class an `UpdateLaunchConfigurationDefaults` request spans: `smallVolumeMaxSize`
/// at the lower bound of its range and well above it, each volume configuration absent,
/// empty, partly set and fully set, every `VolumeType` value, both `DeleteOnTermination`
/// values, and both published ends of the `iops`, `throughput` and
/// `volumeInitializationRate` ranges.
///
/// The value lists and bounds are the model's
/// (`smithy_query(query="shape",shape="SourceServerVolumeConfiguration")`: `Iops` range
/// 100..80000, `Throughput` range 125..2000, `VolumeInitializationRate` range 100..300;
/// `…shape="VolumeType"`, `…shape="DeleteOnTermination"`).
fn update_cases() -> Vec<(&'static str, Value)> {
    let mut rows: Vec<(&'static str, Value)> = vec![
        (
            "the size alone, at the bottom of its range",
            json!({"smallVolumeMaxSize": 0}),
        ),
        (
            "a size above the bound, both configurations fully set at the lower ends of \
             their ranges",
            json!({
                "smallVolumeMaxSize": 500,
                "smallVolumeConfiguration": {
                    "volumeType": "gp3",
                    "iops": 100,
                    "throughput": 125,
                    "volumeInitializationRate": 100,
                    "deleteOnTermination": "ENABLED",
                },
                "largeVolumeConfiguration": {
                    "volumeType": "io2",
                    "iops": 100,
                    "volumeInitializationRate": 100,
                    "deleteOnTermination": "DISABLED",
                },
            }),
        ),
        (
            "both configurations fully set at the upper ends of their ranges",
            json!({
                "smallVolumeMaxSize": 16_384,
                "smallVolumeConfiguration": {
                    "volumeType": "gp3",
                    "iops": 80_000,
                    "throughput": 2_000,
                    "volumeInitializationRate": 300,
                    "deleteOnTermination": "ENABLED",
                },
                "largeVolumeConfiguration": {
                    "volumeType": "st1",
                    "deleteOnTermination": "ENABLED",
                },
            }),
        ),
        (
            "one configuration partly set, the other left out",
            json!({
                "smallVolumeMaxSize": 8,
                "smallVolumeConfiguration": {"volumeType": "gp2"},
            }),
        ),
        (
            "an empty configuration — nothing set, so nothing reported",
            json!({"smallVolumeMaxSize": 1, "largeVolumeConfiguration": {}}),
        ),
    ];
    // Every `VolumeType` value, including the ones no row above names.
    for volume_type in VOLUME_TYPES {
        rows.push((
            "one volume type of the model's catalog",
            json!({
                "smallVolumeMaxSize": 32,
                "smallVolumeConfiguration": {"volumeType": volume_type},
            }),
        ));
    }
    for delete_on_termination in DELETE_ON_TERMINATION {
        rows.push((
            "one deleteOnTermination value of the model's catalog",
            json!({
                "smallVolumeMaxSize": 64,
                "largeVolumeConfiguration": {"deleteOnTermination": delete_on_termination},
            }),
        ));
    }
    rows
}

/// What the store must report for a volume configuration member the request `request`
/// named: the configuration it sent, except that one none of whose fields is set is
/// reported as absent.
fn reported_configuration(request: &Value, member: &str) -> Value {
    match request[member].as_object() {
        Some(fields) if fields.is_empty() => Value::Null,
        _ => request[member].clone(),
    }
}

/// An update writes the defaults and a later get reports exactly what it wrote.
#[tokio::test]
async fn an_update_is_reported_by_a_later_get() {
    for (case, edit) in update_cases() {
        let mgn = prepared().await;
        let id = server_id(0);
        let mut request = edit.clone();
        request["sourceServerID"] = json!(id);

        let (status, written) = mgn
            .call("UpdateLaunchConfigurationDefaults", &request)
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: UpdateLaunchConfigurationDefaults expected 200, got {status} with \
             {written:?}"
        );
        assert_eq!(
            written["sourceServerID"].as_str(),
            Some(id.as_str()),
            "case {case:?}: the answer names the server it is about, got {written:?}"
        );
        assert_eq!(
            written["smallVolumeMaxSize"], edit["smallVolumeMaxSize"],
            "case {case:?}: smallVolumeMaxSize must be the written value, got {written:?}"
        );
        for member in ["smallVolumeConfiguration", "largeVolumeConfiguration"] {
            assert_eq!(
                written[member],
                reported_configuration(&edit, member),
                "case {case:?}: {member} must be the written configuration, and absent when none \
                 of its fields is set, got {written:?}"
            );
        }

        let (status, read_back) = mgn
            .call(
                "GetLaunchConfigurationDefaults",
                &json!({"sourceServerID": id}),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: GetLaunchConfigurationDefaults expected 200, got {status} with \
             {read_back:?}"
        );
        assert_eq!(
            read_back, written,
            "case {case:?}: the get must report what the update wrote, got {read_back:?}"
        );
    }
}

/// A volume configuration the request omits keeps the one the server holds; one it sends
/// replaces that one whole, so a field it leaves out is cleared.
#[tokio::test]
async fn an_omitted_configuration_is_kept_and_a_sent_one_replaces_it() {
    let mgn = prepared().await;
    let id = server_id(0);

    let (_, first) = mgn
        .call(
            "UpdateLaunchConfigurationDefaults",
            &json!({
                "sourceServerID": id,
                "smallVolumeMaxSize": 100,
                "smallVolumeConfiguration": {
                    "volumeType": "gp3",
                    "iops": 3_000,
                    "throughput": 250,
                },
                "largeVolumeConfiguration": {"volumeType": "st1"},
            }),
        )
        .await;

    // Naming neither configuration keeps both.
    let (_, kept) = mgn
        .call(
            "UpdateLaunchConfigurationDefaults",
            &json!({"sourceServerID": id, "smallVolumeMaxSize": 200}),
        )
        .await;
    assert_eq!(
        (
            kept["smallVolumeConfiguration"].clone(),
            kept["largeVolumeConfiguration"].clone()
        ),
        (
            first["smallVolumeConfiguration"].clone(),
            first["largeVolumeConfiguration"].clone()
        ),
        "an update naming no configuration must keep both, got {kept:?}"
    );
    assert_eq!(
        kept["smallVolumeMaxSize"],
        json!(200),
        "the size the update named must be written, got {kept:?}"
    );

    // Sending one replaces it whole: the fields it leaves out are cleared, and the other
    // configuration is untouched.
    let (_, replaced) = mgn
        .call(
            "UpdateLaunchConfigurationDefaults",
            &json!({
                "sourceServerID": id,
                "smallVolumeMaxSize": 200,
                "smallVolumeConfiguration": {"volumeType": "io1", "iops": 4_000},
            }),
        )
        .await;
    assert_eq!(
        replaced["smallVolumeConfiguration"],
        json!({"volumeType": "io1", "iops": 4_000}),
        "a configuration the request sends replaces the stored one whole, got {replaced:?}"
    );
    assert_eq!(
        replaced["largeVolumeConfiguration"], first["largeVolumeConfiguration"],
        "the configuration the request did not name must be untouched, got {replaced:?}"
    );

    // An empty configuration clears every field of it, so nothing is reported.
    let (_, cleared) = mgn
        .call(
            "UpdateLaunchConfigurationDefaults",
            &json!({
                "sourceServerID": id,
                "smallVolumeMaxSize": 200,
                "smallVolumeConfiguration": {},
            }),
        )
        .await;
    assert!(
        cleared["smallVolumeConfiguration"].is_null(),
        "an empty configuration clears every field, so none is reported, got {cleared:?}"
    );

    // And the get agrees with the last write.
    let (_, read_back) = mgn
        .call(
            "GetLaunchConfigurationDefaults",
            &json!({"sourceServerID": id}),
        )
        .await;
    assert_eq!(
        read_back, cleared,
        "the get must report what the last update left, got {read_back:?}"
    );
}

/// A `sourceServerID` the account holds no record of is the modelled not-found on both
/// operations, and an uninitialized account is the modelled refusal.
#[tokio::test]
async fn an_unknown_source_server_and_an_uninitialized_account_are_refused() {
    let mgn = prepared().await;

    // Ids differing in their body characters, inside the modelled `^s-[0-9a-zA-Z]{17}$`.
    for id in [
        "s-00000000000000001",
        "s-zzzzzzzzzzzzzzzzz",
        "s-A1b2C3d4E5f6G7h8I",
    ] {
        let rows: Vec<(&str, Value)> = vec![
            ("GetLaunchConfigurationDefaults", json!({"sourceServerID": id})),
            (
                "UpdateLaunchConfigurationDefaults",
                json!({"sourceServerID": id, "smallVolumeMaxSize": 10}),
            ),
        ];
        for (operation, request) in rows {
            let (status, answer) = mgn.call(operation, &request).await;
            assert_eq!(
                (status, error_code(&answer)),
                (404, "ResourceNotFoundException"),
                "case {operation:?} on {id:?}: expected 404 ResourceNotFoundException, got \
                 {status} with {answer:?}"
            );
            assert_eq!(
                answer["message"].as_str(),
                Some(format!("SourceServer with Id: '{id}' was not found").as_str()),
                "case {operation:?} on {id:?}: the refusal names the kind and the requested id, \
                 got {:?}",
                answer["message"]
            );
        }
    }

    let fresh = Mgn::new();
    // A freshly started emulator has initialized no account, which this asserts, so the
    // account gate's refusal is reachable for the account it serves.
    fresh.withdraw_initialization();
    seed_source_servers(&fresh, 1);
    for operation in [
        "GetLaunchConfigurationDefaults",
        "UpdateLaunchConfigurationDefaults",
    ] {
        let (status, answer) = fresh
            .call(
                operation,
                &json!({"sourceServerID": server_id(0), "smallVolumeMaxSize": 1}),
            )
            .await;
        assert_eq!(
            (status, error_code(&answer)),
            (400, "UninitializedAccountException"),
            "case {operation:?}: expected 400 UninitializedAccountException, got {status} with \
             {answer:?}"
        );
    }
}
