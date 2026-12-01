// SPDX-License-Identifier: CC0-1.0

//! What an instance's own boot program RECORDS with the AWS CLI: the tags it puts on its own
//! machine.
//!
//! RULE: a guest performs the `aws ec2 create-tags` its own program runs, as the role its
//! instance profile carries, so the tags that call names are on the resources it named and a
//! client reads them back through `DescribeInstances` — and a machine that runs as no instance
//! profile holds no credential to sign such a call with, so it makes none and the resource it
//! named stays untagged.
//!
//! That is how a boot program's own findings become observable to a client at all: the console
//! carries what it wrote, and a tag carries what it computed, in a member a client can read and
//! filter on.
//!
//! The rows differ along what the rule generalises over: how many tags one call names, whether
//! the value is a literal of the program or a word the program computed inside the machine (its
//! own instance id, read from its metadata service), and whether the machine holds a credential
//! at all.

use std::sync::Arc;
use std::time::{Duration, Instant};

use ec2::state::{ComAmazonawsEc2Amazonec2State as Ec2State, ImageSpec};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use service_com_amazonaws_iam_awsidentitymanagementv20100508 as iam;
use service_com_amazonaws_sts_awssecuritytokenservicev20110615 as sts;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, elements, query_call_as};

/// The Region every call here is signed for.
const REGION: &str = "us-west-2";

/// The IAM API version a client sends in an awsQuery body.
const IAM_API_VERSION: &str = "2010-05-08";

/// The access key id the fixtures are provisioned under: the account's own published
/// credential.
const ACCOUNT_KEY_ID: &str = "AKIAIOSFODNN7EXAMPLE";

/// The trust policy a role an instance runs as carries ("the IAM role … must trust the Amazon
/// EC2 service to assume it").
const EC2_TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"ec2.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// The image every launch names, whose name leaves the launch's `HttpTokens` optional — so the
/// metadata read the boot program makes is answered without a session token.
const IMAGE_NAME: &str = "al2023-ami-2023.6.20241111.0-kernel-6.1-x86_64";

/// How long a case waits for the tags its program writes, and how often it looks. Generous on
/// purpose — many times the span a launch owes its boot — so the case does not depend on how
/// fast the host runs.
const DEADLINE: Duration = Duration::from_secs(120);
const POLL: Duration = Duration::from_millis(25);

/// The emulator the cases drive: EC2 beside IAM and the token service on ONE shared engine, so
/// the profile a case creates is the record the launch resolves.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(ec2::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(iam::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(sts::EmulatedService::new(Arc::clone(&engine)));
    (router, engine)
}

/// One IAM call made by the account's own published credential, whose body must be served.
async fn iam_call(router: &MultiServiceRouter, case: &str, action: &str, params: &[(&str, &str)]) {
    let (status, body) = query_call_as(
        router,
        REGION,
        "iam",
        IAM_API_VERSION,
        ACCOUNT_KEY_ID,
        action,
        params,
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: IAM {action} must be served, got {status}: {body}"
    );
}

/// Create the role and the instance profile a launch names, bound to each other — the chain a
/// client provisions before it launches an instance that runs as a profile.
async fn held_profile(router: &MultiServiceRouter, case: &str, name: &str) {
    iam_call(
        router,
        case,
        "CreateRole",
        &[
            ("RoleName", name),
            ("AssumeRolePolicyDocument", EC2_TRUST_POLICY),
        ],
    )
    .await;
    iam_call(
        router,
        case,
        "CreateInstanceProfile",
        &[("InstanceProfileName", name)],
    )
    .await;
    iam_call(
        router,
        case,
        "AddRoleToInstanceProfile",
        &[("InstanceProfileName", name), ("RoleName", name)],
    )
    .await;
}

/// The image the launches name, seeded in the account's catalog.
fn image(engine: &Arc<engine::InMemoryEngine>) -> String {
    let store = engine.state::<Ec2State>();
    let mut guard = store.lock();
    guard.insert_image(ImageSpec {
        name: IMAGE_NAME.to_string(),
        ..ImageSpec::default()
    })
}

/// Launch one instance carrying `user_data` as its own boot program, running as the instance
/// profile `profile_name` when the case names one, and answer the id EC2 minted.
async fn launch(
    router: &MultiServiceRouter,
    case: &str,
    image_id: &str,
    profile_name: Option<&str>,
    user_data: &str,
) -> String {
    let mut params = vec![
        ("ImageId".to_string(), image_id.to_string()),
        ("InstanceType".to_string(), "t3.micro".to_string()),
        ("MinCount".to_string(), "1".to_string()),
        ("MaxCount".to_string(), "1".to_string()),
        (
            "UserData".to_string(),
            ::aws_smithy_types::base64::encode(user_data),
        ),
    ];
    if let Some(profile_name) = profile_name {
        params.push((
            "IamInstanceProfile.Name".to_string(),
            profile_name.to_string(),
        ));
    }
    let (status, body) = call(router, REGION, "RunInstances", &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: RunInstances must be served, got {status}: {body}"
    );
    elements(&body, "instanceId")
        .first()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: RunInstances reported no instance: {body}"))
}

/// The tags `DescribeInstances` reports for `instance_id`, as `(key, value)` pairs.
async fn described_tags(
    router: &MultiServiceRouter,
    case: &str,
    instance_id: &str,
) -> Vec<(String, String)> {
    let (status, body) = call(
        router,
        REGION,
        "DescribeInstances",
        &[("InstanceId.1".to_string(), instance_id.to_string())],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: DescribeInstances must be served, got {status}: {body}"
    );
    let keys = elements(&body, "key");
    let values = elements(&body, "value");
    keys.into_iter().zip(values).collect()
}

/// Poll `DescribeInstances` until the instance carries `wanted` tag keys, and answer the tags it
/// then has — the write the boot its launch owes the clock performs, which any describe
/// materialises.
async fn tags_once_written(
    router: &MultiServiceRouter,
    case: &str,
    instance_id: &str,
    wanted: usize,
) -> Vec<(String, String)> {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let tags = described_tags(router, case, instance_id).await;
        if tags.len() >= wanted {
            return tags;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the guest never wrote {wanted} tag(s); it wrote {tags:?}"
        );
        ::tokio::time::sleep(POLL).await;
    }
}

/// Wait until the guest of `instance_id` has come up, whatever it then wrote.
async fn booted(
    router: &MultiServiceRouter,
    engine: &Arc<engine::InMemoryEngine>,
    case: &str,
    instance_id: &str,
) {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let (status, body) = call(
            router,
            REGION,
            "DescribeInstances",
            &[("InstanceId.1".to_string(), instance_id.to_string())],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: DescribeInstances must be served, got {status}: {body}"
        );
        let up = {
            let store = engine.state::<Ec2State>();
            let guard = store.lock();
            guard.instance_guest_is_up(instance_id)
        };
        if up {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the guest of {instance_id} never came up"
        );
        ::tokio::time::sleep(POLL).await;
    }
}

/// RULE: a guest performs the `aws ec2 create-tags` its own program runs, as the role its
/// instance profile carries, so the tags it named are on its machine.
#[tokio::test]
async fn a_guest_tags_its_own_machine_with_what_its_program_computed() {
    /// One boot program and the tags it must leave on the machine that ran it.
    struct Row {
        case: &'static str,
        /// The lines the program writes after reading its own id from its metadata service.
        tags_written: &'static str,
        /// The keys the machine must then carry, with the value for each — `None` where the
        /// value is the instance's OWN id, which the case cannot know in advance.
        expected: &'static [(&'static str, Option<&'static str>)],
    }
    let rows: &[Row] = &[
        Row {
            case: "one tag of a literal value",
            tags_written: "Key=probe:ready,Value=1",
            expected: &[("probe:ready", Some("1"))],
        },
        Row {
            case: "several tags in one call",
            tags_written: "Key=probe:ready,Value=1 Key=probe:stage,Value=finished",
            expected: &[
                ("probe:ready", Some("1")),
                ("probe:stage", Some("finished")),
            ],
        },
        Row {
            case: "a value the program computed inside the machine",
            tags_written: "Key=probe:self,Value=$IID",
            expected: &[("probe:self", None)],
        },
        Row {
            case: "a tag written with no value at all",
            tags_written: "Key=probe:marked",
            expected: &[("probe:marked", Some(""))],
        },
    ];
    for Row {
        case,
        tags_written,
        expected,
    } in rows
    {
        let (router, engine) = emulator();
        let image_id = image(&engine);
        held_profile(&router, case, "self-tagging").await;
        let program = format!(
            "#!/bin/bash\n\
             IID=$(curl -s http://169.254.169.254/latest/meta-data/instance-id)\n\
             aws ec2 create-tags --region {REGION} --resources $IID --tags {tags_written}\n"
        );
        let instance_id =
            launch(&router, case, &image_id, Some("self-tagging"), &program).await;
        let written = tags_once_written(&router, case, &instance_id, expected.len()).await;
        for (key, value) in *expected {
            let read = written
                .iter()
                .find(|(written_key, _)| written_key == key)
                .map(|(_, written_value)| written_value.clone());
            let expected_value = value.map_or_else(|| instance_id.clone(), str::to_string);
            assert_eq!(
                read,
                Some(expected_value.clone()),
                "case {case:?}: expected the tag {key:?} to carry {expected_value:?}, got \
                 {read:?} out of {written:?}"
            );
        }
    }
}

/// RULE: a machine that runs as no instance profile holds no credential to sign such a call
/// with, so it makes none and the resource it named stays untagged.
#[tokio::test]
async fn a_guest_holding_no_credential_makes_no_call() {
    let case = "no instance profile, so no credential to sign with";
    let (router, engine) = emulator();
    let image_id = image(&engine);
    let program = format!(
        "#!/bin/bash\n\
         IID=$(curl -s http://169.254.169.254/latest/meta-data/instance-id)\n\
         aws ec2 create-tags --region {REGION} --resources $IID --tags Key=probe:ready,Value=1\n"
    );
    let instance_id = launch(&router, case, &image_id, None, &program).await;
    booted(&router, &engine, case, &instance_id).await;
    let written = described_tags(&router, case, &instance_id).await;
    assert!(
        written.is_empty(),
        "case {case:?}: expected a machine with no credential to tag nothing, got {written:?}"
    );
}
