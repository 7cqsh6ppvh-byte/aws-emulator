// SPDX-License-Identifier: CC0-1.0

//! The USER DATA a launch carried, as the GUEST of that instance receives it — driven over the
//! wire the service speaks (`ec2Query`, through the crate's shared [`super::ec2_query`]
//! harness): a launch, and then the instance's own CONSOLE (`GetConsoleOutput`), which is where
//! what the guest's own program read is observable.
//!
//! RULE: **the bytes handed to a launch as "the user data to make available to the instance"
//! (`RunInstancesRequest$UserData`, which travels base64-encoded) are DELIVERED to that
//! instance's guest unchanged — served by its metadata service at `/latest/user-data`, and kept
//! by its init system on the machine's own storage at
//! `/var/lib/cloud/instance/user-data.txt`** — so a program inside the guest reads back exactly
//! what the client sent, whatever form that document is in.
//!
//! Why a client cares: a bootstrap script's whole input is its user data, and the standard way a
//! program inside a machine gets at it is one of those two reads — the init system fetches it
//! from the metadata service, and everything that runs afterwards reads the copy it left. A guest
//! that answers nothing at either leaves a script with no way to see the input it was launched
//! with, and nothing can check that the machine got what the control plane was given.
//!
//! The rows differ along what the rule generalises over: the FORM of the document (a
//! `#cloud-config`, a `#!` script and a `#cloud-boothook`, the three cloud-init runs a program
//! out of), and with it its bytes and its size. Each row asserts the same three readings — the
//! digest of the kept file, its size in bytes, and the digest of what the metadata service
//! serves — against the digest and the length of the very bytes the launch was handed, so a row
//! passes only if the guest holds that document byte for byte.

use std::time::{Duration, Instant};

use base64::Engine as _;
use ec2::state::{ComAmazonawsEc2Amazonec2State as Ec2State, ImageSpec};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use sha2::{Digest as _, Sha256};
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, elements, member};

/// The Region every call here is signed for.
const REGION: &str = "us-west-2";

/// The prefix each line the boot program writes to the console carries, so a probe's answer can
/// be told from everything else the guest wrote.
const MARKER: &str = "UD";

/// How long a case looks for the boot the launch owes, far longer than the span that move is
/// owed after — so the case waits for the CONDITION rather than for a duration.
const DEADLINE: Duration = Duration::from_secs(60);

/// How long one look-again cycle pauses.
const POLL_PAUSE: Duration = Duration::from_millis(50);

/// The metadata service's own address, read from the service that publishes it to its guest
/// rather than written here, with the scheme a documented read names it under.
fn metadata() -> String {
    format!("http://{}", ec2::state::metadata_address())
}

/// A `(key, value)` request parameter.
fn p(key: &str, value: impl Into<String>) -> (String, String) {
    (key.to_string(), value.into())
}

/// One emulator over its own engine with one AMI seeded the way a register operation would store
/// it, answered beside its image id.
fn emulator() -> (MultiServiceRouter, String) {
    let (router, engine) = super::ec2_query::emulator();
    let image_id = {
        let store = engine.state::<Ec2State>();
        let mut guard = store.lock();
        guard.insert_image(ImageSpec {
            name: "al2023-ami-2023.6.20241111.0-kernel-6.1-x86_64".to_string(),
            ..ImageSpec::default()
        })
    };
    (router, image_id)
}

/// The three lines a boot program probes the delivery with: the digest of the file the init
/// system kept, that file's size, and the digest of what the metadata service serves.
fn probes() -> Vec<String> {
    let path = ec2::state::GUEST_USER_DATA_PATH;
    vec![
        format!("echo \"{MARKER} FILE-DIGEST $(sha256sum {path} | cut -c1-64)\" > /dev/console"),
        format!("echo \"{MARKER} FILE-BYTES $(cat {path} | wc -c)\" > /dev/console"),
        format!(
            "echo \"{MARKER} IMDS-DIGEST $(curl -s {}/latest/user-data | sha256sum | cut -c1-64)\" \
             > /dev/console",
            metadata()
        ),
    ]
}

/// The `#cloud-config` document whose every-boot program runs `commands`.
///
/// Each command is written as a single-quoted YAML scalar, because a command carrying `: ` is
/// not a plain scalar — a client writing a header into a boot script quotes it the same way.
fn cloud_config(commands: &[String]) -> String {
    let mut written = String::from("#cloud-config\nbootcmd:\n");
    for command in commands {
        written.push_str("  - '");
        written.push_str(&command.replace('\'', "''"));
        written.push_str("'\n");
    }
    written
}

/// The user-data SCRIPT form, which cloud-init runs once per instance.
fn script(commands: &[String]) -> String {
    let mut written = String::from("#!/bin/bash\n# the bootstrap input of this machine\n");
    for command in commands {
        written.push_str(command);
        written.push('\n');
    }
    written
}

/// The BOOTHOOK form, which cloud-init runs on every boot.
fn boothook(commands: &[String]) -> String {
    let mut written = String::from("#cloud-boothook\n#!/bin/sh\n");
    for command in commands {
        written.push_str(command);
        written.push('\n');
    }
    written
}

/// Launch one instance from `image_id` carrying `user_data`, which the API carries
/// base64-encoded, and answer the instance id.
async fn launch(
    router: &MultiServiceRouter,
    case: &str,
    image_id: &str,
    user_data: &str,
) -> String {
    let params = vec![
        p("ImageId", image_id),
        p("InstanceType", "t3.micro"),
        p("MinCount", "1"),
        p("MaxCount", "1"),
        p(
            "UserData",
            base64::engine::general_purpose::STANDARD.encode(user_data),
        ),
    ];
    let (status, body) = call(router, REGION, "RunInstances", &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: RunInstances must succeed, got {status}: {body}"
    );
    elements(&body, "instanceId")
        .first()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: RunInstances must report an instance: {body}"))
}

/// One instance's console as text.
async fn console(router: &MultiServiceRouter, case: &str, instance_id: &str) -> String {
    let (status, body) = call(
        router,
        REGION,
        "GetConsoleOutput",
        &[p("InstanceId", instance_id), p("Latest", "true")],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetConsoleOutput must succeed, got {status}: {body}"
    );
    let Some(encoded) = member(&body, "output") else {
        return String::new();
    };
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(&encoded)
        .unwrap_or_else(|error| panic!("case {case:?}: output must be base64 ({error})"));
    String::from_utf8(bytes)
        .unwrap_or_else(|error| panic!("case {case:?}: the console text must be UTF-8: {error}"))
}

/// What the guest wrote under `label`, as the console carries it — `None` for a label no line
/// carries, and `Some("")` for a probe that answered nothing.
fn answered(text: &str, label: &str) -> Option<String> {
    let prefix = format!("{MARKER} {label}");
    text.lines()
        .filter_map(|line| line.strip_prefix(prefix.as_str()))
        .map(|rest| rest.trim().to_string())
        .next_back()
}

/// Look at the console again until the boot the launch owes has run this program — the last of
/// its probes having reached the console — and answer that console text.
async fn probed_console(router: &MultiServiceRouter, case: &str, instance_id: &str) -> String {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let text = console(router, case, instance_id).await;
        if answered(&text, "IMDS-DIGEST").is_some() {
            return text;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the guest's boot program to have probed the delivery, got \
             console {text:?}"
        );
        tokio::time::sleep(POLL_PAUSE).await;
    }
}

/// The SHA-256 of `text`, hex, as the digest utility inside the guest writes one.
fn digest(text: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    hex::encode(hasher.finalize())
}

/// RULE: the guest holds the very bytes the launch was handed — at the path the init system
/// keeps them, and at the path its metadata service serves them.
#[tokio::test]
async fn a_guest_receives_the_user_data_its_launch_carried() {
    // (case, the document the launch carries)
    let rows: [(&str, String); 3] = [
        (
            "a cloud-config document, whose bootcmd runs on every boot",
            cloud_config(&probes()),
        ),
        (
            "a user-data script, which cloud-init runs once per instance",
            script(&probes()),
        ),
        (
            "a boothook, the other script form, which runs on every boot",
            boothook(&probes()),
        ),
    ];
    for (case, user_data) in rows {
        let (router, image_id) = emulator();
        let instance = launch(&router, case, &image_id, &user_data).await;
        let text = probed_console(&router, case, &instance).await;
        let expected = digest(&user_data);
        let kept = answered(&text, "FILE-DIGEST").unwrap_or_default();
        assert_eq!(
            kept, expected,
            "case {case:?}: the file the init system kept must digest to the document the launch \
             carried, got {kept:?} (console {text:?})"
        );
        let bytes = answered(&text, "FILE-BYTES").unwrap_or_default();
        assert_eq!(
            bytes,
            user_data.len().to_string(),
            "case {case:?}: that file must hold as many bytes as the launch carried, got \
             {bytes:?} (console {text:?})"
        );
        let served = answered(&text, "IMDS-DIGEST").unwrap_or_default();
        assert_eq!(
            served, expected,
            "case {case:?}: the metadata service must serve the same document, got {served:?} \
             (console {text:?})"
        );
    }
}
