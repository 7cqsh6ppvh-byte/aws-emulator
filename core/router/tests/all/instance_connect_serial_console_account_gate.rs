// SPDX-License-Identifier: CC0-1.0

//! WHICH account-level serial-console setting an EC2 Instance Connect serial-console push
//! gates on.
//!
//! RULE: the account's EC2 serial-console grant is ONE fact, owned by Amazon EC2 — the
//! setting `EnableSerialConsoleAccess` and `DisableSerialConsoleAccess` move and
//! `GetSerialConsoleAccessStatus` reports — so EC2 Instance Connect's
//! `SendSerialConsoleSSHPublicKey` is decided by the status EC2 reports AT THE TIME OF THE
//! CALL, before anything about the instance is reported: while the account has no grant the
//! push is refused `SerialConsoleAccessDisabledException` whatever instance id it names, and
//! once the account HAS the grant the identical request falls through to the instance
//! decisions (not found for an id EC2 holds no instance under, a served push for a running
//! serial-console-capable one). The setting gates that push only: `SendSSHPublicKey` names no
//! serial console and is unaffected by it.
//!
//! This suite lives beside the router because the rule spans two services: the grant is moved
//! and reported through Amazon EC2's own operations, and read by EC2 Instance Connect, both
//! mounted on the SAME engine. The rows span what the rule generalises over — every way the
//! account's grant can stand when a push arrives (its starting value, granted, granted again,
//! revoked, revoked-then-granted, granted-then-revoked) — crossed with the two instance
//! answers behind the gate, and every row leaves EC2 Instance Connect's own copy of the
//! toggle set to the OPPOSITE of EC2's status, so a push that read a per-crate copy rather
//! than the owner's status cannot pass any row.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_ec2instanceconnect_awsec2instanceconnectservice as ec2ic;

use crate::query_wire::{block_of, element, elements, form_encode};

/// The Region every request below is signed for.
const REGION: &str = "us-east-1";

/// The EC2 API version an ec2Query body carries.
const EC2_API_VERSION: &str = "2016-11-15";

/// The AMI the launch below runs from, in the long form EC2 issues AMI ids in.
const AMI: &str = "ami-0123456789abcdef0";

/// An instance type that runs on the AWS Nitro System, which is what the serial console
/// supports — so a row that reaches the instance decisions is decided by the account's grant
/// rather than by the instance's type.
const NITRO_INSTANCE_TYPE: &str = "m5.large";

/// The `X-Amz-Target` values of EC2 Instance Connect's wire protocol
/// (`AWSEC2InstanceConnectService.<OperationName>`).
const SEND_SERIAL: &str = "AWSEC2InstanceConnectService.SendSerialConsoleSSHPublicKey";
const SEND_SSH: &str = "AWSEC2InstanceConnectService.SendSSHPublicKey";

/// The OS user every `SendSSHPublicKey` below names.
const OS_USER: &str = "ec2-user";

/// A well-formed instance id (`^i-[a-f0-9]+$`, 10..32 characters) that no launch below
/// creates, so EC2 holds no instance under it: the id that tells the account gate from the
/// instance lookup behind it.
const UNLAUNCHED_INSTANCE_ID: &str = "i-0a1b2c3d4e5f6a7b8";

/// The message AWS words `EC2InstanceNotFoundException` with: fixed text, no variable part.
const NOT_FOUND_MESSAGE: &str = "Instance not found.";

/// The EC2 actions that move the account's grant.
const GRANT_ACTION: &str = "EnableSerialConsoleAccess";
const REVOKE_ACTION: &str = "DisableSerialConsoleAccess";

/// The error codes the two sides of the gate answer with.
const ACCESS_DISABLED_CODE: &str = "SerialConsoleAccessDisabledException";
const NOT_FOUND_CODE: &str = "EC2InstanceNotFoundException";

/// The status EC2 Instance Connect puts on every client error, whatever `@httpError` the
/// modelled shape carries
/// (`service_com_amazonaws_ec2instanceconnect_awsec2instanceconnectservice::scaffolded::client_error_status`,
/// which owns that mapping for the whole service and documents the recorded wire answers it
/// comes from).
const CLIENT_ERROR_STATUS: u16 = 400;

/// How long a poll waits for a condition (a launched instance reaching `running`, EC2
/// reporting a grant it was just moved). Generous by design: it is a deadline, not a
/// measurement, and nothing below asserts how long anything took.
const CONVERGENCE_BUDGET: Duration = Duration::from_secs(60);

/// How long a poll waits between two reads.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// One emulator over one shared engine: EC2 Instance Connect and the Amazon EC2 that owns
/// both the instances and the account's serial-console grant.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(ec2ic::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    (router, engine)
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`, which is what
/// routes the request and which Region it is served in; the signature is never checked.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}\
         /aws4_request, SignedHeaders=host, Signature=0000"
    )
}

/// POST one ec2Query action that must succeed, answered with its XML body.
async fn ec2(
    router: &MultiServiceRouter,
    case: &str,
    action: &str,
    params: &[(&str, &str)],
) -> String {
    let mut body = format!("Action={action}&Version={EC2_API_VERSION}");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("ec2.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("ec2"))
        .body(Bytes::from(body))
        .expect("a well-formed ec2Query request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let answered = String::from_utf8_lossy(response.body()).to_string();
    assert_eq!(
        status, 200,
        "case {case:?}: EC2 {action} must succeed, got {status} with {answered}"
    );
    answered
}

/// One EC2 Instance Connect call: `POST /` with an `X-Amz-Target` and an awsJson1_1 body.
async fn connect(router: &MultiServiceRouter, target: &str, body: &Value) -> (u16, Value) {
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header(
            "host",
            format!("ec2-instance-connect.{REGION}.amazonaws.com"),
        )
        .header("content-type", "application/x-amz-json-1.1")
        .header("x-amz-target", target)
        .header("authorization", authorization("ec2-instance-connect"))
        .body(Bytes::from(
            serde_json::to_vec(body).expect("the test body serializes"),
        ))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let parsed: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, parsed)
}

/// The error code an awsJson1_1 error envelope carries in `__type`, or `""` for a success.
fn error_code(body: &Value) -> String {
    body.get("__type")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .rsplit('#')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The `Message` of an error body, or `""` for a success.
fn message(body: &Value) -> String {
    body.get("Message")
        .or_else(|| body.get("message"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Key material satisfying the modelled `SSHPublicKey` length (80..4096); `tag` makes each one
/// distinct, so a key read back out of state is the key that call pushed.
fn ssh_key(tag: &str) -> String {
    format!("ssh-ed25519 {} {tag}@emulator", "A".repeat(80))
}

/// The refusal AWS words for an account with no serial-console grant: fixed text, with the
/// account the call was made under as its only variable part.
fn access_disabled_message() -> String {
    format!(
        "The account ({}) is not authorized to use the EC2 Serial Console. To authorize the \
         account, run the EnableSerialConsoleAccess API.",
        ::engine::emulator_account_id()
    )
}

/// EC2 Instance Connect's own store in the shared engine — reached exactly as a handler
/// reaches it.
fn connect_store(
    engine: &Arc<engine::InMemoryEngine>,
) -> engine::ServiceState<
    ec2ic::state::ComAmazonawsEc2instanceconnectAwsec2instanceconnectserviceState,
> {
    ec2ic::state::service_state(&**engine).expect("the service state must be reachable")
}

/// Launch one Nitro instance through EC2's own `RunInstances`, wait for the lifecycle state a
/// push is served in, and answer its id.
async fn launch_running_instance(router: &MultiServiceRouter, case: &str) -> String {
    let launched = ec2(
        router,
        case,
        "RunInstances",
        &[
            ("ImageId", AMI),
            ("InstanceType", NITRO_INSTANCE_TYPE),
            ("MinCount", "1"),
            ("MaxCount", "1"),
        ],
    )
    .await;
    let instance_id = element(&launched, "instanceId");
    let deadline = Instant::now() + CONVERGENCE_BUDGET;
    loop {
        let described = ec2(
            router,
            case,
            "DescribeInstances",
            &[("InstanceId.1", instance_id.as_str())],
        )
        .await;
        let state_block = block_of(&described, "instanceState").unwrap_or_default();
        let names = elements(state_block, "name");
        if names.iter().any(|name| name == "running") {
            return instance_id;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: EC2 must report {instance_id} running, got {names:?} in {described}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// Poll EC2's own `GetSerialConsoleAccessStatus` until it reports `expected`, which is the
/// grant the account holds once the row's toggles have been run. The CONDITION ends the wait.
async fn poll_until_access_is(router: &MultiServiceRouter, case: &str, expected: bool) {
    let deadline = Instant::now() + CONVERGENCE_BUDGET;
    loop {
        let reported = ec2(router, case, "GetSerialConsoleAccessStatus", &[]).await;
        let enabled = element(&reported, "serialConsoleAccessEnabled");
        if enabled == expected.to_string() {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: EC2 must report serialConsoleAccessEnabled {expected}, got \
             {enabled:?} in {reported}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One row: the account-level toggles EC2 is asked to run before this row's pushes, and the
/// grant the account holds afterwards.
struct Row {
    case: &'static str,
    /// EC2 actions run in order before the pushes, newest last. The empty list is the
    /// account's own starting value, where nothing has been granted yet.
    toggles: &'static [&'static str],
    /// Whether the account then has serial-console access.
    access_granted: bool,
}

#[tokio::test]
async fn the_serial_console_push_gates_on_the_account_grant_amazon_ec2_reports() {
    let rows = [
        Row {
            case: "the account's starting value, with no grant ever asked for",
            toggles: &[],
            access_granted: false,
        },
        Row {
            case: "after EnableSerialConsoleAccess",
            toggles: &[GRANT_ACTION],
            access_granted: true,
        },
        Row {
            case: "after a second EnableSerialConsoleAccess over a granted account",
            toggles: &[GRANT_ACTION],
            access_granted: true,
        },
        Row {
            case: "after DisableSerialConsoleAccess revokes the grant again",
            toggles: &[REVOKE_ACTION],
            access_granted: false,
        },
        Row {
            case: "after a revoke and a grant in the same row",
            toggles: &[REVOKE_ACTION, GRANT_ACTION],
            access_granted: true,
        },
        Row {
            case: "after a grant and a revoke in the same row",
            toggles: &[GRANT_ACTION, REVOKE_ACTION],
            access_granted: false,
        },
    ];

    let (router, engine) = emulator();
    let store = connect_store(&engine);
    let instance_id = launch_running_instance(&router, "the instance every row pushes at").await;

    for row in &rows {
        let case = row.case;

        for toggle in row.toggles {
            let answered = ec2(&router, case, toggle, &[]).await;
            let reported = element(&answered, "serialConsoleAccessEnabled");
            // Each toggle answers the grant IT leaves behind, whatever the account held
            // before it: a grant from `EnableSerialConsoleAccess`, none from
            // `DisableSerialConsoleAccess`.
            let left_behind = *toggle == GRANT_ACTION;
            assert_eq!(
                reported,
                left_behind.to_string(),
                "case {case:?}: EC2 {toggle} must answer with the grant it leaves behind, got \
                 {reported:?} in {answered}"
            );
        }
        poll_until_access_is(&router, case, row.access_granted).await;

        // EC2 Instance Connect's own copy of the toggle is left at the OPPOSITE of what EC2
        // reports: a push decided by a per-crate copy rather than by the owner's status
        // answers the other side of the gate in every row below.
        store.lock().serial_console_access_enabled = !row.access_granted;

        // The id EC2 holds no instance under separates the account gate from the instance
        // lookup behind it: refused for the ACCOUNT while there is no grant, and not found
        // once there is one — the identical request either way.
        let (unknown_status, unknown_body) = connect(
            &router,
            SEND_SERIAL,
            &json!({
                "InstanceId": UNLAUNCHED_INSTANCE_ID,
                "SerialPort": ec2ic::state::SERIAL_CONSOLE_PORT,
                "SSHPublicKey": ssh_key("serial-unknown"),
            }),
        )
        .await;
        let (expected_code, expected_message) = if row.access_granted {
            (NOT_FOUND_CODE, NOT_FOUND_MESSAGE.to_string())
        } else {
            (ACCESS_DISABLED_CODE, access_disabled_message())
        };
        assert_eq!(
            error_code(&unknown_body),
            expected_code,
            "case {case:?}: a serial-console push for an id EC2 holds no instance under must \
             answer {expected_code}, got {unknown_status} {unknown_body}"
        );
        assert_eq!(
            message(&unknown_body),
            expected_message,
            "case {case:?}: the refusal must carry the message AWS words it with, got \
             {unknown_body}"
        );
        assert_eq!(
            unknown_status, CLIENT_ERROR_STATUS,
            "case {case:?}: the refusal must carry the status this service puts on a client \
             error, got {unknown_status} {unknown_body}"
        );

        // ... and the running, serial-console-capable instance EC2 really holds: refused for
        // the account while there is no grant, served once there is one.
        let serial_material = ssh_key(case);
        let (status, body) = connect(
            &router,
            SEND_SERIAL,
            &json!({
                "InstanceId": instance_id,
                "SerialPort": ec2ic::state::SERIAL_CONSOLE_PORT,
                "SSHPublicKey": serial_material,
            }),
        )
        .await;
        if row.access_granted {
            assert_eq!(
                status, 200,
                "case {case:?}: a granted account's serial-console push must be served, got \
                 {status} {body}"
            );
            assert_eq!(
                body.get("Success").and_then(Value::as_bool),
                Some(true),
                "case {case:?}: a served serial-console push must answer Success true, got {body}"
            );
            // The success is backed by the key really stored against that instance and port.
            let now = Instant::now();
            let stored = store
                .lock()
                .active_serial_console_key(&instance_id, ec2ic::state::SERIAL_CONSOLE_PORT, now)
                .map(|pushed| pushed.public_key.clone());
            assert_eq!(
                stored.as_deref(),
                Some(serial_material.as_str()),
                "case {case:?}: the pushed serial-console key must be readable from state, got \
                 {stored:?}"
            );
        } else {
            assert_eq!(
                error_code(&body),
                ACCESS_DISABLED_CODE,
                "case {case:?}: an account with no grant must be refused {ACCESS_DISABLED_CODE} \
                 even for an instance EC2 holds, got {status} {body}"
            );
            assert_eq!(
                message(&body),
                access_disabled_message(),
                "case {case:?}: the refusal must carry the message AWS words it with, got {body}"
            );
            assert_eq!(
                status, CLIENT_ERROR_STATUS,
                "case {case:?}: the refusal must carry the status this service puts on a client \
                 error, got {status} {body}"
            );
        }

        // The account-level serial-console grant gates the SERIAL-CONSOLE push only: a plain
        // `SendSSHPublicKey` names no serial console, so it is served in every row.
        let ssh_material = ssh_key("ssh");
        let (ssh_status, ssh_body) = connect(
            &router,
            SEND_SSH,
            &json!({
                "InstanceId": instance_id,
                "InstanceOSUser": OS_USER,
                "SSHPublicKey": ssh_material,
            }),
        )
        .await;
        assert_eq!(
            (ssh_status, ssh_body.get("Success").and_then(Value::as_bool)),
            (200, Some(true)),
            "case {case:?}: SendSSHPublicKey is not gated by the account's serial-console \
             grant, got {ssh_status} {ssh_body}"
        );
    }
}
