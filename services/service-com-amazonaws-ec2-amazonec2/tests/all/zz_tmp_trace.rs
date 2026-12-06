// SPDX-License-Identifier: CC0-1.0

//! The LOOPBACK leg of a guest's HTTP client, beside the cross-machine leg
//! [`super::guest_fetches_another_machine`] drives: a request a program makes to its OWN machine
//! never leaves it, so no route and no security group decides it.
//!
//! RULE: a fetch of `127.0.0.1` is answered by the server of THAT machine listening there, out
//! of the LIVE tree of the session making the request — so a document a command of the same
//! script just wrote is the document that comes back — and a port nothing of the machine is
//! listening on is the refusal the client reports for a connection it could not make. The rows
//! are the two ways a program addresses its own machine (the loopback address and the name its
//! own `/etc/hosts` publishes for it) and the two outcomes (a port its server listens on and one
//! it does not).

use base64::Engine as _;
use ec2::state::{ComAmazonawsEc2Amazonec2State as Ec2State, ImageSpec, TRANSITION_DELAY};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, element};
use super::wire::param;

/// The Region every call here is signed for.
const REGION: &str = "us-west-2";

/// The marker the machine's own program writes into the document it serves.
const MARKER: &str = "served-over-the-loopback-6a20";

/// The document root the installed server serves out of the machine's own storage, and the port
/// it listens on.
const DOCUMENT_ROOT: &str = "/var/www/html";
const SERVED_PORT: u16 = 80;

/// One instance launched with the program that installs and starts that server.
async fn launch(router: &MultiServiceRouter, image_id: &str) -> String {
    let program = format!(
        "#!/bin/bash\nyum update -y\nyum install -y httpd\nsystemctl start httpd\necho \
         \"{MARKER}\" > {DOCUMENT_ROOT}/index.html\n"
    );
    let (status, body) = call(
        router,
        REGION,
        "RunInstances",
        &[
            param("ImageId", image_id),
            param("InstanceType", "t3.micro"),
            param("MinCount", "1"),
            param("MaxCount", "1"),
            param(
                "UserData",
                &base64::engine::general_purpose::STANDARD.encode(&program),
            ),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "RunInstances must succeed, got {status} with body {body}"
    );
    element(&body, "instanceId")
        .unwrap_or_else(|| panic!("the launch must report its instance: {body}"))
}

/// The rule, over the two addresses a program reaches its own machine by and the two outcomes.
#[tokio::test]
async fn a_guest_fetches_from_its_own_loopback_without_leaving_the_machine() {
    let (router, engine) = super::ec2_query::emulator();
    let image_id = {
        let store = engine.state::<Ec2State>();
        let mut guard = store.lock();
        guard.insert_image(ImageSpec {
            name: "al2023-ami-2023.6.20241111.0-kernel-6.1-x86_64".to_string(),
            ..ImageSpec::default()
        })
    };
    let instance_id = launch(&router, &image_id).await;

    // The guest has to be UP: its own program is what starts the server, and it runs when the
    // machine boots. The condition is looked for again until it holds.
    let give_up = std::time::Instant::now() + TRANSITION_DELAY * 60;
    loop {
        let (status, body) = call(
            &router,
            REGION,
            "DescribeInstances",
            &[param("InstanceId.1", &instance_id)],
        )
        .await;
        assert_eq!(
            status, 200,
            "DescribeInstances must succeed, got {status} with body {body}"
        );
        let serving = {
            let store = engine.state::<Ec2State>();
            let guard = store.lock();
            guard.instance_guest_server_ports(&instance_id)
        };
        if serving.contains(&i32::from(SERVED_PORT)) {
            break;
        }
        assert!(
            std::time::Instant::now() < give_up,
            "the guest's own program never started its server, listening on {serving:?}"
        );
        tokio::time::sleep(TRANSITION_DELAY / 10).await;
    }

    for address in ["127.0.0.1", "localhost"] {
        let run = {
            let store = engine.state::<Ec2State>();
            let mut guard = store.lock();
            guard.run_in_instance_guest(
                &instance_id,
                &[format!(
                    "curl -s -m 8 -w '%{{http_code}}' \
                     http://{address}:{SERVED_PORT}/index.html"
                )],
            )
        };
        let run = run.expect("the running guest performs the script");
        assert_eq!(
            run.status, 0,
            "case {address:?}: the machine's own server answered, so the transfer was made, got \
             {} and {:?}",
            run.status, run.output
        );
        let written = run.output.join("\n");
        assert!(
            written.contains(MARKER) && written.contains("200"),
            "case {address:?}: expected the machine's own document and the server's status, got \
             {written:?}"
        );
    }

    // A port nothing of the machine is listening on: the machine itself refuses the connection,
    // which is the status the client reports for one it could not make.
    let run = {
        let store = engine.state::<Ec2State>();
        let mut guard = store.lock();
        guard.run_in_instance_guest(
            &instance_id,
            &["curl -s -m 8 -w '%{http_code}' http://127.0.0.1:8099/index.html".to_string()],
        )
    };
    let run = run.expect("the running guest performs the script");
    assert_eq!(
        run.status, ::service_common::instance_metadata_service::COULD_NOT_CONNECT,
        "a port nothing listens on must be refused by the machine itself, got {} and {:?}",
        run.status, run.output
    );
    assert_eq!(
        run.output.last().map(String::as_str),
        Some("000"),
        "a transfer that was never answered writes no status of its own, got {:?}",
        run.output
    );

    // And a document the SAME script writes is the document the next fetch in it answers: the
    // request is served out of the live tree of the session making it.
    let run = {
        let store = engine.state::<Ec2State>();
        let mut guard = store.lock();
        guard.run_in_instance_guest(
            &instance_id,
            &[
                format!("echo \"written-by-the-same-script\" > {DOCUMENT_ROOT}/second.html"),
                format!(
                    "curl -s -m 8 http://127.0.0.1:{SERVED_PORT}/second.html"
                ),
            ],
        )
    };
    let run = run.expect("the running guest performs the script");
    assert!(
        run.output
            .iter()
            .any(|line| line.contains("written-by-the-same-script")),
        "expected the document the same script wrote, got {:?}",
        run.output
    );
}
