// SPDX-License-Identifier: CC0-1.0

//! What an instance an AUTO SCALING GROUP launched RECORDS about a write its instance role
//! withheld: the error code the refused call reported, written into the account's own object
//! store under the one prefix that role covers.
//!
//! RULE under test: a call a guest's program makes is made as the role the instance profile
//! carries, so a call that role's policies do not allow is refused in the service's own words —
//! "An error occurred (<code>) when calling the <operation> operation: <message>", as the AWS
//! CLI reports a refusal — and a program that captures that stream and edits the code out of it
//! carries exactly that code onward, while the object the refused call named stays absent.
//!
//! This is what makes the SCOPE of an ASG-launched instance's role observable to a client: the
//! group is created and nothing of either service is called again, and the artefact the machine
//! leaves behind is what says the forbidden write was refused rather than never attempted.
//!
//! This suite drives the ASSEMBLED router — every service mounted on one engine, as
//! `core/router/src/lib.rs` assembles it — because the chain crosses four of them: a client
//! builds the role and the instance profile through IAM, the bucket through Amazon S3, the
//! launch template through Amazon EC2, scales through Amazon EC2 Auto Scaling, and then reads
//! the artefact through Amazon S3. What the owning crate asserts beside it is narrower: the
//! table of capture forms a boot program may read a refusal with is
//! `services/service-com-amazonaws-ec2-amazonec2/tests/all/instance_guest_reads_a_refused_calls_error_code.rs`,
//! over launches Amazon EC2's own `RunInstances` made.
//!
//! The rows differ along the FORM the program reads the code with — the stream editor over a
//! basic expression, and over an extended one — which is what the rule generalises over here.
//!
//! Nothing here waits a fixed time: every span crossed (the group's capacity change, Amazon
//! EC2's move to `running`, the boot that runs the program) is a stored due instant, so a case
//! LOOKS AGAIN until the condition holds or [`DEADLINE`] passes, and no assertion is made about
//! elapsed time.

use std::time::{Duration, Instant};

use bytes::Bytes;
use smithy_server_runtime::MultiServiceRouter;

// The ONE percent-encoder and element readers this test crate keeps for query suites.
use crate::query_wire::{block_of, element, elements, form_encode, members_of};

/// The Region every request below is signed for, and the zone every group places in.
const REGION: &str = "us-east-1";
const ZONE: &str = "us-east-1a";

/// The API versions an ec2Query, an awsQuery for IAM and an awsQuery for Auto Scaling carry.
const EC2_API_VERSION: &str = "2016-11-15";
const IAM_API_VERSION: &str = "2010-05-08";
const ASG_API_VERSION: &str = "2011-01-01";

/// The AMI and instance type every launch template here names.
const IMAGE_ID: &str = "ami-0abcdef1234567890";
const INSTANCE_TYPE: &str = "t3.micro";

/// The bucket every program writes into, the one prefix the role is scoped to, and the prefix
/// it is not.
const BUCKET: &str = "asg-observed-refusals";
const ALLOWED_PREFIX: &str = "allowed";
const OTHER_PREFIX: &str = "other";

/// The instance profile every group's template names.
const PROFILE: &str = "asg-refusal-observer";

/// The trust policy a role an instance runs as carries ("the IAM role … must trust the Amazon
/// EC2 service to assume it").
const EC2_TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"ec2.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// The lifecycle state a group's instance reaches.
const IN_SERVICE: &str = "InService";

/// The code Amazon S3 answers a call its authorization refuses with ("AccessDenied — Access
/// Denied", Amazon S3 "Error responses").
const ACCESS_DENIED: &str = "AccessDenied";

/// How long a case waits for a condition another component's clock owes, and how often it looks.
///
/// Generous on purpose: each span is a stored due instant and nothing sleeps for one, so a case
/// looks again until the condition holds. All this bound is for is that a move that never comes
/// fails instead of hanging; nothing asserts on elapsed time.
const DEADLINE: Duration = Duration::from_secs(120);
const POLL: Duration = Duration::from_millis(25);

/// The whole emulator over one engine, exactly as the binary assembles it.
fn router() -> MultiServiceRouter {
    let engine = aws_emulator_router::new_engine();
    let mut router = aws_emulator_router::build_router(engine);
    // Signature verification is the front door's concern, not this suite's.
    router.set_request_authentication(false);
    router
}

/// A SigV4 `Authorization` header whose credential scope names `signing_name`, which is what
/// routes the request and where its Region comes from; the signature is never checked.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host, Signature=0000"
    )
}

/// One form body: the action, the version and the parameters.
fn form(action: &str, version: &str, params: &[(String, String)]) -> String {
    let mut body = format!("Action={action}&Version={version}");
    for (name, value) in params {
        body.push('&');
        body.push_str(&form_encode(name));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    body
}

/// A `(key, value)` request parameter.
fn p(key: &str, value: impl Into<String>) -> (String, String) {
    (key.to_string(), value.into())
}

/// One `LaunchTemplateData.<member>` parameter of a launch-template create.
fn data(member: &str, value: impl Into<String>) -> (String, String) {
    p(&format!("LaunchTemplateData.{member}"), value)
}

/// Send one form-encoded request to the service `signing_name` addresses.
async fn send(router: &MultiServiceRouter, signing_name: &str, body: String) -> (u16, String) {
    let request = http::Request::builder()
        .method("POST")
        .uri(format!("https://{signing_name}.{REGION}.amazonaws.com/"))
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(signing_name))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).to_string(),
    )
}

/// One Amazon EC2 action that must succeed.
async fn ec2(router: &MultiServiceRouter, action: &str, params: &[(String, String)]) -> String {
    let (status, body) = send(router, "ec2", form(action, EC2_API_VERSION, params)).await;
    assert_eq!(
        status, 200,
        "setup: Amazon EC2 {action} must succeed, got {status} with body {body}"
    );
    body
}

/// One IAM action that must succeed.
async fn iam(router: &MultiServiceRouter, action: &str, params: &[(String, String)]) -> String {
    let (status, body) = send(router, "iam", form(action, IAM_API_VERSION, params)).await;
    assert_eq!(
        status, 200,
        "setup: IAM {action} must succeed, got {status} with body {body}"
    );
    body
}

/// One Auto Scaling action that must succeed.
async fn asg(router: &MultiServiceRouter, action: &str, params: &[(String, String)]) -> String {
    let (status, body) = send(router, "autoscaling", form(action, ASG_API_VERSION, params)).await;
    assert_eq!(
        status, 200,
        "setup: Auto Scaling {action} must succeed, got {status} with body {body}"
    );
    body
}

/// One request to Amazon S3's own REST wire, path style, answered as `(status, body)`.
async fn s3(router: &MultiServiceRouter, method: &str, path: &str, body: Bytes) -> (u16, String) {
    let request = http::Request::builder()
        .method(method)
        .uri(path.to_string())
        .header("host", format!("s3.{REGION}.amazonaws.com"))
        .header("authorization", authorization("s3"))
        .body(body)
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).to_string(),
    )
}

/// The object at `key`, as `GetObject` answers it.
async fn get_object(router: &MultiServiceRouter, key: &str) -> (u16, String) {
    s3(router, "GET", &format!("/{BUCKET}/{key}"), Bytes::new()).await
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
            "case {case:?}: the launched instance never wrote s3://{BUCKET}/{key}; GetObject \
             answers {status} with {body}"
        );
        ::tokio::time::sleep(POLL).await;
    }
}

/// The one instance the group `name` holds once it reports it [`IN_SERVICE`], looked for again
/// until it does.
async fn in_service_instance(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let described = asg(
            router,
            "DescribeAutoScalingGroups",
            &[p("AutoScalingGroupNames.member.1", name)],
        )
        .await;
        let held = block_of(&described, "Instances").unwrap_or_default();
        let served: Vec<String> = members_of(held)
            .into_iter()
            .filter(|member| {
                elements(member, "LifecycleState")
                    .iter()
                    .any(|state| state == IN_SERVICE)
            })
            .filter_map(|member| elements(member, "InstanceId").into_iter().next())
            .collect();
        if let [instance_id] = served.as_slice() {
            return instance_id.clone();
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: expected the group {name} to hold one {IN_SERVICE} instance, got \
             {served:?} in {described}"
        );
        ::tokio::time::sleep(POLL).await;
    }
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

/// One row: the case, and the lines its boot program reads the refusal's code with.
struct Row {
    case: &'static str,
    /// The lines that make the withheld write and leave the code it was refused with in
    /// `/tmp/code`, with `{denied}` still to fill in.
    captured: &'static str,
}

const ROWS: &[Row] = &[
    Row {
        case: "the code the stream editor read out of the sentence, as a basic expression",
        captured: "ERR=$(aws s3 cp /tmp/id s3://{bucket}/{denied} 2>&1)\n\
                   echo \"$ERR\" | sed -n 's/.*(\\(.*\\)).*/\\1/p' > /tmp/code\n",
    },
    Row {
        case: "the same code read as an extended expression",
        captured: "ERR=$(aws s3 cp /tmp/id s3://{bucket}/{denied} 2>&1)\n\
                   echo \"$ERR\" | sed -E 's/.*\\(([A-Za-z]+)\\).*/\\1/' > /tmp/code\n",
    },
];

/// The boot program a launch template carries: the machine takes a metadata session token,
/// reads its own id from its metadata service, is REFUSED the write outside the prefix its role
/// covers, and writes the code that refusal reported under the prefix it does cover.
///
/// The token form is the one an image that requires a session token answers ("if the state is
/// `required`, you must send a session token with any instance metadata retrieval requests",
/// `InstanceMetadataOptionsResponse$HttpTokens`), and the one every image answers.
fn boot_program(captured: &str, denied: &str, observed: &str) -> String {
    format!(
        "#!/bin/bash\n\
         TOKEN=$(curl -X PUT http://169.254.169.254/latest/api/token \
         -H \"X-aws-ec2-metadata-token-ttl-seconds: 21600\")\n\
         IID=$(curl -s -H \"X-aws-ec2-metadata-token: $TOKEN\" \
         http://169.254.169.254/latest/meta-data/instance-id)\n\
         echo $IID > /tmp/id\n\
         {}\
         aws s3 cp /tmp/code s3://{BUCKET}/{observed} --region {REGION}\n",
        captured
            .replace("{bucket}", BUCKET)
            .replace("{denied}", denied)
    )
}

/// RULE: an ASG-launched instance's own program is refused the call its role does not allow, in
/// the service's own words, and the code it observed is what the artefact it leaves holds.
#[tokio::test]
async fn an_asg_launched_instance_records_the_code_its_withheld_write_was_refused_with() {
    let router = router();

    // The bucket the artefacts land in, through the service that owns objects.
    let (status, body) = s3(&router, "PUT", &format!("/{BUCKET}"), Bytes::new()).await;
    assert_eq!(
        status, 200,
        "setup: CreateBucket({BUCKET}) must be served, got {status} with {body}"
    );

    // The role the machines run as, scoped to one prefix, and the instance profile that carries
    // it — the chain a client provisions before it launches anything.
    iam(
        &router,
        "CreateRole",
        &[
            p("RoleName", PROFILE),
            p("AssumeRolePolicyDocument", EC2_TRUST_POLICY),
        ],
    )
    .await;
    iam(
        &router,
        "PutRolePolicy",
        &[
            p("RoleName", PROFILE),
            p("PolicyName", "artifact-writes"),
            p("PolicyDocument", scoped_to_the_prefix()),
        ],
    )
    .await;
    iam(
        &router,
        "CreateInstanceProfile",
        &[p("InstanceProfileName", PROFILE)],
    )
    .await;
    iam(
        &router,
        "AddRoleToInstanceProfile",
        &[p("InstanceProfileName", PROFILE), p("RoleName", PROFILE)],
    )
    .await;

    // The network the groups place into, built through Amazon EC2 itself.
    let vpc = element(
        &ec2(&router, "CreateVpc", &[p("CidrBlock", "10.0.0.0/16")]).await,
        "vpcId",
    );
    let subnet = element(
        &ec2(
            &router,
            "CreateSubnet",
            &[
                p("VpcId", vpc),
                p("CidrBlock", "10.0.1.0/24"),
                p("AvailabilityZone", ZONE),
            ],
        )
        .await,
        "subnetId",
    );

    // Every group is created and scaled FIRST, so the spans of the rows run side by side rather
    // than one after another.
    let mut launched: Vec<(&Row, String, String, String)> = Vec::new();
    for (index, row) in ROWS.iter().enumerate() {
        let template = format!("asg-refusal-lt-{index}");
        let denied = format!("{OTHER_PREFIX}/withheld-{index}");
        let observed = format!("{ALLOWED_PREFIX}/observed-{index}");
        ec2(
            &router,
            "CreateLaunchTemplate",
            &[
                p("LaunchTemplateName", template.clone()),
                data("ImageId", IMAGE_ID),
                data("InstanceType", INSTANCE_TYPE),
                data("IamInstanceProfile.Name", PROFILE),
                data(
                    "UserData",
                    ::aws_smithy_types::base64::encode(boot_program(
                        row.captured,
                        &denied,
                        &observed,
                    )),
                ),
            ],
        )
        .await;
        let group = format!("asg-refusal-group-{index}");
        asg(
            &router,
            "CreateAutoScalingGroup",
            &[
                p("AutoScalingGroupName", group.clone()),
                p("LaunchTemplate.LaunchTemplateName", template),
                p("MinSize", "0"),
                p("MaxSize", "1"),
                p("DesiredCapacity", "1"),
                p("VPCZoneIdentifier", subnet.clone()),
            ],
        )
        .await;
        launched.push((row, group, denied, observed));
    }

    for (row, group, denied, observed) in &launched {
        // The group's own instance, which is what ran the program.
        let instance_id = in_service_instance(&router, row.case, group).await;
        // What the machine observed, under the prefix its role covers — which is also the
        // BARRIER: this instance's own program has run, so the absence of the other object is
        // an answer rather than a race.
        let written = object_once_written(&router, row.case, observed).await;
        assert_eq!(
            written.trim_end(),
            ACCESS_DENIED,
            "case {:?}: expected s3://{BUCKET}/{observed}, written by {instance_id}, to hold \
             the code its withheld write was refused with ({ACCESS_DENIED}), got {written:?}",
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
