// SPDX-License-Identifier: CC0-1.0

//! End-to-end HTTP tests for `AssumeFleetRoleForWorker`.
//!
//! The rules under test:
//!
//! * what the call vends is a SESSION of the FLEET's own `roleArn`: the access key id it
//!   answers with names a session of that role in the account's session registry — the very
//!   record every service resolves a temporary credential's principal through — whose ARN is
//!   the assumed-role ARN of that role, so a call made with the credential speaks for the
//!   fleet role and not for the account;
//! * every worker the fleet holds is vended that role whatever `WorkerStatus` it carries:
//!   the fleet role is what the agent talks to the service with at every point of its life;
//! * the worker is reached only through its own fleet and that fleet only through its own
//!   farm, so each level the request names and this emulator does not hold is a 404 naming
//!   that level — a worker of another fleet and a worker already deleted included;
//! * `credentials` is `@required` on this response, so a success always carries all four of
//!   the modelled members;
//! * an id outside the pattern its shape declares is refused before any handler runs, in
//!   this service's own words — `Total <n> validation error found` followed by the member
//!   and the regular expression — rather than in the sentence the framework states for
//!   every other service.
//!
//! Every call goes through the same front door a client uses — the shared [`Emulator`]
//! harness of this test target — so routing, deserialization, constraint validation, the
//! handler and serialization all run. The minted session is read back out of the account's
//! session registry in the emulator's own engine, which is the store a later signed request
//! is resolved against.

use serde_json::{json, Value};
use service_com_amazonaws_sts_awssecuritytokenservicev20110615::state as sts_state;

use crate::delete_worker::{delete_worker, worker_in_status, WORKER_STATUSES};
use crate::farm_queue_job::{absent_id, error_code, string_at, Emulator};
use crate::fleet::{create_fleet_path, customer_managed};
use crate::worker::create_worker;

fn fleet_roles_path(farm_id: &str, fleet_id: &str, worker_id: &str) -> String {
    format!("/2023-10-12/farms/{farm_id}/fleets/{fleet_id}/workers/{worker_id}/fleet-roles")
}

/// Create a fleet under `farm_id` carrying `role_arn`, and return its id.
///
/// The suites beside this one create a fleet with the target's one `ROLE_ARN`; the rule here
/// is about WHICH role is vended, so this suite is the one that chooses it.
async fn create_fleet_with_role(
    emulator: &Emulator,
    farm_id: &str,
    display_name: &str,
    role_arn: &str,
) -> String {
    let (status, body) = emulator
        .post(
            &create_fleet_path(farm_id),
            json!({
                "displayName": display_name,
                "roleArn": role_arn,
                "maxWorkerCount": 16,
                "configuration": customer_managed("LINUX", "x86_64", json!({})),
            }),
        )
        .await;
    assert_eq!(
        status, 200,
        "CreateFleet {display_name:?}: expected 200, got {status} with {body}"
    );
    string_at(&body, "fleetId")
}

/// Register a worker with `fleet_id` and return its id.
async fn register_worker(emulator: &Emulator, farm_id: &str, fleet_id: &str, case: &str) -> String {
    let (status, created) = create_worker(emulator, farm_id, fleet_id, json!({}), None).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected CreateWorker to answer 200, got {status} with {created}"
    );
    string_at(&created, "workerId")
}

/// The `credentials` member of a successful answer, held to carrying every member the
/// modelled `AwsCredentials` declares (`smithy_query(query="shape", shape="AwsCredentials")`:
/// `accessKeyId`, `secretAccessKey`, `sessionToken` and `expiration`, all `@required`).
fn credentials(case: &str, body: &Value) -> Value {
    let credentials = body
        .get("credentials")
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected credentials in {body}"));
    for member in ["accessKeyId", "secretAccessKey", "sessionToken", "expiration"] {
        assert!(
            credentials.get(member).is_some(),
            "case {case:?}: expected {member} in the vended credentials {credentials}"
        );
    }
    credentials
}

/// The identity the account's session registry resolves `access_key_id` to — the record a
/// later request signed with the credential is resolved against.
fn session_identity(
    case: &str,
    emulator: &Emulator,
    access_key_id: &str,
) -> (String, Option<String>) {
    let registry = sts_state::service_state(emulator.engine())
        .expect("the account's session registry lives in this emulator's engine");
    let held = registry.lock();
    let session = held
        .session(access_key_id)
        .unwrap_or_else(|| panic!("case {case:?}: no session is held for {access_key_id}"));
    (session.identity.arn.clone(), session.role_arn.clone())
}

#[tokio::test]
async fn a_vended_credential_is_a_session_of_the_fleets_own_role() {
    // The rule: the credentials are a session of the fleet's `roleArn`, so the access key id
    // they carry names a session of THAT role whose ARN is the assumed-role ARN of it, named
    // after the worker that asked. The rows differ along the form of the role ARN the fleet
    // carries — the account it names, whether the role sits under an IAM path, and the
    // symbols its name uses — each of which the modelled `IamRoleArn` pattern admits
    // (`smithy_query(query="shape", shape="IamRoleArn")`:
    // `^arn:(aws[a-zA-Z-]*):iam::\d{12}:role(/[!-.0-~]+)*/[\w+=,.@-]+$`).
    let cases = [
        (
            "a role at the account root",
            "arn:aws:iam::111122223333:role/DeadlineFleet",
            "DeadlineFleet",
        ),
        (
            "a role under a path",
            "arn:aws:iam::444455556666:role/service-role/deadline/FleetRole",
            "FleetRole",
        ),
        (
            "a role name using the symbols the pattern admits",
            "arn:aws-us-gov:iam::777788889999:role/fleet+role=1.2@render-eu",
            "fleet+role=1.2@render-eu",
        ),
    ];

    for (case, role_arn, role_name) in cases {
        let emulator = Emulator::new();
        let farm_id = emulator.farm(case).await;
        let fleet_id = create_fleet_with_role(&emulator, &farm_id, case, role_arn).await;
        let worker_id = register_worker(&emulator, &farm_id, &fleet_id, case).await;

        let (status, body) = emulator
            .get(&fleet_roles_path(&farm_id, &fleet_id, &worker_id))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected the fleet role to be vended, got {status} with {body}"
        );
        let vended = credentials(case, &body);
        let access_key_id = string_at(&vended, "accessKeyId");
        assert_ne!(
            access_key_id,
            string_at(&vended, "secretAccessKey"),
            "case {case:?}: expected the vended secret to differ from the access key id, got \
             {vended}"
        );

        let (session_arn, session_role) = session_identity(case, &emulator, &access_key_id);
        let expected_arn = format!(
            "arn:aws:sts::{}:assumed-role/{role_name}/{worker_id}",
            role_arn
                .split(':')
                .nth(4)
                .expect("an IAM role ARN carries an account field")
        );
        assert_eq!(
            session_arn, expected_arn,
            "case {case:?}: expected the credential to speak for {expected_arn}, got \
             {session_arn}"
        );
        assert_eq!(
            session_role.as_deref(),
            Some(role_arn),
            "case {case:?}: expected the session to be recorded for {role_arn}, got \
             {session_role:?}"
        );

        // Two calls are two sessions: a vend mints its own credential rather than handing
        // back one it minted before.
        let (status, again) = emulator
            .get(&fleet_roles_path(&farm_id, &fleet_id, &worker_id))
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected a second vend to succeed, got {status} with {again}"
        );
        let second = string_at(&credentials(case, &again), "accessKeyId");
        assert_ne!(
            second, access_key_id,
            "case {case:?}: expected a credential of its own per vend, got {access_key_id} \
             twice"
        );
    }
}

#[tokio::test]
async fn the_fleet_role_is_vended_in_every_status_a_worker_can_carry() {
    // The rule: the fleet role is what a worker signs its own calls to this service as at
    // every point of its life, so the status it carries gates nothing. The rows span the
    // whole modelled `WorkerStatus` catalog — the shared table of this test target, which is
    // held to the model's own value list by the suite that owns it.
    let emulator = Emulator::new();
    let farm_id = emulator.farm("fleet roles per status").await;
    let role_arn = "arn:aws:iam::111122223333:role/DeadlineFleetPerStatus";
    let fleet_id = create_fleet_with_role(&emulator, &farm_id, "per status", role_arn).await;

    for (status_value, _) in WORKER_STATUSES {
        let worker_id = worker_in_status(&emulator, &farm_id, &fleet_id, status_value).await;
        let (status, body) = emulator
            .get(&fleet_roles_path(&farm_id, &fleet_id, &worker_id))
            .await;
        assert_eq!(
            status, 200,
            "case {status_value:?}: expected the fleet role to be vended, got {status} with \
             {body}"
        );
        let access_key_id = string_at(&credentials(status_value, &body), "accessKeyId");
        let (session_arn, _) = session_identity(status_value, &emulator, &access_key_id);
        let expected_arn =
            format!("arn:aws:sts::111122223333:assumed-role/DeadlineFleetPerStatus/{worker_id}");
        assert_eq!(
            session_arn, expected_arn,
            "case {status_value:?}: expected the credential to speak for {expected_arn}, got \
             {session_arn}"
        );
    }
}

#[tokio::test]
async fn a_level_this_emulator_does_not_hold_is_a_404_naming_that_level() {
    // The rule: the worker is reached only through its own fleet and that fleet only through
    // its own farm, so each level the request names and this emulator does not hold is a 404
    // naming that level. The rows differ along WHICH level is absent, and include the two
    // ways a well-formed worker id resolves to nothing under the fleet asked about: a worker
    // the fleet never had (it belongs to another fleet of the same farm) and one the fleet
    // has let go of.
    let emulator = Emulator::new();
    let farm_id = emulator.farm("absent").await;
    let role_arn = "arn:aws:iam::111122223333:role/DeadlineFleetAbsent";
    let fleet_id = create_fleet_with_role(&emulator, &farm_id, "asked about", role_arn).await;
    let other_fleet_id = create_fleet_with_role(&emulator, &farm_id, "the other one", role_arn).await;
    let worker_id = register_worker(&emulator, &farm_id, &fleet_id, "present").await;
    let other_worker_id =
        register_worker(&emulator, &farm_id, &other_fleet_id, "another fleet's").await;
    let gone_worker_id = register_worker(&emulator, &farm_id, &fleet_id, "deleted").await;
    let (status, deleted) = delete_worker(&emulator, &farm_id, &fleet_id, &gone_worker_id).await;
    assert_eq!(
        status, 200,
        "the arranged delete: expected 200, got {status} with {deleted}"
    );

    let absent_farm = absent_id("farm", &"a".repeat(32));
    let absent_fleet = absent_id("fleet", &"b".repeat(32));
    let absent_worker = absent_id("worker", &"c".repeat(32));
    // Each row carries the id it expects the refusal to name, because the ids of the
    // resources this suite CREATED are minted per run: which level a row made absent is the
    // row's own fact, not something to recover from the text of a generated id.
    let cases = [
        (
            "an absent farm",
            absent_farm.clone(),
            fleet_id.clone(),
            worker_id.clone(),
            absent_farm.clone(),
        ),
        (
            "an absent fleet",
            farm_id.clone(),
            absent_fleet.clone(),
            worker_id.clone(),
            absent_fleet.clone(),
        ),
        (
            "an absent worker",
            farm_id.clone(),
            fleet_id.clone(),
            absent_worker.clone(),
            absent_worker.clone(),
        ),
        (
            "a worker the fleet never had",
            farm_id.clone(),
            fleet_id.clone(),
            other_worker_id.clone(),
            other_worker_id.clone(),
        ),
        (
            "a worker the fleet has let go of",
            farm_id.clone(),
            fleet_id.clone(),
            gone_worker_id.clone(),
            gone_worker_id.clone(),
        ),
    ];

    for (case, farm, fleet, worker, absent) in cases {
        let (status, body) = emulator.get(&fleet_roles_path(&farm, &fleet, &worker)).await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (404, "ResourceNotFoundException"),
            "case {case:?}: expected a 404 naming the absent level, got {status} with {body}"
        );
        assert_eq!(
            body.get("resourceId").and_then(Value::as_str),
            Some(absent.as_str()),
            "case {case:?}: expected the refusal to name {absent}, got {body}"
        );
    }

    // The refusals vended nothing and wrote nothing: the worker the fleet does hold is still
    // vended its role.
    let (status, body) = emulator
        .get(&fleet_roles_path(&farm_id, &fleet_id, &worker_id))
        .await;
    assert_eq!(
        status, 200,
        "after the refusals: expected the held worker to still be vended the fleet role, got \
         {status} with {body}"
    );
    credentials("after the refusals", &body);
}

#[tokio::test]
async fn a_malformed_resource_id_is_refused_in_this_services_own_words() {
    // The rule: an id this service does not hold a pattern-matching value for is refused
    // before any handler runs, and this service states that refusal as
    // `Total <n> validation error found` followed by the member and the regular expression
    // its shape declares — not in the sentence the framework states for every other service,
    // and without echoing the value sent. The rows differ along WHICH id of the path is
    // malformed (each a different shape and pattern) and along HOW it breaks that pattern:
    // the prefix of another resource, too few and too many hex characters, a character
    // outside the hex alphabet, and nothing after the prefix at all.
    let emulator = Emulator::new();
    let farm_id = emulator.farm("malformed").await;
    let role_arn = "arn:aws:iam::111122223333:role/DeadlineFleetMalformed";
    let fleet_id = create_fleet_with_role(&emulator, &farm_id, "malformed", role_arn).await;
    let worker_id = register_worker(&emulator, &farm_id, &fleet_id, "malformed").await;

    // The three patterns under test, each from `smithy_query(query="operation",
    // operation="AssumeFleetRoleForWorker")`: `farmId` is `^farm-[0-9a-f]{32}$`, `fleetId`
    // `^fleet-[0-9a-f]{32}$` and `workerId` `^worker-[0-9a-f]{32}$`.
    let worker_pattern = "^worker-[0-9a-f]{32}$";
    let cases: Vec<(&str, String, String, String, &str, &str)> = vec![
        (
            "another resource's prefix",
            farm_id.clone(),
            fleet_id.clone(),
            format!("fleet-{}", "a".repeat(32)),
            "workerId",
            worker_pattern,
        ),
        (
            "too few hex characters",
            farm_id.clone(),
            fleet_id.clone(),
            format!("worker-{}", "a".repeat(31)),
            "workerId",
            worker_pattern,
        ),
        (
            "too many hex characters",
            farm_id.clone(),
            fleet_id.clone(),
            format!("worker-{}", "a".repeat(33)),
            "workerId",
            worker_pattern,
        ),
        (
            "a character outside the hex alphabet",
            farm_id.clone(),
            fleet_id.clone(),
            format!("worker-{}", "g".repeat(32)),
            "workerId",
            worker_pattern,
        ),
        (
            "nothing after the prefix",
            farm_id.clone(),
            fleet_id.clone(),
            "worker-".to_string(),
            "workerId",
            worker_pattern,
        ),
        (
            "a malformed farm id",
            format!("farm-{}", "z".repeat(32)),
            fleet_id.clone(),
            worker_id.clone(),
            "farmId",
            "^farm-[0-9a-f]{32}$",
        ),
        (
            "a malformed fleet id",
            farm_id.clone(),
            format!("fleet-{}", "A".repeat(32)),
            worker_id.clone(),
            "fleetId",
            "^fleet-[0-9a-f]{32}$",
        ),
    ];

    for (case, farm, fleet, worker, member, pattern) in cases {
        let (status, body) = emulator
            .get(&fleet_roles_path(&farm, &fleet, &worker))
            .await;
        assert_eq!(
            (status, error_code(&body).as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected the malformed id to be refused, got {status} with {body}"
        );
        let expected =
            format!("Total 1 validation error found\n {member}\n string does not match regex \"{pattern}\"");
        assert_eq!(
            body.get("message").and_then(Value::as_str),
            Some(expected.as_str()),
            "case {case:?}: expected the refusal to read {expected:?}, got {body}"
        );
        assert_eq!(
            body.get("credentials"),
            None,
            "case {case:?}: expected no credentials in a refusal, got {body}"
        );
    }
}
