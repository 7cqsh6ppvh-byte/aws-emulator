// SPDX-License-Identifier: CC0-1.0

//! The RESOURCE SCOPE of an instance role's identity-based policy deciding the object writes a
//! program inside an Auto Scaling group's own instance makes, on the whole assembled emulator a
//! client talks to.
//!
//! RULE under test: a call made with the credentials an instance profile publishes to a guest is
//! a call made BY the role that profile carries, so Amazon S3 serves it only where a statement of
//! that role's identity-based policies allows the requested action on the requested resource —
//! `s3:PutObject` matched case-insensitively, the object's own ARN
//! `arn:<partition>:s3:::<bucket>/<key>` matched against the statement's `Resource` pattern with
//! `*` standing for any run of characters — and an explicit `Deny` about the call refuses it
//! whatever any `Allow` says. A write no statement allows, or one a statement denies, is answered
//! HTTP 403 with the error code `AccessDenied`, which the AWS CLI reports as
//! `An error occurred (AccessDenied) when calling the PutObject operation: …` on its standard
//! error and exits non-zero for, and NO object appears at the key that call named. A write a
//! statement does allow is served, and the object it wrote is the object a later `GetObject`
//! answers with.
//!
//! The model carries no shape for that refusal: `PutObject` is bound to `PUT /{Bucket}/{Key+}`
//! with success code 200 and declares `EncryptionTypeMismatch`, `InvalidRequest`,
//! `InvalidWriteOffset` and `TooManyParts` alone
//! (`smithy_query(query="operation",operation="PutObject")`), so the authorization answer is the
//! layer's rather than an operation error. What is observable from INSIDE the machine is the
//! sentence the command reported and the absence of the object, so each row asserts both: the
//! code its program edited out of the diagnostics, the whole sentence the command wrote, and what
//! the probed key holds afterwards. The HTTP status of the same refusal is observable only to a
//! caller that signs its own request, which the owning crate's own suites assert
//! (`services/service-com-amazonaws-s3-amazons3/tests/all/role_session_object_authorization.rs`).
//!
//! The rows differ along what the rule generalises over — WHAT the statement's `Resource` covers
//! (one key prefix, every object of the bucket, one exact object, the bucket's own ARN, the same
//! prefix of another bucket, every resource), WHERE the probed key sits relative to it (inside,
//! outside, several segments below, a sibling of the exact object), WHICH action the statement
//! names (the write itself, a read, every action of the service), and WHETHER an explicit `Deny`
//! is in force — and each row is driven through an Auto Scaling group launching from a launch
//! template that names the instance profile, because that is the path on which the scope was not
//! being consulted.
//!
//! This suite drives the ASSEMBLED router — every service mounted on one engine, as
//! `core/router/src/lib.rs` assembles it — because the chain crosses five of them: a client
//! resolves its image id through Systems Manager's own public parameter, builds the role and the
//! instance profile through IAM, builds the network and the launch template through Amazon EC2,
//! scales through Amazon EC2 Auto Scaling, and reads the objects back through Amazon S3.
//!
//! What the suites beside it assert is narrower, and none of them varies the policy:
//! `services/service-com-amazonaws-ec2-amazonec2/tests/all/instance_guest_reads_a_refused_calls_error_code.rs`
//! and [`super::asg_launched_instance_records_its_refused_write`] both hold the role scoped to ONE
//! prefix and vary the FORM the program reads the refusal's code with — the first over launches
//! `RunInstances` made, the second over a group's. Their one policy is this suite's second row.
//! What this suite adds is the policy table itself: every other row carries a document those two
//! never write, so what is pinned here is the SCOPE the decision is made against rather than how a
//! program reads the answer. Assembling the whole router costs stack (see `boot_serve.rs`), so it
//! is built — and the requests driven — on a sized thread.
//!
//! Nothing here waits a fixed time: the group's capacity and the guest's boot are stored due
//! instants, so a case LOOKS AGAIN until the condition holds or [`DEADLINE`] passes, and no
//! assertion is made about elapsed time. Every group is created BEFORE any of them is waited on,
//! so the rows' spans run side by side; the report object each guest leaves is the barrier that
//! makes the absence of a probed object an answer rather than a race.

use std::sync::Arc;
use std::time::{Duration, Instant};

use aws_emulator_router::{build_router, InMemoryEngine};
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{block_of, element, elements, form_encode, members_of, path_encode};

/// Keep this at or above `boot_serve.rs`'s stack: the same assembly runs here.
const BOOT_STACK_SIZE: usize = 64 * 1024 * 1024;

/// The Region every request below is signed for, and the zone every group places in.
const REGION: &str = "us-east-1";
const ZONE: &str = "us-east-1a";

/// The API versions an ec2Query, an awsQuery for IAM and an awsQuery for Auto Scaling carry.
const EC2_API_VERSION: &str = "2016-11-15";
const IAM_API_VERSION: &str = "2010-05-08";
const ASG_API_VERSION: &str = "2011-01-01";

/// The public Systems Manager parameter a client resolves the Amazon Linux 2023 image id through,
/// which is the image every launch template here launches from.
const AL2023_PARAMETER: &str =
    "/aws/service/ami-amazon-linux-latest/al2023-ami-kernel-default-x86_64";

/// The instance type every launch template here names.
const INSTANCE_TYPE: &str = "t3.micro";

/// The service principal a role has to admit for Amazon EC2 to act as it on an instance's behalf,
/// so a program inside the guest has credentials at all.
const EC2_PRINCIPAL: &str = "ec2.amazonaws.com";

/// The lifecycle state and health of a group's instance a client waits for before it looks for
/// what that machine wrote (`AutoScalingInstanceDetails$LifecycleState`).
const IN_SERVICE: &str = "InService";
const HEALTHY: &str = "Healthy";

/// The key prefix every role here may write its report under, and the key the report lands at:
/// the channel through which the machine tells a client what it observed.
const REPORT_PREFIX: &str = "report";
const REPORT_KEY: &str = "report/record";

/// The bucket a row's policy names to scope a grant to ANOTHER bucket's objects. It is created,
/// so that row is about the SCOPE of the grant rather than about a bucket that is not there, and
/// nothing ever writes to it.
const OTHER_BUCKET: &str = "asgscope-elsewhere";

/// The code Amazon S3 answers a call its authorization refuses with, and the sentence that code
/// carries (Amazon S3 "Error responses", list of error codes: "AccessDenied — Access Denied").
const ACCESS_DENIED: &str = "AccessDenied";
const ACCESS_DENIED_MESSAGE: &str = "Access Denied";

/// The whole sentence the AWS CLI reports a refused call in — "An error occurred (<code>) when
/// calling the <operation> operation: <message>" — for the write under test, which is the line
/// each refused row's machine carries onward in its report.
fn refusal_sentence() -> String {
    format!(
        "An error occurred ({ACCESS_DENIED}) when calling the PutObject operation: \
         {ACCESS_DENIED_MESSAGE}"
    )
}

/// The two words a guest's own program records for the write it attempted: one for a call the
/// service made, one for a call it refused.
const MADE: &str = "made";
const REFUSED: &str = "refused";

/// How long a case is given for a condition another component's clock owes — the group's
/// capacity, the instance's boot, the object its program writes.
///
/// Generous on purpose: each span is a stored due instant and nothing sleeps for one, so a case
/// looks again until the condition holds. All this bound is for is that a move that never comes
/// fails instead of hanging; nothing asserts on elapsed time.
const DEADLINE: Duration = Duration::from_secs(120);

/// How long one look-again cycle pauses before asking again. Not a bound on anything.
const POLL_INTERVAL: Duration = Duration::from_millis(25);

/// A SigV4 `Authorization` header whose credential scope names `signing_name`, which is what
/// routes the request and where its Region comes from; the signature is never checked.
fn authorization(signing_name: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{signing_name}/aws4_request, \
         SignedHeaders=host;x-amz-date, Signature=deadbeef"
    )
}

/// One answer, reduced to what a client branches on.
#[derive(Debug)]
struct Answer {
    /// The HTTP status.
    status: u16,
    /// The body as the service wrote it, which is what an XML wire is read from.
    text: String,
}

/// ONE request a client makes of this emulator, as the suite describes it.
#[derive(Debug)]
struct Call<'a> {
    /// The signing name whose endpoint it is addressed to, which is what routes it.
    signing_name: &'a str,
    /// The HTTP method and the path, which a REST wire carries the addressing in.
    method: &'a str,
    path: &'a str,
    /// The media type, for the wires that carry one.
    content_type: Option<&'a str>,
    /// `X-Amz-Target`, for the wires that carry the operation in a header.
    target: Option<String>,
    /// The body as written.
    body: String,
}

impl<'a> Call<'a> {
    /// A POST of `body` to `signing_name`'s root path, the form every query wire takes.
    fn posted(signing_name: &'a str, content_type: &'a str, body: String) -> Self {
        Self {
            signing_name,
            method: "POST",
            path: "/",
            content_type: Some(content_type),
            target: None,
            body,
        }
    }
}

/// One request at its signing name's endpoint in [`REGION`].
fn send(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    call: Call<'_>,
) -> Answer {
    let signing_name = call.signing_name;
    let mut builder = http::Request::builder()
        .method(call.method)
        .uri(format!(
            "https://{signing_name}.{REGION}.amazonaws.com{}",
            call.path
        ))
        .header("host", format!("{signing_name}.{REGION}.amazonaws.com"))
        .header("authorization", authorization(signing_name));
    if let Some(content_type) = call.content_type {
        builder = builder.header("content-type", content_type);
    }
    if let Some(target) = call.target {
        builder = builder.header("x-amz-target", target);
    }
    let request = builder
        .body(bytes::Bytes::from(call.body))
        .expect("a well-formed request");
    let response = runtime.block_on(router.dispatch(request));
    Answer {
        status: response.status().as_u16(),
        text: String::from_utf8_lossy(response.body()).to_string(),
    }
}

/// A form body carrying `action`, `version` and the parameters as written.
fn form_body(action: &str, version: &str, parameters: &[(String, String)]) -> String {
    let mut body = format!("Action={action}&Version={version}");
    for (name, value) in parameters {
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

/// One query-wire action of `signing_name` that must be served, as its XML body.
fn query_ok(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    signing_name: &str,
    version: &str,
    case: &str,
    action: &str,
    parameters: &[(String, String)],
) -> String {
    let answer = send(
        router,
        runtime,
        Call::posted(
            signing_name,
            "application/x-www-form-urlencoded",
            form_body(action, version, parameters),
        ),
    );
    assert_eq!(
        answer.status, 200,
        "case {case:?}: {signing_name} {action} must be served, got {answer:?}"
    );
    answer.text
}

/// One ec2Query action of Amazon EC2 that must be served.
fn ec2_ok(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    action: &str,
    parameters: &[(String, String)],
) -> String {
    query_ok(
        router,
        runtime,
        "ec2",
        EC2_API_VERSION,
        case,
        action,
        parameters,
    )
}

/// One awsQuery action of IAM that must be served.
fn iam_ok(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    action: &str,
    parameters: &[(String, String)],
) -> String {
    query_ok(
        router,
        runtime,
        "iam",
        IAM_API_VERSION,
        case,
        action,
        parameters,
    )
}

/// One awsQuery action of Amazon EC2 Auto Scaling that must be served.
fn asg_ok(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    action: &str,
    parameters: &[(String, String)],
) -> String {
    query_ok(
        router,
        runtime,
        "autoscaling",
        ASG_API_VERSION,
        case,
        action,
        parameters,
    )
}

/// One request to Amazon S3's own REST wire, path style.
fn s3(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    method: &str,
    path: &str,
) -> Answer {
    send(
        router,
        runtime,
        Call {
            signing_name: "s3",
            method,
            path,
            content_type: None,
            target: None,
            body: String::new(),
        },
    )
}

/// Create the bucket `bucket` through Amazon S3's own `CreateBucket`.
fn create_bucket(router: &MultiServiceRouter, runtime: &tokio::runtime::Runtime, bucket: &str) {
    let answer = s3(router, runtime, "PUT", &format!("/{}", path_encode(bucket)));
    assert_eq!(
        answer.status, 200,
        "setup: CreateBucket({bucket}) must be served, got {answer:?}"
    );
}

/// The object at `bucket`/`key`, as `GetObject` answers it.
fn get_object(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    bucket: &str,
    key: &str,
) -> Answer {
    s3(
        router,
        runtime,
        "GET",
        &format!("/{}/{}", path_encode(bucket), path_encode(key)),
    )
}

/// The image id the public Systems Manager parameter `name` resolves to, read through that
/// service's own `GetParameter` — the call a client resolves its AMI with.
fn image_id(router: &MultiServiceRouter, runtime: &tokio::runtime::Runtime, name: &str) -> String {
    let answer = send(
        router,
        runtime,
        Call {
            target: Some("AmazonSSM.GetParameter".to_string()),
            ..Call::posted(
                "ssm",
                "application/x-amz-json-1.1",
                json!({ "Name": name }).to_string(),
            )
        },
    );
    assert_eq!(
        answer.status, 200,
        "setup: GetParameter({name}) must be served, got {answer:?}"
    );
    let parsed: Value = serde_json::from_str(&answer.text).unwrap_or(Value::Null);
    parsed["Parameter"]["Value"]
        .as_str()
        .unwrap_or_else(|| panic!("setup: GetParameter({name}) must report a value, got {parsed}"))
        .to_string()
}

/// A trust policy admitting `principal` and nothing else.
fn trust_policy(principal: &str) -> String {
    format!(
        "{{\"Version\":\"2012-10-17\",\"Statement\":[{{\"Effect\":\"Allow\",\
         \"Principal\":{{\"Service\":\"{principal}\"}},\"Action\":\"sts:AssumeRole\"}}]}}"
    )
}

/// One statement of the inline policy a row's role carries.
#[derive(Debug, Clone, Copy)]
struct Statement {
    /// `Allow` or `Deny`.
    effect: &'static str,
    /// The `Action` element, as a client writes one action of the object store.
    action: &'static str,
    /// The `Resource` element, with `{bucket}` standing for the row's own bucket and `{other}`
    /// for the bucket nothing here writes to.
    resource: &'static str,
}

/// The inline document a row's role carries: the one statement that lets the machine leave its
/// report, and the statements under test.
fn role_document(bucket: &str, scope: &[Statement]) -> String {
    let mut statements = vec![json!({
        "Effect": "Allow",
        "Action": "s3:PutObject",
        "Resource": format!("arn:aws:s3:::{bucket}/{REPORT_PREFIX}/*"),
    })];
    for statement in scope {
        statements.push(json!({
            "Effect": statement.effect,
            "Action": statement.action,
            "Resource": statement
                .resource
                .replace("{bucket}", bucket)
                .replace("{other}", OTHER_BUCKET),
        }));
    }
    json!({ "Version": "2012-10-17", "Statement": statements }).to_string()
}

/// The network the groups below launch into: one VPC and one subnet of it, which is the placement
/// a client gives a group through `VPCZoneIdentifier`.
fn seed_subnet(router: &MultiServiceRouter, runtime: &tokio::runtime::Runtime) -> String {
    let case = "the network";
    let vpc = element(
        &ec2_ok(
            router,
            runtime,
            case,
            "CreateVpc",
            &[p("CidrBlock", "10.73.0.0/16")],
        ),
        "vpcId",
    );
    element(
        &ec2_ok(
            router,
            runtime,
            case,
            "CreateSubnet",
            &[
                p("VpcId", vpc),
                p("CidrBlock", "10.73.1.0/24"),
                p("AvailabilityZone", ZONE),
            ],
        ),
        "subnetId",
    )
}

/// Build one instance profile the way a client builds one — `CreateRole` with the trust policy
/// Amazon EC2 needs, the inline document under test, `CreateInstanceProfile`,
/// `AddRoleToInstanceProfile` — and answer the profile's name.
fn create_profile(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    name: &str,
    document: &str,
) {
    let role = format!("{name}-role");
    iam_ok(
        router,
        runtime,
        case,
        "CreateRole",
        &[
            p("RoleName", role.clone()),
            p("AssumeRolePolicyDocument", trust_policy(EC2_PRINCIPAL)),
        ],
    );
    iam_ok(
        router,
        runtime,
        case,
        "PutRolePolicy",
        &[
            p("RoleName", role.clone()),
            p("PolicyName", "object-writes"),
            p("PolicyDocument", document),
        ],
    );
    iam_ok(
        router,
        runtime,
        case,
        "CreateInstanceProfile",
        &[p("InstanceProfileName", name)],
    );
    iam_ok(
        router,
        runtime,
        case,
        "AddRoleToInstanceProfile",
        &[p("InstanceProfileName", name), p("RoleName", role)],
    );
}

/// The boot program every row's machine carries: its own id read over IMDSv2, the one write under
/// test attempted with the instance profile's credentials, and the report it leaves — a first line
/// naming the machine that ran, whether the write was made or refused and the code edited out of
/// the command's diagnostics, followed by those diagnostics verbatim, which is the whole sentence
/// the command reported a refused call in (and nothing at all for a call that was made).
///
/// The token form is the one an instance that requires a session token answers ("if the state is
/// `required`, you must send a session token with any instance metadata retrieval requests",
/// `InstanceMetadataOptionsResponse$HttpTokens`), addressed to the link-local address every
/// documented metadata read names.
fn probe_program(bucket: &str, probe: &str) -> String {
    format!(
        "#!/bin/bash\n\
         TOKEN=$(curl -X PUT http://169.254.169.254/latest/api/token \
         -H \"X-aws-ec2-metadata-token-ttl-seconds: 21600\")\n\
         IID=$(curl -s -H \"X-aws-ec2-metadata-token: $TOKEN\" \
         http://169.254.169.254/latest/meta-data/instance-id)\n\
         echo $IID > /tmp/iid\n\
         if aws s3api put-object --bucket {bucket} --key {probe} --body /tmp/iid 2> /tmp/err; \
         then OUTCOME={MADE}; else OUTCOME={REFUSED}; fi\n\
         CODE=$(sed -n 's/.*(\\(.*\\)).*/\\1/p' /tmp/err)\n\
         echo \"$IID $OUTCOME $CODE\" > /tmp/record\n\
         cat /tmp/err >> /tmp/record\n\
         aws s3api put-object --bucket {bucket} --key {REPORT_KEY} --body /tmp/record\n"
    )
}

/// Create one launch template carrying the image, the instance type, the metadata options a
/// client that requires IMDSv2 sets, the instance profile the machine runs as and the boot
/// program under test.
fn create_launch_template(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    name: &str,
    image: &str,
    profile: &str,
    program: &str,
) {
    ec2_ok(
        router,
        runtime,
        case,
        "CreateLaunchTemplate",
        &[
            p("LaunchTemplateName", name),
            data("ImageId", image),
            data("InstanceType", INSTANCE_TYPE),
            // "A session token is required" — what a client that wants IMDSv2 only declares.
            data("MetadataOptions.HttpTokens", "required"),
            data("IamInstanceProfile.Name", profile),
            data("UserData", aws_smithy_types::base64::encode(program)),
        ],
    );
}

/// Create one group of one instance launching from `template` into `subnet`.
fn create_group(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    name: &str,
    template: &str,
    subnet: &str,
) {
    asg_ok(
        router,
        runtime,
        case,
        "CreateAutoScalingGroup",
        &[
            p("AutoScalingGroupName", name),
            p("LaunchTemplate.LaunchTemplateName", template),
            p("MinSize", "1"),
            p("MaxSize", "1"),
            p("DesiredCapacity", "1"),
            p("VPCZoneIdentifier", subnet),
        ],
    );
}

/// The one instance the group `name` holds once it reports it [`IN_SERVICE`] and [`HEALTHY`],
/// looked for again until it does — the barrier a client waits at before it looks for what the
/// machine wrote.
fn in_service_instance(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    name: &str,
) -> String {
    let until = Instant::now() + DEADLINE;
    loop {
        let described = asg_ok(
            router,
            runtime,
            case,
            "DescribeAutoScalingGroups",
            &[p("AutoScalingGroupNames.member.1", name)],
        );
        let held = block_of(&described, "Instances").unwrap_or_default();
        let served: Vec<String> = members_of(held)
            .into_iter()
            .filter(|member| {
                elements(member, "LifecycleState")
                    .iter()
                    .any(|state| state == IN_SERVICE)
                    && elements(member, "HealthStatus")
                        .iter()
                        .any(|health| health == HEALTHY)
            })
            .filter_map(|member| elements(member, "InstanceId").into_iter().next())
            .collect();
        if let [instance_id] = served.as_slice() {
            return instance_id.clone();
        }
        assert!(
            Instant::now() < until,
            "case {case:?}: expected the group {name} to hold one {IN_SERVICE} {HEALTHY} \
             instance, got {served:?} in {described}"
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// The body of the object at `bucket`/`key` once it is there, looked for again until it is.
///
/// The ASG's own report is polled in the same cycle, so the clock that owes the guest's boot goes
/// on being driven while this waits.
fn object_once_written(
    router: &MultiServiceRouter,
    runtime: &tokio::runtime::Runtime,
    case: &str,
    group: &str,
    bucket: &str,
    key: &str,
) -> String {
    let until = Instant::now() + DEADLINE;
    loop {
        let answer = get_object(router, runtime, bucket, key);
        if answer.status == 200 {
            return answer.text;
        }
        assert!(
            Instant::now() < until,
            "case {case:?}: the guest of {group} never wrote s3://{bucket}/{key}; GetObject \
             answers {answer:?}"
        );
        asg_ok(
            router,
            runtime,
            case,
            "DescribeAutoScalingGroups",
            &[p("AutoScalingGroupNames.member.1", group)],
        );
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// One row: the statements the instance role's inline policy carries beside its report grant, the
/// key the machine's program attempts to write, and whether that write must be served.
#[derive(Debug, Clone, Copy)]
struct Row {
    case: &'static str,
    scope: &'static [Statement],
    probe: &'static str,
    admitted: bool,
}

/// A grant of the write, scoped to the `Resource` given.
const fn allows_the_write(resource: &'static str) -> Statement {
    Statement {
        effect: "Allow",
        action: "s3:PutObject",
        resource,
    }
}

/// The statements each row's role carries, named so a row reads as one sentence.
const UNDER_ONE_PREFIX: &[Statement] = &[allows_the_write("arn:aws:s3:::{bucket}/allowed/*")];
const OVER_EVERY_OBJECT: &[Statement] = &[allows_the_write("arn:aws:s3:::{bucket}/*")];
const OVER_ONE_OBJECT: &[Statement] = &[allows_the_write("arn:aws:s3:::{bucket}/exact/object")];
const OVER_THE_BUCKET_ITSELF: &[Statement] = &[allows_the_write("arn:aws:s3:::{bucket}")];
const OVER_ANOTHER_BUCKET: &[Statement] = &[allows_the_write("arn:aws:s3:::{other}/allowed/*")];
const OVER_EVERY_RESOURCE: &[Statement] = &[allows_the_write("*")];
const A_READ_ALONE: &[Statement] = &[Statement {
    effect: "Allow",
    action: "s3:GetObject",
    resource: "arn:aws:s3:::{bucket}/*",
}];
const EVERY_ACTION_OF_THE_SERVICE: &[Statement] = &[Statement {
    effect: "Allow",
    action: "s3:*",
    resource: "arn:aws:s3:::{bucket}/*",
}];
const A_DENY_INSIDE_A_WILDCARD_ALLOW: &[Statement] = &[
    allows_the_write("arn:aws:s3:::{bucket}/*"),
    Statement {
        effect: "Deny",
        action: "s3:PutObject",
        resource: "arn:aws:s3:::{bucket}/denied/*",
    },
];
const NOTHING_ABOUT_THE_PROBE: &[Statement] = &[];

/// The table: what the role's own policy covers, where the probed key sits relative to it, and
/// whether Amazon S3 serves the write.
const ROWS: &[Row] = &[
    Row {
        case: "a key under the prefix the one granting statement names",
        scope: UNDER_ONE_PREFIX,
        probe: "allowed/object",
        admitted: true,
    },
    Row {
        case: "a key outside the prefix the one granting statement names",
        scope: UNDER_ONE_PREFIX,
        probe: "denied/object",
        admitted: false,
    },
    Row {
        case: "a key several segments below the granted prefix",
        scope: UNDER_ONE_PREFIX,
        probe: "allowed/nested/deep/object",
        admitted: true,
    },
    Row {
        case: "a wildcard over every object of the granted bucket",
        scope: OVER_EVERY_OBJECT,
        probe: "denied/object",
        admitted: true,
    },
    Row {
        case: "the one object the statement names",
        scope: OVER_ONE_OBJECT,
        probe: "exact/object",
        admitted: true,
    },
    Row {
        case: "a sibling of the one object the statement names",
        scope: OVER_ONE_OBJECT,
        probe: "exact/other",
        admitted: false,
    },
    Row {
        case: "the bucket's own ARN, which names no object of it",
        scope: OVER_THE_BUCKET_ITSELF,
        probe: "allowed/object",
        admitted: false,
    },
    Row {
        case: "the same prefix of another bucket",
        scope: OVER_ANOTHER_BUCKET,
        probe: "allowed/object",
        admitted: false,
    },
    Row {
        case: "a statement naming every resource",
        scope: OVER_EVERY_RESOURCE,
        probe: "denied/object",
        admitted: true,
    },
    Row {
        case: "an action that is not the write",
        scope: A_READ_ALONE,
        probe: "allowed/object",
        admitted: false,
    },
    Row {
        case: "every action of the service over every object of the bucket",
        scope: EVERY_ACTION_OF_THE_SERVICE,
        probe: "denied/object",
        admitted: true,
    },
    Row {
        case: "an explicit deny of the prefix inside a wildcard allow",
        scope: A_DENY_INSIDE_A_WILDCARD_ALLOW,
        probe: "denied/object",
        admitted: false,
    },
    Row {
        case: "a document that says nothing about the probed key at all",
        scope: NOTHING_ABOUT_THE_PROBE,
        probe: "allowed/object",
        admitted: false,
    },
];

/// What one row's machine was provisioned as, carried from the create phase to the read phase.
#[derive(Debug)]
struct Launched {
    row: Row,
    bucket: String,
    group: String,
}

#[test]
fn an_asg_guests_write_is_served_exactly_where_its_instance_roles_policy_covers_the_key() {
    std::thread::Builder::new()
        .name("asg-instance-role-scope".to_string())
        .stack_size(BOOT_STACK_SIZE)
        .spawn(|| {
            let engine: Arc<InMemoryEngine> = Arc::new(InMemoryEngine::new());
            let mut router = build_router(engine);
            // Signatures are not what this suite is about; the router still reads the SigV4
            // credential scope, which is where each call's Region comes from.
            router.set_request_authentication(false);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .build()
                .expect("a current-thread runtime");

            let subnet = seed_subnet(&router, &runtime);
            let image = image_id(&router, &runtime, AL2023_PARAMETER);
            create_bucket(&router, &runtime, OTHER_BUCKET);

            // Every group is created FIRST, so the rows' spans run side by side rather than one
            // after another.
            let mut launched: Vec<Launched> = Vec::new();
            for (index, row) in ROWS.iter().enumerate() {
                let bucket = format!("asgscope-bucket-{index}");
                create_bucket(&router, &runtime, &bucket);
                let profile = format!("asgscope-profile-{index}");
                create_profile(
                    &router,
                    &runtime,
                    row.case,
                    &profile,
                    &role_document(&bucket, row.scope),
                );
                let template = format!("asgscope-lt-{index}");
                create_launch_template(
                    &router,
                    &runtime,
                    row.case,
                    &template,
                    &image,
                    &profile,
                    &probe_program(&bucket, row.probe),
                );
                let group = format!("asgscope-group-{index}");
                create_group(&router, &runtime, row.case, &group, &template, &subnet);
                launched.push(Launched {
                    row: *row,
                    bucket,
                    group,
                });
            }

            for held in &launched {
                let case = held.row.case;
                let instance = in_service_instance(&router, &runtime, case, &held.group);
                // The report is the BARRIER: the machine's own program has run to its end, so
                // what the probed key holds below is an answer rather than a race.
                let written = object_once_written(
                    &router,
                    &runtime,
                    case,
                    &held.group,
                    &held.bucket,
                    REPORT_KEY,
                );
                let outcome = if held.row.admitted { MADE } else { REFUSED };
                let code = if held.row.admitted { "" } else { ACCESS_DENIED };
                let sentence = if held.row.admitted {
                    String::new()
                } else {
                    refusal_sentence()
                };
                // The report's first line is what the program observed about the call, and the
                // lines after it are the diagnostics the command wrote verbatim: the whole
                // sentence a refusal is reported in, and nothing at all for a call that was made.
                let expected = format!("{instance} {outcome} {code}\n{sentence}");
                assert_eq!(
                    written.trim_end(),
                    expected.trim_end(),
                    "case {case:?}: expected the report of s3://{}/{} to name the machine that \
                     ran, whether the write to {} was made, the code any refusal reported and \
                     the sentence it reported it in, got {written:?}",
                    held.bucket,
                    REPORT_KEY,
                    held.row.probe
                );
                let probed = get_object(&router, &runtime, &held.bucket, held.row.probe);
                if held.row.admitted {
                    assert_eq!(
                        probed.status, 200,
                        "case {case:?}: expected the object the guest wrote at s3://{}/{}, got \
                         {probed:?}",
                        held.bucket, held.row.probe
                    );
                    assert_eq!(
                        probed.text.trim_end(),
                        instance,
                        "case {case:?}: expected s3://{}/{} to hold the id of the machine that \
                         wrote it, got {:?}",
                        held.bucket,
                        held.row.probe,
                        probed.text
                    );
                } else {
                    assert_eq!(
                        probed.status, 404,
                        "case {case:?}: expected no object at s3://{}/{}, the write the role's \
                         policy does not cover, got {probed:?}",
                        held.bucket, held.row.probe
                    );
                }
            }
        })
        .expect("spawn the suite's sized thread")
        .join()
        .expect("the suite must run to its end");
}
