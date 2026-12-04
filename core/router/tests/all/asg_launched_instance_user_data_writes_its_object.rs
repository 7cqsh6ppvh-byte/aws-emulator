// SPDX-License-Identifier: CC0-1.0

//! What an instance an AUTO SCALING GROUP launched DOES: it boots, runs the user data its
//! launch template carries, and writes the object that program names into the account's own
//! object store — read back where a client reads it, through Amazon S3 itself.
//!
//! RULE under test: an instance is launched with the user data of its launch source whoever made
//! the launch, its guest runs that program when the clock brings the machine up, and an object
//! command of the AWS CLI in that program is performed as the role the instance profile carries
//! — so the object it names is the object `GetObject` then answers, and a command the role's
//! policies do not allow writes nothing. A capacity change of a group makes the launch, so a
//! client that creates the group and then watches the bucket sees the artefact appear without
//! calling either service again.
//!
//! This suite drives the ASSEMBLED router — every service mounted on one engine, as
//! `core/router/src/lib.rs` assembles it — because the chain crosses four of them: a client
//! builds the role and the instance profile through IAM, the bucket through Amazon S3, the
//! launch template through Amazon EC2, scales through Amazon EC2 Auto Scaling, and then reads
//! the object through Amazon S3. What the owning crate asserts beside it is narrower: the table
//! of command forms a boot program may use is
//! `services/service-com-amazonaws-ec2-amazonec2/tests/all/instance_guest_object_writes.rs`,
//! over launches Amazon EC2's own `RunInstances` made. What this suite adds is the same rule
//! over the GROUP's launch path, with no call to either service after the group is created.
//!
//! The rows differ along what the rule generalises over: HOW the group reaches its capacity (the
//! `DesiredCapacity` of the create itself, or `SetDesiredCapacity` afterwards) and whether the
//! key the program writes is one the role's policy covers.
//!
//! Nothing here waits a fixed time: every span crossed (the group's capacity change, Amazon
//! EC2's move to `running`, the boot that runs the program) is a stored due instant, so a case
//! LOOKS AGAIN until the condition holds or [`DEADLINE`] passes, and no assertion is made about
//! elapsed time. Every row's program writes a MARKER object under the prefix its role covers
//! before it writes the key the row is about, so the row that must write nothing is read only
//! once its OWN program has run — which is what makes "nothing was written" an answer rather
//! than a race.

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

/// The bucket every program writes into, and the one key prefix the role is scoped to.
const BUCKET: &str = "asg-boot-artifacts";
const ALLOWED_PREFIX: &str = "allowed";

/// The trust policy a role an instance runs as carries ("the IAM role … must trust the Amazon
/// EC2 service to assume it").
const EC2_TRUST_POLICY: &str = r#"{"Version":"2012-10-17","Statement":[{"Effect":"Allow","Principal":{"Service":"ec2.amazonaws.com"},"Action":"sts:AssumeRole"}]}"#;

/// The lifecycle state a group's instance reaches, and the health it reports.
const IN_SERVICE: &str = "InService";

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
async fn s3(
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

/// The boot program a launch template carries: the machine takes a metadata session token, reads
/// its own id from its metadata service, writes that id as the object at `marker` — a key the
/// role's policy always covers, which is the BARRIER a case waits at — and then as the object at
/// `key`, which is the artefact the row is about.
///
/// The token form is the one an image that requires a session token answers ("if the state is
/// `required`, you must send a session token with any instance metadata retrieval requests",
/// `InstanceMetadataOptionsResponse$HttpTokens`), and the one every image answers.
fn boot_program(marker: &str, key: &str) -> String {
    format!(
        "#!/bin/bash\n\
         TOKEN=$(curl -X PUT http://169.254.169.254/latest/api/token \
         -H \"X-aws-ec2-metadata-token-ttl-seconds: 21600\")\n\
         IID=$(curl -s -H \"X-aws-ec2-metadata-token: $TOKEN\" \
         http://169.254.169.254/latest/meta-data/instance-id)\n\
         echo $IID > /tmp/id\n\
         aws s3 cp /tmp/id s3://{BUCKET}/{marker} --region {REGION}\n\
         aws s3 cp /tmp/id s3://{BUCKET}/{key} --region {REGION}\n"
    )
}

/// How the group reaches the one instance of capacity it is to hold.
#[derive(Debug, Clone, Copy)]
enum Capacity {
    /// Declared on the create itself.
    AtCreate,
    /// Created empty and set by `SetDesiredCapacity` afterwards.
    RaisedByItsOwnCall,
}

/// One row: how the capacity is reached, the key the program writes, and whether the role's
/// policy covers that key.
#[derive(Debug, Clone, Copy)]
struct Row {
    case: &'static str,
    capacity: Capacity,
    /// The key the program writes, under the prefix the role covers or outside it.
    key: &'static str,
    /// Whether the object must appear.
    written: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "the capacity the create itself declares, under the prefix the role covers",
        capacity: Capacity::AtCreate,
        key: "allowed/at-create",
        written: true,
    },
    Row {
        case: "a capacity SetDesiredCapacity raised, under the prefix the role covers",
        capacity: Capacity::RaisedByItsOwnCall,
        key: "allowed/raised-afterwards",
        written: true,
    },
    Row {
        case: "a key outside the prefix the role covers",
        capacity: Capacity::AtCreate,
        key: "other/outside-the-grant",
        written: false,
    },
];

#[tokio::test]
async fn an_asg_launched_instance_writes_the_object_its_user_data_names() {
    let router = router();

    // The bucket the artefacts land in, through the service that owns objects.
    let (status, body) = s3(&router, "PUT", &format!("/{BUCKET}"), Bytes::new()).await;
    assert_eq!(
        status, 200,
        "setup: CreateBucket({BUCKET}) must be served, got {status} with {body}"
    );

    // The role the machines run as, scoped to one prefix, and the instance profile that carries
    // it — the chain a client provisions before it launches anything.
    let profile = "asg-boot-writer";
    iam(
        &router,
        "CreateRole",
        &[
            p("RoleName", profile),
            p("AssumeRolePolicyDocument", EC2_TRUST_POLICY),
        ],
    )
    .await;
    iam(
        &router,
        "PutRolePolicy",
        &[
            p("RoleName", profile),
            p("PolicyName", "artifact-writes"),
            p("PolicyDocument", scoped_to_the_prefix()),
        ],
    )
    .await;
    iam(
        &router,
        "CreateInstanceProfile",
        &[p("InstanceProfileName", profile)],
    )
    .await;
    iam(
        &router,
        "AddRoleToInstanceProfile",
        &[p("InstanceProfileName", profile), p("RoleName", profile)],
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
    let mut launched: Vec<(Row, String, String)> = Vec::new();
    for (index, row) in ROWS.iter().enumerate() {
        let template = format!("asg-boot-lt-{index}");
        // The key the row's own program always writes first, whatever the row is about: it is
        // under the prefix the role covers, so it lands for every row and is the BARRIER a case
        // waits at before it reads anything else.
        let marker = format!("{ALLOWED_PREFIX}/marker-{index}");
        ec2(
            &router,
            "CreateLaunchTemplate",
            &[
                p("LaunchTemplateName", template.clone()),
                data("ImageId", IMAGE_ID),
                data("InstanceType", INSTANCE_TYPE),
                data("IamInstanceProfile.Name", profile),
                data(
                    "UserData",
                    ::aws_smithy_types::base64::encode(boot_program(&marker, row.key)),
                ),
            ],
        )
        .await;
        let group = format!("asg-boot-group-{index}");
        let wanted = matches!(row.capacity, Capacity::AtCreate);
        asg(
            &router,
            "CreateAutoScalingGroup",
            &[
                p("AutoScalingGroupName", group.clone()),
                p("LaunchTemplate.LaunchTemplateName", template),
                p("MinSize", "0"),
                p("MaxSize", "1"),
                p("DesiredCapacity", if wanted { "1" } else { "0" }),
                p("VPCZoneIdentifier", subnet.clone()),
            ],
        )
        .await;
        if !wanted {
            asg(
                &router,
                "SetDesiredCapacity",
                &[
                    p("AutoScalingGroupName", group.clone()),
                    p("DesiredCapacity", "1"),
                ],
            )
            .await;
        }
        launched.push((*row, group, marker));
    }

    // The instance each group holds, which is also the identity its own program writes.
    let mut instances: Vec<(Row, String, String, String)> = Vec::new();
    for (row, group, marker) in &launched {
        let instance_id = in_service_instance(&router, row.case, group).await;
        instances.push((*row, group.clone(), marker.clone(), instance_id));
    }

    // The rows whose key the role covers: the object is there, and it holds the id of the very
    // instance the group launched — read from the group, not from the program.
    for (row, _, _, instance_id) in &instances {
        if !row.written {
            continue;
        }
        let written = object_once_written(&router, row.case, row.key).await;
        // The program wrote the id with `echo`, which closes the line it writes, so the
        // object's bytes are compared without that terminator.
        assert_eq!(
            written.trim_end(),
            *instance_id,
            "case {:?}: expected s3://{BUCKET}/{} to hold the launched instance's own id \
             {instance_id}, got {written:?}",
            row.case,
            row.key
        );
    }

    // And the row whose key it does not cover: nothing at that key, while the group goes on
    // reporting the very same instance in service. The barrier is this instance's OWN program —
    // the marker it wrote under the prefix the role covers — so the absence of the other object
    // is an answer rather than a race.
    for (row, group, marker, instance_id) in &instances {
        if row.written {
            continue;
        }
        let wrote = object_once_written(&router, row.case, marker).await;
        assert_eq!(
            wrote.trim_end(),
            *instance_id,
            "case {:?}: expected the marker s3://{BUCKET}/{marker} this instance's own program \
             wrote to hold {instance_id}, got {wrote:?}",
            row.case
        );
        let (status, body) = get_object(&router, row.key).await;
        assert_eq!(
            status, 404,
            "case {:?}: expected no object at s3://{BUCKET}/{}, got {status} with {body:?}",
            row.case, row.key
        );
        let served = in_service_instance(&router, row.case, group).await;
        assert_eq!(
            served, *instance_id,
            "case {:?}: expected the group {group} to go on reporting {instance_id} \
             {IN_SERVICE}, got {served}",
            row.case
        );
    }
}
