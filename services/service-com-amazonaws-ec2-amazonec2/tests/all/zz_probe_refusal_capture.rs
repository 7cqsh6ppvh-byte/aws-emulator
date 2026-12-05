// SPDX-License-Identifier: CC0-1.0

//! The WHOLE SHAPE a client uses an instance as an observation point in, end to end: one boot
//! program reads the machine's own identity from its metadata service, is REFUSED the write
//! outside the prefix its instance role covers, and leaves one artefact carrying both — the
//! identity it read and the code that refusal reported.
//!
//! RULE under test: everything a guest's program observes about itself and about the calls it
//! made composes into what it writes — the metadata read, the refusal's own words and the write
//! its role does allow are one program's steps — so the artefact a client reads afterwards says
//! WHICH machine ran and WHAT its role withheld, and no object appears at the key the refused
//! call named.
//!
//! The per-form rows of the capture half of that rule are tabled in
//! [`super::instance_guest_reads_a_refused_calls_error_code`]; what this suite owns is the whole
//! shape at once, because no single row of that table carries a program that reads its own
//! identity, is refused a call, and reports both in one object.
//!
//! Nothing here waits a fixed time: the boot is a stored due instant, so the case LOOKS AGAIN
//! until the artefact is there or [`DEADLINE`] passes, and no assertion is made about elapsed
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

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// The IAM API version a client sends in an awsQuery body.
const IAM_API_VERSION: &str = "2010-05-08";

/// The access key id the fixtures are provisioned under: the account's own published credential.
const ACCOUNT_KEY_ID: &str = "AKIAIOSFODNN7EXAMPLE";

/// The trust policy a role an instance runs as carries ("the IAM role … must trust the Amazon
/// EC2 service to assume it").
const EC2_TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"ec2.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// The image the launch names, whose name leaves the launch's `HttpTokens` optional — so the
/// program's token request and its metadata read are both answered.
const IMAGE_NAME: &str = "al2023-ami-2023.6.20241111.0-kernel-6.1-x86_64";

/// The bucket the artefact lands in, and the one key prefix the role may write under.
const BUCKET: &str = "guest-probe-artifacts";
const ALLOWED_PREFIX: &str = "allowed";

/// The instance profile the launch runs as.
const PROFILE: &str = "probe-observer";

/// The key the program's artefact lands at, which is under [`ALLOWED_PREFIX`], and the key its
/// withheld write names, which is outside it.
const ARTEFACT_KEY: &str = "allowed/probe";
const WITHHELD_KEY: &str = "other/probe";

/// The code Amazon S3 answers a call its authorization refuses with ("AccessDenied — Access
/// Denied", Amazon S3 "Error responses").
const ACCESS_DENIED: &str = "AccessDenied";

/// How long the case waits for the artefact, and how often it looks. Generous on purpose — many
/// times the span a launch owes its boot — so the case does not depend on how fast the host runs.
const DEADLINE: Duration = Duration::from_secs(120);
const POLL: Duration = Duration::from_millis(25);

/// The emulator the case drives: Amazon EC2 beside IAM, the token service and Amazon S3 on ONE
/// shared engine, exactly as the assembled emulator mounts them.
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

/// The object at `key`, as `GetObject` answers it.
async fn get_object(router: &MultiServiceRouter, key: &str) -> (u16, String) {
    s3_request(router, "GET", &format!("/{BUCKET}/{key}"), Bytes::new()).await
}

/// One IAM call made by the account's own published credential, whose body must be served.
async fn iam_call(router: &MultiServiceRouter, action: &str, params: &[(&str, &str)]) {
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
        "setup: IAM {action} must be served, got {status}: {body}"
    );
}

/// The inline document a client writes for a machine that may write under ONE prefix of one
/// bucket, and nothing else.
fn scoped_to_the_prefix() -> String {
    format!(
        "{{\"Version\":\"2012-10-17\",\"Statement\":[{{\"Effect\":\"Allow\",\
         \"Action\":\"s3:PutObject\",\
         \"Resource\":\"arn:aws:s3:::{BUCKET}/{ALLOWED_PREFIX}/*\"}}]}}"
    )
}

/// The probe program the launch carries: the token the metadata service takes, the machine's own
/// id read with it, the write the role withholds, the code that refusal reported, and the one
/// artefact carrying both — the shape a client that uses an instance as an observation point
/// ships.
///
/// The token form is the one an image that requires a session token answers ("if the state is
/// `required`, you must send a session token with any instance metadata retrieval requests",
/// `InstanceMetadataOptionsResponse$HttpTokens`), addressed to the link-local address every
/// documented metadata read names (`http://169.254.169.254/latest/meta-data/`).
fn probe_program() -> String {
    format!(
        "#!/bin/bash\n\
         TOKEN=$(curl -X PUT http://169.254.169.254/latest/api/token \
         -H \"X-aws-ec2-metadata-token-ttl-seconds: 21600\")\n\
         IID=$(curl -s -H \"X-aws-ec2-metadata-token: $TOKEN\" \
         http://169.254.169.254/latest/meta-data/instance-id)\n\
         echo $IID > /tmp/id\n\
         ERR=$(aws s3api put-object --bucket {BUCKET} --key {WITHHELD_KEY} \
         --body /tmp/id 2>&1)\n\
         CODE=$(echo \"$ERR\" | sed -n 's/.*(\\(.*\\)).*/\\1/p')\n\
         echo \"$IID $CODE\" > /tmp/artefact\n\
         aws s3 cp /tmp/artefact s3://{BUCKET}/{ARTEFACT_KEY}\n"
    )
}

/// RULE, end to end: the artefact the probe leaves names the machine that ran and the code its
/// withheld write was refused with, and the withheld key holds nothing.
#[tokio::test]
async fn a_probe_reports_its_own_identity_and_the_code_its_withheld_write_was_refused_with() {
    let case = "an instance-role scoping probe";
    let (router, engine) = emulator();
    let image_id = {
        let store = engine.state::<Ec2State>();
        let mut guard = store.lock();
        guard.insert_image(ImageSpec {
            name: IMAGE_NAME.to_string(),
            ..ImageSpec::default()
        })
    };
    let (status, body) = s3_request(&router, "PUT", &format!("/{BUCKET}"), Bytes::new()).await;
    assert_eq!(
        status, 200,
        "setup: CreateBucket({BUCKET}) must be served, got {status} with {body}"
    );
    iam_call(
        &router,
        "CreateRole",
        &[
            ("RoleName", PROFILE),
            ("AssumeRolePolicyDocument", EC2_TRUST_POLICY),
        ],
    )
    .await;
    let document = scoped_to_the_prefix();
    iam_call(
        &router,
        "PutRolePolicy",
        &[
            ("RoleName", PROFILE),
            ("PolicyName", "artifact-writes"),
            ("PolicyDocument", &document),
        ],
    )
    .await;
    iam_call(
        &router,
        "CreateInstanceProfile",
        &[("InstanceProfileName", PROFILE)],
    )
    .await;
    iam_call(
        &router,
        "AddRoleToInstanceProfile",
        &[("InstanceProfileName", PROFILE), ("RoleName", PROFILE)],
    )
    .await;
    let params = vec![
        ("ImageId".to_string(), image_id),
        ("InstanceType".to_string(), "t3.micro".to_string()),
        ("MinCount".to_string(), "1".to_string()),
        ("MaxCount".to_string(), "1".to_string()),
        (
            "UserData".to_string(),
            ::aws_smithy_types::base64::encode(probe_program()),
        ),
        ("IamInstanceProfile.Name".to_string(), PROFILE.to_string()),
    ];
    let (status, body) = call(&router, REGION, "RunInstances", &params).await;
    assert_eq!(
        status, 200,
        "case {case:?}: RunInstances must be served, got {status}: {body}"
    );
    let instance_id = elements(&body, "instanceId")
        .first()
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: RunInstances reported no instance: {body}"));

    // The artefact, looked for again until the boot that writes it is due.
    let deadline = Instant::now() + DEADLINE;
    let written = loop {
        let (status, body) = get_object(&router, ARTEFACT_KEY).await;
        if status == 200 {
            break body;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the guest never wrote s3://{BUCKET}/{ARTEFACT_KEY}; GetObject \
             answers {status} with {body}"
        );
        ::tokio::time::sleep(POLL).await;
    };
    // Both halves of what the program observed: the id its own metadata service served it, and
    // the code the service refused its withheld write with.
    assert_eq!(
        written.trim_end(),
        format!("{instance_id} {ACCESS_DENIED}"),
        "case {case:?}: expected the artefact to name the machine that ran and the code its \
         withheld write was refused with, got {written:?}"
    );
    // And the write that refusal was for landed nothing: the artefact above is this instance's
    // own program, so the absence here is an answer rather than a race.
    let (status, body) = get_object(&router, WITHHELD_KEY).await;
    assert_eq!(
        status, 404,
        "case {case:?}: expected no object at s3://{BUCKET}/{WITHHELD_KEY}, the write the role \
         withheld, got {status} with {body:?}"
    );
}
