// SPDX-License-Identifier: CC0-1.0

//! What an instance's own boot program MOVES with the AWS CLI: the objects it writes into the
//! account's own object store, and reads back out of it.
//!
//! RULE: a guest performs the `aws s3` and `aws s3api` object commands its own program runs, as
//! the role its instance profile carries — so the object such a command writes is the object
//! Amazon S3's own `GetObject` then answers, a command the role's policies do not allow writes
//! nothing, and a machine that runs as no instance profile holds no credential to sign one with
//! and makes no call at all.
//!
//! That is the only way a boot program's own WORK becomes observable to a client: a client that
//! launches an instance to bootstrap itself, register itself or leave an artefact behind reads
//! what the machine did through the service the machine wrote to, and makes no further call of
//! the service that launched it.
//!
//! The rows differ along what the rule generalises over: which command of the two groups the
//! program invokes (`aws s3 cp` from a file, `aws s3api put-object --body`, `aws s3 cp -` from
//! the stage before it in a pipeline), which FORM the user data arrives in (a `#!` script,
//! cloud-init's `#cloud-config` `runcmd`), whether the bytes are a literal of the program or a
//! word it computed inside the machine (its own instance id, read from its metadata service),
//! and whether the program READS an object back before it writes its own.
//!
//! Nothing here waits a fixed time: the boot is a stored due instant, so a case LOOKS AGAIN
//! until the object is there or [`DEADLINE`] passes, and no assertion is made about elapsed
//! time.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use ec2::state::{ComAmazonawsEc2Amazonec2State as Ec2State, ImageSpec};
use service_com_amazonaws_ec2_amazonec2 as ec2;
use service_com_amazonaws_iam_awsidentitymanagementv20100508 as iam;
use service_com_amazonaws_s3_amazons3 as s3;
use service_com_amazonaws_sts_awssecuritytokenservicev20110615 as sts;
use smithy_server_runtime::MultiServiceRouter;

use super::ec2_query::{call, elements, query_call_as};

/// The Region every call here is signed for, and the Region a `CreateBucket` with no
/// `CreateBucketConfiguration` places its bucket in.
const REGION: &str = "us-east-1";

/// The IAM API version a client sends in an awsQuery body.
const IAM_API_VERSION: &str = "2010-05-08";

/// The access key id the fixtures are provisioned under: the account's own published credential.
const ACCOUNT_KEY_ID: &str = "AKIAIOSFODNN7EXAMPLE";

/// The trust policy a role an instance runs as carries ("the IAM role … must trust the Amazon
/// EC2 service to assume it").
const EC2_TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"ec2.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// The image every launch names, whose name leaves the launch's `HttpTokens` optional — so the
/// metadata read a boot program makes is answered without a session token.
const IMAGE_NAME: &str = "al2023-ami-2023.6.20241111.0-kernel-6.1-x86_64";

/// The bucket every program here writes into.
const BUCKET: &str = "guest-written-artifacts";

/// The key prefix the scoped role may write under, and the one it may not: the shape of a
/// client's own least-privilege policy for a machine that writes exactly one artefact.
const ALLOWED_PREFIX: &str = "allowed";
const OTHER_PREFIX: &str = "other";

/// How long a case waits for the object its program writes, and how often it looks. Generous on
/// purpose — many times the span a launch owes its boot — so the case does not depend on how
/// fast the host runs.
const DEADLINE: Duration = Duration::from_secs(120);
const POLL: Duration = Duration::from_millis(25);

/// The emulator the cases drive: Amazon EC2 beside IAM, the token service and Amazon S3 on ONE
/// shared engine, exactly as the assembled emulator mounts them — so the profile a case creates
/// is the record the launch resolves and the bucket a case creates is the one a guest writes to.
fn emulator() -> (MultiServiceRouter, Arc<engine::InMemoryEngine>) {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(ec2::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(iam::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(sts::EmulatedService::new(Arc::clone(&engine)));
    router.register_service(s3::EmulatedService::new(Arc::clone(&engine)));
    (router, engine)
}

/// The SigV4 `Authorization` header of a request signed for `service`, which is how the router
/// picks the service a request belongs to.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential={ACCOUNT_KEY_ID}/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature=00"
    )
}

/// One request to Amazon S3's own REST wire, path style, answered as `(status, body)`.
async fn s3_request(
    router: &MultiServiceRouter,
    method: &str,
    path: &str,
    body: Bytes,
) -> (u16, String) {
    let request = http::Request::builder()
        .method(method)
        .uri(path.to_string())
        .header("host", format!("s3.{REGION}.amazonaws.com"))
        .header("authorization", authorization("s3"))
        .body(body)
        .expect("the test request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (
        status,
        String::from_utf8_lossy(&response.into_body()).to_string(),
    )
}

/// One bucket of the account, through Amazon S3's own `CreateBucket`.
async fn given_bucket(router: &MultiServiceRouter, name: &str) {
    let (status, body) = s3_request(router, "PUT", &format!("/{name}"), Bytes::new()).await;
    assert_eq!(
        status, 200,
        "setup: CreateBucket({name}) must be served, got {status} with {body}"
    );
}

/// The object at `key`, as `GetObject` answers it: its status and its body.
async fn get_object(router: &MultiServiceRouter, key: &str) -> (u16, String) {
    s3_request(router, "GET", &format!("/{BUCKET}/{key}"), Bytes::new()).await
}

/// The body of the object at `key` once it is there, looked for again until it is.
async fn object_once_written(router: &MultiServiceRouter, case: &str, key: &str) -> String {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let (status, body) = get_object(router, key).await;
        if status == 200 {
            return body;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the guest never wrote s3://{BUCKET}/{key}; GetObject answers \
             {status} with {body}"
        );
        ::tokio::time::sleep(POLL).await;
    }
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

/// Create the role and the instance profile a launch names, bound to each other, with
/// `document` as the role's own inline policy where the case gives one — the chain a client
/// provisions before it launches an instance that writes an object as itself.
async fn held_profile(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    document: Option<&str>,
) {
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
    if let Some(document) = document {
        iam_call(
            router,
            case,
            "PutRolePolicy",
            &[
                ("RoleName", name),
                ("PolicyName", "artifact-writes"),
                ("PolicyDocument", document),
            ],
        )
        .await;
    }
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

/// The inline document a client writes for a machine that may read and write under ONE prefix of
/// one bucket, and nothing else.
fn scoped_to_the_prefix() -> String {
    format!(
        "{{\"Version\":\"2012-10-17\",\"Statement\":[{{\"Effect\":\"Allow\",\
         \"Action\":[\"s3:PutObject\",\"s3:GetObject\"],\
         \"Resource\":\"arn:aws:s3:::{BUCKET}/{ALLOWED_PREFIX}/*\"}}]}}"
    )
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

/// Wait until the guest of `instance_id` has come up, whatever it then wrote — the barrier a
/// case that expects NO object waits at, so "nothing was written" is an answer rather than a
/// race.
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

/// One row: a boot program, the key it must leave an object at, and what that object must hold.
struct Row {
    case: &'static str,
    /// The key under [`ALLOWED_PREFIX`] the program writes.
    key: &'static str,
    /// The program itself, with `{key}` and `{region}` still to fill in.
    program: &'static str,
    /// The text the object must hold, and `None` where it is the instance's OWN id, which the
    /// case cannot know in advance.
    expected: Option<&'static str>,
}

/// RULE: a guest performs the object commands its own program runs, as the role its instance
/// profile carries, so the object each command names is the object `GetObject` answers.
#[tokio::test]
async fn a_guest_writes_the_object_its_own_program_names() {
    let rows: &[Row] = &[
        Row {
            case: "aws s3 cp from a file the program wrote",
            key: "by-cp",
            program: "#!/bin/bash\n\
                      echo written-by-cp > /tmp/payload\n\
                      aws s3 cp /tmp/payload s3://{bucket}/{key} --region {region}\n",
            expected: Some("written-by-cp"),
        },
        Row {
            case: "aws s3api put-object with a body and a content type",
            key: "by-put-object",
            program: "#!/bin/bash\n\
                      echo written-by-put-object > /tmp/payload\n\
                      aws s3api put-object --bucket {bucket} --key {key} \
                      --body /tmp/payload --content-type text/plain\n",
            expected: Some("written-by-put-object"),
        },
        Row {
            case: "aws s3 cp - from the stage before it in a pipeline",
            key: "by-stream",
            program: "#!/bin/bash\n\
                      echo written-by-stream | aws s3 cp - s3://{bucket}/{key}\n",
            expected: Some("written-by-stream"),
        },
        Row {
            case: "a cloud-config document whose runcmd writes the object",
            key: "by-cloud-config",
            program: "#cloud-config\n\
                      runcmd:\n\
                      \x20 - echo written-by-cloud-config > /tmp/payload\n\
                      \x20 - aws s3 cp /tmp/payload s3://{bucket}/{key}\n",
            expected: Some("written-by-cloud-config"),
        },
        Row {
            case: "the instance's own id, read from its metadata service",
            key: "identity",
            program: "#!/bin/bash\n\
                      IID=$(curl -s http://169.254.169.254/latest/meta-data/instance-id)\n\
                      echo $IID > /tmp/payload\n\
                      aws s3 cp /tmp/payload s3://{bucket}/{key}\n",
            expected: None,
        },
        Row {
            case: "an object the program READ back before it wrote its own",
            key: "round-trip",
            program: "#!/bin/bash\n\
                      echo carried > /tmp/first\n\
                      aws s3 cp /tmp/first s3://{bucket}/{prefix}/round-trip-source\n\
                      aws s3 cp s3://{bucket}/{prefix}/round-trip-source /tmp/second\n\
                      aws s3 cp /tmp/second s3://{bucket}/{key}\n",
            expected: Some("carried"),
        },
    ];
    let (router, engine) = emulator();
    let image_id = image(&engine);
    given_bucket(&router, BUCKET).await;
    held_profile(
        &router,
        "the fixtures",
        "artifact-writer",
        Some(&scoped_to_the_prefix()),
    )
    .await;
    // Every instance is launched FIRST, so the boots of the rows run side by side rather than
    // one after another.
    let mut launched: Vec<(&Row, String, String)> = Vec::new();
    for row in rows {
        let key = format!("{ALLOWED_PREFIX}/{}", row.key);
        let program = row
            .program
            .replace("{bucket}", BUCKET)
            .replace("{prefix}", ALLOWED_PREFIX)
            .replace("{key}", &key)
            .replace("{region}", REGION);
        let instance_id = launch(
            &router,
            row.case,
            &image_id,
            Some("artifact-writer"),
            &program,
        )
        .await;
        launched.push((row, key, instance_id));
    }
    for (row, key, instance_id) in &launched {
        let written = object_once_written(&router, row.case, key).await;
        let expected = row
            .expected
            .map_or_else(|| instance_id.clone(), str::to_string);
        // The program wrote its payload with `echo`, which closes the line it writes, so the
        // object's bytes are compared without that terminator.
        assert_eq!(
            written.trim_end(),
            expected,
            "case {:?}: expected s3://{BUCKET}/{key} to hold {expected:?}, got {written:?}",
            row.case
        );
    }
    // The source object of the round-trip row is the account's own too: the read half of that
    // program read an object this store really held.
    let (status, carried) = get_object(&router, &format!("{ALLOWED_PREFIX}/round-trip-source")).await;
    assert_eq!(
        (status, carried.trim_end()),
        (200, "carried"),
        "case \"the round trip's source object\": expected the object the program wrote before \
         it read it back, got {status} with {carried:?}"
    );
}

/// RULE: a command the role's policies do not allow writes nothing, and a machine that runs as
/// no instance profile at all locates no credential and makes no call.
#[tokio::test]
async fn a_guest_writes_nothing_the_permissions_in_force_withhold() {
    /// One row: what the machine runs as, the key its program names, and the case it probes.
    struct Withheld {
        case: &'static str,
        /// The instance profile the launch names, and `None` for a launch that names none.
        profile: Option<&'static str>,
        /// The key its program writes, which no object must appear at.
        key: &'static str,
    }
    let rows: &[Withheld] = &[
        Withheld {
            case: "a key outside the prefix the role is scoped to",
            profile: Some("prefix-scoped"),
            key: "withheld-by-the-role",
        },
        Withheld {
            case: "a machine that runs as no instance profile at all",
            profile: None,
            key: "withheld-without-a-credential",
        },
    ];
    let (router, engine) = emulator();
    let image_id = image(&engine);
    given_bucket(&router, BUCKET).await;
    held_profile(
        &router,
        "the fixtures",
        "prefix-scoped",
        Some(&scoped_to_the_prefix()),
    )
    .await;
    let mut launched: Vec<(&Withheld, String, String)> = Vec::new();
    for row in rows {
        // Each program writes the SAME object under the prefix the role may write, and then the
        // one it may not: the first write is the barrier that proves the program ran at all, so
        // the absence of the second is an answer rather than a race.
        let allowed = format!("{ALLOWED_PREFIX}/{}-ran", row.key);
        let withheld = format!("{OTHER_PREFIX}/{}", row.key);
        let program = format!(
            "#!/bin/bash\n\
             echo marker > /tmp/payload\n\
             aws s3 cp /tmp/payload s3://{BUCKET}/{allowed}\n\
             aws s3 cp /tmp/payload s3://{BUCKET}/{withheld}\n"
        );
        let instance_id = launch(&router, row.case, &image_id, row.profile, &program).await;
        launched.push((row, withheld, instance_id));
    }
    for (row, withheld, instance_id) in &launched {
        // Whether or not the machine could write anything, its guest came up and ran the
        // program: that is the barrier, so what is absent afterwards is absent.
        booted(&router, &engine, row.case, instance_id).await;
        let (status, body) = get_object(&router, withheld).await;
        assert_eq!(
            status, 404,
            "case {:?}: expected no object at s3://{BUCKET}/{withheld}, got {status} with \
             {body:?}",
            row.case
        );
    }
    // And the machine that DOES hold the scoped role still wrote the object it was allowed to,
    // so the row above is a refusal of one call rather than a guest that ran nothing.
    let marker = object_once_written(
        &router,
        "the scoped role's own prefix",
        &format!("{ALLOWED_PREFIX}/withheld-by-the-role-ran"),
    )
    .await;
    assert_eq!(
        marker.trim_end(),
        "marker",
        "case \"the scoped role's own prefix\": expected the allowed write to have landed, got \
         {marker:?}"
    );
}
