// SPDX-License-Identifier: CC0-1.0

//! What an instance's own boot program OBSERVES of a call its role refused: the error code the
//! service answered, read out of what the command reported and carried into the object store.
//!
//! RULE: a command a guest's program runs reports a call it could not make on its standard
//! error, in the words the AWS CLI reports a service's refusal in — "An error occurred (<code>)
//! when calling the <operation> operation: <message>" — so a program that captures that stream
//! and edits the code out of it with the text utilities its image ships carries exactly the
//! code the service refused the call with, and the object the refused call would have written
//! is not there.
//!
//! That is the only way the SCOPE of an instance's role becomes observable to a client at all:
//! a machine launched to prove what its role may do writes what it observed, and a client that
//! reads that artefact can then tell "the role's policy withheld the write" from "nothing ran
//! at all" — which an absent object alone cannot say.
//!
//! The rows differ along what the rule generalises over: WHICH command group made the refused
//! call (`aws s3 cp`, `aws s3api put-object`), WHERE its diagnostics went (a command
//! substitution, the file a `2>` names, the file both streams were sent to, the stage after it
//! in a pipeline) and WHICH utility read the code out of that text (the stream editor over a
//! basic and over an extended expression, `cut` between the parentheses, `grep -o` with `tr`).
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

/// The Region every call here is signed for.
const REGION: &str = "us-east-1";

/// The IAM API version a client sends in an awsQuery body.
const IAM_API_VERSION: &str = "2010-05-08";

/// The access key id the fixtures are provisioned under: the account's own published credential.
const ACCOUNT_KEY_ID: &str = "AKIAIOSFODNN7EXAMPLE";

/// The trust policy a role an instance runs as carries ("the IAM role … must trust the Amazon
/// EC2 service to assume it").
const EC2_TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"ec2.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// The image every launch names, whose name leaves the launch's `HttpTokens` optional.
const IMAGE_NAME: &str = "al2023-ami-2023.6.20241111.0-kernel-6.1-x86_64";

/// The bucket every program here writes into.
const BUCKET: &str = "guest-observed-refusals";

/// The one key prefix the role may write under, and the prefix it may not: the shape of a
/// client's own least-privilege policy for a machine that writes exactly one artefact.
const ALLOWED_PREFIX: &str = "allowed";
const OTHER_PREFIX: &str = "other";

/// The instance profile every launch runs as.
const PROFILE: &str = "refusal-observer";

/// The code Amazon S3 answers a call its authorization refuses with ("AccessDenied — Access
/// Denied", Amazon S3 "Error responses"), which is what each program must observe.
const ACCESS_DENIED: &str = "AccessDenied";

/// How long a case waits for the object its program writes, and how often it looks. Generous on
/// purpose — many times the span a launch owes its boot — so the case does not depend on how
/// fast the host runs.
const DEADLINE: Duration = Duration::from_secs(120);
const POLL: Duration = Duration::from_millis(25);

/// The emulator the cases drive: Amazon EC2 beside IAM, the token service and Amazon S3 on ONE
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

/// Create the role scoped to that prefix and the instance profile every launch names, bound to
/// each other — the chain a client provisions before it launches such a machine.
async fn held_profile(router: &MultiServiceRouter) {
    iam_call(
        router,
        "CreateRole",
        &[
            ("RoleName", PROFILE),
            ("AssumeRolePolicyDocument", EC2_TRUST_POLICY),
        ],
    )
    .await;
    let document = scoped_to_the_prefix();
    iam_call(
        router,
        "PutRolePolicy",
        &[
            ("RoleName", PROFILE),
            ("PolicyName", "artifact-writes"),
            ("PolicyDocument", &document),
        ],
    )
    .await;
    iam_call(
        router,
        "CreateInstanceProfile",
        &[("InstanceProfileName", PROFILE)],
    )
    .await;
    iam_call(
        router,
        "AddRoleToInstanceProfile",
        &[("InstanceProfileName", PROFILE), ("RoleName", PROFILE)],
    )
    .await;
}

/// Launch one instance carrying `user_data` as its own boot program, running as [`PROFILE`],
/// and answer the id Amazon EC2 minted.
async fn launch(
    router: &MultiServiceRouter,
    case: &str,
    image_id: &str,
    user_data: &str,
) -> String {
    let params = vec![
        ("ImageId".to_string(), image_id.to_string()),
        ("InstanceType".to_string(), "t3.micro".to_string()),
        ("MinCount".to_string(), "1".to_string()),
        ("MaxCount".to_string(), "1".to_string()),
        (
            "UserData".to_string(),
            ::aws_smithy_types::base64::encode(user_data),
        ),
        ("IamInstanceProfile.Name".to_string(), PROFILE.to_string()),
    ];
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

/// One row: how the program makes the withheld call, where its diagnostics go and which utility
/// reads the refusal's code out of them.
struct Row {
    case: &'static str,
    /// The lines that make the withheld write and leave the code it was refused with in
    /// `/tmp/code`, with `{bucket}` and `{denied}` still to fill in.
    captured: &'static str,
}

/// RULE: the code a refused call reported is what the program observes, and the object that
/// call would have written is not there.
#[tokio::test]
async fn a_guest_carries_the_code_the_call_its_role_withheld_was_refused_with() {
    let rows: &[Row] = &[
        Row {
            case: "a substitution of the transfer's own diagnostics, edited down by the stream \
                   editor",
            captured: "ERR=$(aws s3 cp /tmp/payload s3://{bucket}/{denied} 2>&1)\n\
                       echo \"$ERR\" | sed -n 's/.*(\\(.*\\)).*/\\1/p' > /tmp/code\n",
        },
        Row {
            case: "the same sentence read as an extended expression",
            captured: "ERR=$(aws s3 cp /tmp/payload s3://{bucket}/{denied} 2>&1)\n\
                       echo \"$ERR\" | sed -E 's/.*\\(([A-Za-z]+)\\).*/\\1/' > /tmp/code\n",
        },
        Row {
            case: "the low-level command's diagnostics, collected in the file a 2> named",
            captured: "aws s3api put-object --bucket {bucket} --key {denied} \
                       --body /tmp/payload 2> /tmp/err\n\
                       sed -n 's/.*(\\(.*\\)).*/\\1/p' /tmp/err > /tmp/code\n",
        },
        Row {
            case: "both streams in one file, with the code cut out between the parentheses",
            captured: "aws s3 cp /tmp/payload s3://{bucket}/{denied} > /tmp/err 2>&1\n\
                       cut -d'(' -f2 /tmp/err | cut -d')' -f1 > /tmp/code\n",
        },
        Row {
            case: "the parenthesised code selected, with its parentheses taken off",
            captured: "ERR=$(aws s3 cp /tmp/payload s3://{bucket}/{denied} 2>&1)\n\
                       echo \"$ERR\" | grep -oE '\\([A-Za-z]+\\)' | tr -d '()' > /tmp/code\n",
        },
        Row {
            case: "one pipeline inside a substitution, off the low-level command",
            captured: "CODE=$(aws s3api put-object --bucket {bucket} --key {denied} \
                       --body /tmp/payload 2>&1 | sed -n 's/.*(\\(.*\\)).*/\\1/p')\n\
                       echo \"$CODE\" > /tmp/code\n",
        },
    ];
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
    held_profile(&router).await;
    // Every instance is launched FIRST, so the boots of the rows run side by side rather than
    // one after another.
    let mut launched: Vec<(&Row, String, String)> = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        // The key the role's policy does not cover, which is the call each program is refused,
        // and the key under the prefix it DOES cover, where the program leaves what it
        // observed.
        let denied = format!("{OTHER_PREFIX}/withheld-{index}");
        let observed = format!("{ALLOWED_PREFIX}/observed-{index}");
        let program = format!(
            "#!/bin/bash\n\
             echo payload > /tmp/payload\n\
             {}\
             aws s3 cp /tmp/code s3://{BUCKET}/{observed}\n",
            row.captured
                .replace("{bucket}", BUCKET)
                .replace("{denied}", &denied)
        );
        launch(&router, row.case, &image_id, &program).await;
        launched.push((row, denied, observed));
    }
    for (row, denied, observed) in &launched {
        // What the program observed is the object it left under the prefix its role covers,
        // which is also the BARRIER: its own program has run, so the absence of the other
        // object below is an answer rather than a race.
        let written = object_once_written(&router, row.case, observed).await;
        assert_eq!(
            written.trim_end(),
            ACCESS_DENIED,
            "case {:?}: expected s3://{BUCKET}/{observed} to hold the code the withheld write \
             was refused with ({ACCESS_DENIED}), got {written:?}",
            row.case
        );
        let (status, body) = get_object(&router, denied).await;
        assert_eq!(
            status, 404,
            "case {:?}: expected no object at s3://{BUCKET}/{denied}, the write the role \
             withheld, got {status} with {body:?}",
            row.case
        );
    }
}
