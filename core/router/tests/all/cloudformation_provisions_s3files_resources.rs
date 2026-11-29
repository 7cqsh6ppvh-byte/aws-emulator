// SPDX-License-Identifier: CC0-1.0

//! A CloudFormation stack that declares `AWS::S3Files::FileSystem`,
//! `AWS::S3Files::AccessPoint`, `AWS::S3Files::FileSystemPolicy` and
//! `AWS::S3Files::MountTarget` really creates each of them in the S3 Files control plane, and
//! the handles the stack publishes for them are the identities that service assigned.
//!
//! The rule under test: **a resource type CloudFormation publishes passes template validation
//! and is provisioned in the service that OWNS it, through that service's own public API; the
//! handle the stack publishes — what `Ref`, the type's identifier attribute and
//! `DescribeStackResource.PhysicalResourceId` return — is the identity that service ASSIGNED
//! where it assigns one; every attribute the type's "Return values" section publishes
//! therefore resolves, so every declared `Outputs` entry of a completed stack carries its
//! `OutputValue`; a create that service REFUSES fails the resource with that refusal rather
//! than being reported as a resource nothing created; and deleting the stack removes the
//! resource there.** For the S3 Files types those identities are the file system's ARN and the
//! access point's and mount target's `fsap-`/`fsmt-` ids: every member of that service's API
//! naming one of them is constrained to that form (`FileSystemId` is
//! `^(arn:aws[-a-z]*:s3files:[0-9a-z-:]+:file-system/fs-[0-9a-f]{17,40}|fs-[0-9a-f]{17,40})$`),
//! and none of the four types declares a name a rule could compute an identifier from. A FILE
//! SYSTEM POLICY is the one of the four that is no resource of that service's own: it is the
//! document ON a file system, so the file system is its whole identity.
//!
//! Five crates have to agree for that to hold — CloudFormation makes the calls, S3 Files
//! serves them, Amazon S3 owns the bucket a file system is scoped to, IAM the role it reaches
//! that bucket through, and Amazon EC2 the VPC and subnet a mount target is placed in — so the
//! suite lives beside the router: a crate-local test can only ever see one side of it.
//!
//! The rows differ along what the rule generalises over: how many of the four types one stack
//! declares, whether the template is written in JSON or YAML, whether the file system is
//! scoped to the whole bucket or to a prefix inside it, and the Region the stack is deployed
//! in. The refusal half is a row of the same rule: a file system over a bucket whose object
//! versioning is SUSPENDED, which S3 Files will not create and which CloudFormation reports on
//! the resource as the provider's quoted refusal under the `InvalidRequest` handler class.
//!
//! No expected value is read out of the answer being checked: each is either what the row's
//! own template declares, or what the OWNING service reports for the resource. The assigned
//! identifiers are never written down — what is asserted about one is its FORM, that S3 Files
//! resolves it, and that it is not the `<stack>-<logical id>-<suffix>` name CloudFormation
//! computes for a resource whose own service names it.
//!
//! The awsQuery form encoder and the XML element readers are this test crate's own
//! ([`crate::query_wire`]), not another copy.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::query_wire::{element, elements, members_of, opt_element, outputs_of};

/// How long one poll waits before the next, and how many are made.
///
/// A stack's own status transitions and the `creating` -> `available` transition S3 Files owes
/// each resource are due on their clocks, so the suite waits for the CONDITION rather than for
/// a span, with a deadline generous enough for a loaded host.
const POLL_INTERVAL: Duration = Duration::from_millis(50);
/// See [`POLL_INTERVAL`].
const POLLS: usize = 1_200;

/// S3 Files' signing name, which is what routes a request to it (that model's `sigv4Name` and
/// `awsService.endpointPrefix`).
const S3FILES_SIGNING_NAME: &str = "s3files";

/// The sentence S3 Files refuses a file system over a bucket whose object versioning is not
/// enabled with, which is what CloudFormation quotes on the failed resource.
const VERSIONING_REQUIRED: &str =
    "Your bucket must have versioning enabled to create a file system.";

/// The `HandlerErrorCode` class that refusal is reported under: the REQUEST the declaration
/// asked for is one that service will not carry out.
const INVALID_REQUEST: &str = "InvalidRequest";

/// The status S3 Files reports a resource of its own ready in (`LifeCycleState`).
const AVAILABLE: &str = "available";

/// The emulator with the five services this suite exercises, mounted on ONE engine exactly as
/// `core/router/src/lib.rs` mounts them. Request authentication is off, as in every other
/// suite here; the in-process callback CloudFormation makes signs its request either way (the
/// credential scope is what routes it).
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_s3_amazons3::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_s3files_s3files::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service` in `region`, which is
/// what routes the request and what each handler reads its Region from.
fn authorization(service: &str, region: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{region}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one CloudFormation operation over its awsQuery wire, signed for `region`.
async fn cloudformation(
    router: &MultiServiceRouter,
    region: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version=2010-05-15");
    for (key, value) in members {
        body.push('&');
        body.push_str(&super::query_wire::form_encode(key));
        body.push('=');
        body.push_str(&super::query_wire::form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("cloudformation.{region}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization("cloudformation", region))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let payload = String::from_utf8_lossy(response.body()).to_string();
    (status, payload)
}

/// Call one S3 Files operation over the `restJson1` binding its model declares, signed for
/// `region`.
async fn s3files(
    router: &MultiServiceRouter,
    region: &str,
    method: &str,
    path: &str,
) -> (u16, Value) {
    let host = format!("{S3FILES_SIGNING_NAME}.{region}.amazonaws.com");
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host)
        .header(
            "authorization",
            authorization(S3FILES_SIGNING_NAME, region),
        )
        .body(Bytes::new())
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let answered: Value = if response.body().is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(response.body()).unwrap_or(Value::Null)
    };
    (status, answered)
}

/// Wait for `stack` to report `wanted`, looking again until it does or the deadline passes. A
/// stack that reaches another TERMINAL status fails the suite at once, quoting the answer: the
/// reason a resource failed is in it.
async fn wait_for_stack_status(
    router: &MultiServiceRouter,
    region: &str,
    stack: &str,
    wanted: &str,
) -> String {
    let mut body = String::new();
    for _ in 0..POLLS {
        let (status, reported) =
            cloudformation(router, region, "DescribeStacks", &[("StackName", stack)]).await;
        assert_eq!(
            status, 200,
            "DescribeStacks {stack:?}: expected HTTP 200, got {status} with body {reported}"
        );
        body = reported;
        let reached = opt_element(&body, "StackStatus").unwrap_or_default();
        if reached == wanted {
            return body;
        }
        assert!(
            reached.ends_with("_IN_PROGRESS"),
            "stack {stack:?}: expected {wanted:?}, got {reached:?} with answer {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("stack {stack:?} never reached {wanted:?}; last answer was {body}");
}

/// Wait for `stack` to reach any TERMINAL status, which is what a deployment that fails ends
/// in, and answer that status with the answer it was read from.
async fn wait_for_terminal_status(
    router: &MultiServiceRouter,
    region: &str,
    stack: &str,
) -> (String, String) {
    let mut body = String::new();
    for _ in 0..POLLS {
        let (status, reported) =
            cloudformation(router, region, "DescribeStacks", &[("StackName", stack)]).await;
        assert_eq!(
            status, 200,
            "DescribeStacks {stack:?}: expected HTTP 200, got {status} with body {reported}"
        );
        body = reported;
        let reached = opt_element(&body, "StackStatus").unwrap_or_default();
        if !reached.ends_with("_IN_PROGRESS") && !reached.is_empty() {
            return (reached, body);
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("stack {stack:?} never reached a terminal status; last answer was {body}");
}

/// Wait until `stack` is gone, which is what a `DeleteStack` owes.
async fn wait_until_stack_is_gone(router: &MultiServiceRouter, region: &str, stack: &str) {
    let mut body = String::new();
    for _ in 0..POLLS {
        let (status, reported) =
            cloudformation(router, region, "DescribeStacks", &[("StackName", stack)]).await;
        if status == 400 {
            return;
        }
        body = reported;
        let reached = opt_element(&body, "StackStatus").unwrap_or_default();
        assert_ne!(
            reached, "DELETE_FAILED",
            "stack {stack:?}: expected its deletion to go through, got {body}"
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("stack {stack:?} was never deleted; last answer was {body}");
}

/// One output of a `DescribeStacks` answer, or a panic naming the case and what was there —
/// which is what a missing `OutputValue` reads as, since the map is built from the pairs that
/// carry both members.
fn output(outputs: &BTreeMap<String, String>, key: &str, case: &str) -> String {
    outputs
        .get(key)
        .cloned()
        .unwrap_or_else(|| panic!("case {case:?}: expected an output {key:?}, got {outputs:?}"))
}

/// The physical resource id `DescribeStackResource` reports for `logical_id`.
async fn physical_resource_id(
    router: &MultiServiceRouter,
    region: &str,
    stack: &str,
    logical_id: &str,
) -> String {
    let (status, body) = cloudformation(
        router,
        region,
        "DescribeStackResource",
        &[("StackName", stack), ("LogicalResourceId", logical_id)],
    )
    .await;
    assert_eq!(
        status, 200,
        "DescribeStackResource {logical_id:?}: expected HTTP 200, got {status} with body {body}"
    );
    element(&body, "PhysicalResourceId")
}

/// Whether `id` has the shape of an identifier S3 Files assigns: the type's own prefix, then
/// 17 to 40 lowercase hexadecimal digits — the form every member of that service's API naming
/// one of its resources is constrained to.
fn is_assigned_id(prefix: &str, id: &str) -> bool {
    let Some(digits) = id.strip_prefix(prefix) else {
        return false;
    };
    (17..=40).contains(&digits.chars().count())
        && digits
            .chars()
            .all(|digit| digit.is_ascii_digit() || ('a'..='f').contains(&digit))
}

/// The bare identifier a handle ends in, which is what that service's per-resource reads take
/// in their path: an ARN carries the id as its last segment, and a bare id is already it.
fn bare_id(handle: &str) -> String {
    handle
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .to_string()
}

/// The file system S3 Files reports for `handle`, through its own read.
async fn read_file_system(
    router: &MultiServiceRouter,
    region: &str,
    handle: &str,
    case: &str,
) -> Value {
    let (status, answered) = s3files(
        router,
        region,
        "GET",
        &format!("/file-systems/{}", bare_id(handle)),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from GetFileSystem on the handle the stack \
         published ({handle}), got {status} with body {answered}"
    );
    answered
}

/// The access point S3 Files reports for `handle`.
async fn read_access_point(
    router: &MultiServiceRouter,
    region: &str,
    handle: &str,
    case: &str,
) -> Value {
    let (status, answered) = s3files(
        router,
        region,
        "GET",
        &format!("/access-points/{}", bare_id(handle)),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from GetAccessPoint on the handle the stack \
         published ({handle}), got {status} with body {answered}"
    );
    answered
}

/// The mount target S3 Files reports for `handle`.
async fn read_mount_target(
    router: &MultiServiceRouter,
    region: &str,
    handle: &str,
    case: &str,
) -> Value {
    let (status, answered) =
        s3files(router, region, "GET", &format!("/mount-targets/{handle}")).await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from GetMountTarget on the handle the stack \
         published ({handle}), got {status} with body {answered}"
    );
    answered
}

/// Every file system the account holds in `region`, which is what says a refused create left
/// nothing behind and which is the page `ListFileSystems` answers for the bucket.
async fn all_file_systems(router: &MultiServiceRouter, region: &str) -> Vec<Value> {
    let (status, answered) = s3files(router, region, "GET", "/file-systems").await;
    assert_eq!(
        status, 200,
        "expected HTTP 200 from ListFileSystems, got {status} with body {answered}"
    );
    answered["fileSystems"]
        .as_array()
        .cloned()
        .unwrap_or_default()
}

/// The `ResourceStatusReason` of the event `logical_id` reached `reported` in, looked for
/// again until the stack has recorded it or the polls run out.
async fn failure_reason(
    router: &MultiServiceRouter,
    region: &str,
    stack: &str,
    logical_id: &str,
    reported: &str,
) -> String {
    for _ in 0..POLLS {
        let (status, body) =
            cloudformation(router, region, "DescribeStackEvents", &[("StackName", stack)]).await;
        assert_eq!(
            status, 200,
            "DescribeStackEvents {stack:?}: expected HTTP 200, got {status} with body {body}"
        );
        let found = members_of(&body).into_iter().find_map(|member| {
            let named = elements(member, "LogicalResourceId")
                .into_iter()
                .next()
                .is_some_and(|named| named == logical_id);
            let at = elements(member, "ResourceStatus")
                .into_iter()
                .next()
                .is_some_and(|status| status == reported);
            (named && at)
                .then(|| elements(member, "ResourceStatusReason").into_iter().next())
                .flatten()
                .filter(|reason| !reason.is_empty())
        });
        if let Some(reason) = found {
            return reason;
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
    panic!("stack {stack:?}: {logical_id} recorded no {reported} reason");
}

/// The provider exception a `ResourceStatusReason` quotes, and the `HandlerErrorCode` class it
/// reports beside it — the one envelope CloudFormation reports a resource provider's answer in.
fn quoted_and_class(case: &str, reason: &str) -> (String, String) {
    const OPENS: &str = "Resource handler returned message: \"";
    const TOKEN: &str = "\" (RequestToken: ";
    const CLASS: &str = "HandlerErrorCode: ";
    let rest = reason.strip_prefix(OPENS).unwrap_or_else(|| {
        panic!("case {case:?}: expected the reason to open with {OPENS:?}, got {reason:?}")
    });
    let (quoted, tail) = rest.split_once(TOKEN).unwrap_or_else(|| {
        panic!("case {case:?}: expected a quoted exception and a RequestToken, got {reason:?}")
    });
    let class = tail
        .split_once(CLASS)
        .and_then(|(_, class)| class.strip_suffix(')'))
        .unwrap_or_else(|| panic!("case {case:?}: expected a HandlerErrorCode, got {reason:?}"));
    (quoted.to_string(), class.to_string())
}

/// What the rule says S3 Files must hold for one row's estate.
struct Row {
    case: &'static str,
    /// The Region the row deploys in, which is the Region the estate is created in.
    region: &'static str,
    /// The stack name the row deploys under.
    stack: &'static str,
    /// The template body, in the language the row writes it in.
    template: &'static str,
    /// What the file system's declaration states, as S3 Files reports it back: the prefix it
    /// is scoped to (the empty string for the whole bucket), and the `Name` tag its own tag
    /// property states, which is what that service reports as the file system's `name`.
    prefix: &'static str,
    name_tag: &'static str,
    /// Whether the row declares an access point, a policy and a mount target beside the file
    /// system.
    declares_access_point: bool,
    declares_policy: bool,
    declares_mount_target: bool,
}

const ROWS: &[Row] = &[
    Row {
        case: "a file system alone, over the whole bucket, in JSON",
        region: "us-east-1",
        stack: "s3files-file-system-stack",
        template: r#"{
          "AWSTemplateFormatVersion": "2010-09-09",
          "Resources": {
            "Bucket": {
              "Type": "AWS::S3::Bucket",
              "Properties": {"VersioningConfiguration": {"Status": "Enabled"}}
            },
            "Role": {
              "Type": "AWS::IAM::Role",
              "Properties": {
                "AssumeRolePolicyDocument": {
                  "Version": "2012-10-17",
                  "Statement": [{
                    "Effect": "Allow",
                    "Principal": {"Service": "s3files.amazonaws.com"},
                    "Action": "sts:AssumeRole"
                  }]
                }
              }
            },
            "Fs": {
              "Type": "AWS::S3Files::FileSystem",
              "Properties": {
                "Bucket": {"Fn::GetAtt": ["Bucket", "Arn"]},
                "RoleArn": {"Fn::GetAtt": ["Role", "Arn"]},
                "Tags": [{"Key": "Name", "Value": "shared-state"}]
              }
            }
          },
          "Outputs": {
            "BucketArn": {"Value": {"Fn::GetAtt": ["Bucket", "Arn"]}},
            "RoleArn": {"Value": {"Fn::GetAtt": ["Role", "Arn"]}},
            "FsRef": {"Value": {"Ref": "Fs"}},
            "FsId": {"Value": {"Fn::GetAtt": ["Fs", "FileSystemId"]}},
            "FsArn": {"Value": {"Fn::GetAtt": ["Fs", "FileSystemArn"]}},
            "FsStatus": {"Value": {"Fn::GetAtt": ["Fs", "Status"]}}
          }
        }"#,
        prefix: "",
        name_tag: "shared-state",
        declares_access_point: false,
        declares_policy: false,
        declares_mount_target: false,
    },
    Row {
        case: "the whole estate — a versioned bucket, a role, a prefixed file system, an \
               access point, a resource policy, a VPC, a subnet, a security group and a \
               mount target — in YAML",
        region: "eu-west-1",
        stack: "s3files-estate-stack",
        template: concat!(
            "Resources:\n",
            "  Bucket:\n",
            "    Type: AWS::S3::Bucket\n",
            "    Properties:\n",
            "      VersioningConfiguration:\n",
            "        Status: Enabled\n",
            "  Role:\n",
            "    Type: AWS::IAM::Role\n",
            "    Properties:\n",
            "      AssumeRolePolicyDocument:\n",
            "        Version: '2012-10-17'\n",
            "        Statement:\n",
            "          - Effect: Allow\n",
            "            Principal:\n",
            "              Service: s3files.amazonaws.com\n",
            "            Action: sts:AssumeRole\n",
            "  Vpc:\n",
            "    Type: AWS::EC2::VPC\n",
            "    Properties:\n",
            "      CidrBlock: 10.40.0.0/16\n",
            "  Subnet:\n",
            "    Type: AWS::EC2::Subnet\n",
            "    Properties:\n",
            "      VpcId: !Ref Vpc\n",
            "      CidrBlock: 10.40.1.0/24\n",
            "      AvailabilityZone: eu-west-1a\n",
            "  Sg:\n",
            "    Type: AWS::EC2::SecurityGroup\n",
            "    Properties:\n",
            "      GroupDescription: the group the mount target answers in\n",
            "      VpcId: !Ref Vpc\n",
            "  Fs:\n",
            "    Type: AWS::S3Files::FileSystem\n",
            "    Properties:\n",
            "      Bucket: !GetAtt Bucket.Arn\n",
            "      RoleArn: !GetAtt Role.Arn\n",
            "      Prefix: data/\n",
            "      Tags:\n",
            "        - Key: Name\n",
            "          Value: app-state\n",
            "  Ap:\n",
            "    Type: AWS::S3Files::AccessPoint\n",
            "    Properties:\n",
            "      FileSystemId: !Ref Fs\n",
            "      PosixUser:\n",
            "        Uid: \"1001\"\n",
            "        Gid: \"1001\"\n",
            "      RootDirectory:\n",
            "        Path: /app\n",
            "        CreationPermissions:\n",
            "          OwnerUid: \"1001\"\n",
            "          OwnerGid: \"1001\"\n",
            "          Permissions: \"0755\"\n",
            "      Tags:\n",
            "        - Key: Name\n",
            "          Value: app-access\n",
            "  Policy:\n",
            "    Type: AWS::S3Files::FileSystemPolicy\n",
            "    Properties:\n",
            "      FileSystemId: !Ref Fs\n",
            "      Policy:\n",
            "        Version: '2012-10-17'\n",
            "        Statement:\n",
            "          - Effect: Allow\n",
            "            Principal:\n",
            "              AWS: '*'\n",
            "            Action: s3files:ClientMount\n",
            "  Mt:\n",
            "    Type: AWS::S3Files::MountTarget\n",
            "    Properties:\n",
            "      FileSystemId: !Ref Fs\n",
            "      SubnetId: !Ref Subnet\n",
            "      SecurityGroups:\n",
            "        - !Ref Sg\n",
            "Outputs:\n",
            "  BucketArn:\n",
            "    Value: !GetAtt Bucket.Arn\n",
            "  RoleArn:\n",
            "    Value: !GetAtt Role.Arn\n",
            "  FsRef:\n",
            "    Value: !Ref Fs\n",
            "  FsId:\n",
            "    Value: !GetAtt Fs.FileSystemId\n",
            "  FsArn:\n",
            "    Value: !GetAtt Fs.FileSystemArn\n",
            "  FsStatus:\n",
            "    Value: !GetAtt Fs.Status\n",
            "  ApRef:\n",
            "    Value: !Ref Ap\n",
            "  ApId:\n",
            "    Value: !GetAtt Ap.AccessPointId\n",
            "  ApArn:\n",
            "    Value: !GetAtt Ap.AccessPointArn\n",
            "  ApStatus:\n",
            "    Value: !GetAtt Ap.Status\n",
            "  PolicyRef:\n",
            "    Value: !Ref Policy\n",
            "  MtRef:\n",
            "    Value: !Ref Mt\n",
            "  MtId:\n",
            "    Value: !GetAtt Mt.MountTargetId\n",
            "  MtStatus:\n",
            "    Value: !GetAtt Mt.Status\n",
            "  MtVpc:\n",
            "    Value: !GetAtt Mt.VpcId\n",
            "  SubnetId:\n",
            "    Value: !Ref Subnet\n",
            "  SgId:\n",
            "    Value: !Ref Sg\n",
        ),
        prefix: "data/",
        name_tag: "app-state",
        declares_access_point: true,
        declares_policy: true,
        declares_mount_target: true,
    },
];

/// Every row: each S3 Files resource the template declares is created in that control plane,
/// the handle the stack publishes for it is the identity that service assigned, every declared
/// output carries its value, and deleting the stack releases the resources there.
#[tokio::test]
async fn a_stack_provisions_the_s3files_estate_its_template_declares() {
    let router = build_router();

    for row in ROWS {
        let case = row.case;
        let region = row.region;
        let stack = row.stack;

        let (status, body) = cloudformation(
            &router,
            region,
            "CreateStack",
            &[
                ("StackName", stack),
                ("TemplateBody", row.template),
                // The template declares an IAM role, which is what this acknowledges.
                ("Capabilities.member.1", "CAPABILITY_IAM"),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
        );

        let described = wait_for_stack_status(&router, region, stack, "CREATE_COMPLETE").await;
        let outputs = outputs_of(&described);

        // Every declared output is reported WITH its value: an entry carrying a key and no
        // value is what a client reading `o['OutputValue']` breaks on.
        let mut declared_outputs: Vec<&str> =
            vec!["BucketArn", "RoleArn", "FsRef", "FsId", "FsArn", "FsStatus"];
        if row.declares_access_point {
            declared_outputs.extend(["ApRef", "ApId", "ApArn", "ApStatus"]);
        }
        if row.declares_policy {
            declared_outputs.push("PolicyRef");
        }
        if row.declares_mount_target {
            declared_outputs.extend(["MtRef", "MtId", "MtStatus", "MtVpc", "SubnetId", "SgId"]);
        }
        for key in &declared_outputs {
            let value = output(&outputs, key, case);
            assert!(
                !value.is_empty(),
                "case {case:?}: expected the output {key:?} to carry a value, got {value:?}"
            );
        }

        // THE FILE SYSTEM: the published handle is the ARN S3 Files assigned — not the
        // `<stack>-<logical id>-<suffix>` name CloudFormation computes for a resource whose
        // own service does not name it — and it is the same handle `Ref`, the type's ARN
        // attribute and the per-resource read all report.
        let file_system_arn = output(&outputs, "FsRef", case);
        let file_system_id = output(&outputs, "FsId", case);
        assert!(
            is_assigned_id("fs-", &file_system_id),
            "case {case:?}: expected the file system's FileSystemId to be the fs- id S3 Files \
             assigned, got {file_system_id:?}"
        );
        assert!(
            !file_system_arn.contains(stack),
            "case {case:?}: expected the published handle to be the assigned identity rather \
             than a name built from the stack, got {file_system_arn:?}"
        );
        assert_eq!(
            output(&outputs, "FsArn", case),
            file_system_arn,
            "case {case:?}: expected Ref and FileSystemArn to be the one handle"
        );
        assert_eq!(
            physical_resource_id(&router, region, stack, "Fs").await,
            file_system_arn,
            "case {case:?}: expected the physical resource id to be the assigned ARN"
        );

        // S3 Files itself resolves that handle, and reports the declaration back.
        let reported = read_file_system(&router, region, &file_system_arn, case).await;
        for (member, expected) in [
            ("fileSystemId", json!(file_system_id.clone())),
            ("fileSystemArn", json!(file_system_arn.clone())),
            ("bucket", json!(output(&outputs, "BucketArn", case))),
            ("roleArn", json!(output(&outputs, "RoleArn", case))),
            ("prefix", json!(row.prefix)),
            ("name", json!(row.name_tag)),
            ("status", json!(AVAILABLE)),
        ] {
            assert_eq!(
                reported[member], expected,
                "case {case:?}: expected the file system's {member} to be {expected}, got {:?}",
                reported[member]
            );
        }
        assert_eq!(
            output(&outputs, "FsStatus", case),
            AVAILABLE,
            "case {case:?}: expected the Status output to be the status S3 Files reports"
        );
        // The declaration's own tag reached that service beside the stack's propagated ones,
        // and the reserved namespace CloudFormation keeps its provenance in is not among them:
        // no public call of that service writes a key in it.
        let reported_tags: BTreeMap<String, String> = reported["tags"]
            .as_array()
            .cloned()
            .unwrap_or_default()
            .iter()
            .filter_map(|tag| {
                Some((
                    tag["key"].as_str()?.to_string(),
                    tag["value"].as_str()?.to_string(),
                ))
            })
            .collect();
        assert_eq!(
            reported_tags.get("Name").map(String::as_str),
            Some(row.name_tag),
            "case {case:?}: expected the declared Name tag on the file system, got \
             {reported_tags:?}"
        );
        assert!(
            !reported_tags.keys().any(|key| key.starts_with("aws:")),
            "case {case:?}: expected no reserved tag key on the file system, got \
             {reported_tags:?}"
        );
        // And it is the single entry `ListFileSystems` pages for the account's bucket.
        let listed = all_file_systems(&router, region).await;
        assert_eq!(
            listed.len(),
            1,
            "case {case:?}: expected the one file system the stack created, got {listed:?}"
        );

        // THE ACCESS POINT, where the row declares one: the same rule one resource along, with
        // the `fsap-` id that service assigned as this type's identity and the ARN built on it
        // published beside it.
        if row.declares_access_point {
            let access_point_id = output(&outputs, "ApRef", case);
            assert!(
                is_assigned_id("fsap-", &access_point_id),
                "case {case:?}: expected the access point's Ref to be the fsap- id S3 Files \
                 assigned, got {access_point_id:?}"
            );
            assert_eq!(
                output(&outputs, "ApId", case),
                access_point_id,
                "case {case:?}: expected Ref and AccessPointId to be the one handle"
            );
            let reported = read_access_point(&router, region, &access_point_id, case).await;
            assert_eq!(
                output(&outputs, "ApArn", case),
                reported["accessPointArn"].as_str().unwrap_or_default(),
                "case {case:?}: expected the AccessPointArn output to be the ARN S3 Files \
                 reports, got {:?}",
                reported["accessPointArn"]
            );
            assert_eq!(
                reported["fileSystemId"],
                json!(file_system_id.clone()),
                "case {case:?}: expected the access point to be on the declared file system, \
                 got {:?}",
                reported["fileSystemId"]
            );
            assert_eq!(
                reported["rootDirectory"]["path"],
                json!("/app"),
                "case {case:?}: expected the declared root directory, got {:?}",
                reported["rootDirectory"]
            );
            // The POSIX identifiers the type publishes as STRINGS reach S3 Files as the
            // numbers its own model types them as, at every depth the declaration nests them.
            // The declaration names no secondary group, and `PosixUser$secondaryGids` is
            // optional with no default, so the identity carries no such list.
            assert_eq!(
                reported["posixUser"],
                json!({"uid": 1001, "gid": 1001}),
                "case {case:?}: expected the declared POSIX user as the numbers that service \
                 types them as, got {:?}",
                reported["posixUser"]
            );
            assert_eq!(
                reported["rootDirectory"]["creationPermissions"],
                json!({"ownerUid": 1001, "ownerGid": 1001, "permissions": "0755"}),
                "case {case:?}: expected the declared creation permissions, got {:?}",
                reported["rootDirectory"]["creationPermissions"]
            );
            assert_eq!(
                output(&outputs, "ApStatus", case),
                AVAILABLE,
                "case {case:?}: expected the access point's Status output to be the status S3 \
                 Files reports"
            );
            // And it is the single entry `ListAccessPoints` pages for its file system, under
            // the same pair of handles the stack published.
            let (status, answered) = s3files(
                &router,
                region,
                "GET",
                &format!("/access-points?fileSystemId={}", bare_id(&file_system_arn)),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 from ListAccessPoints, got {status} with \
                 body {answered}"
            );
            let listed: Vec<(String, String)> = answered["accessPoints"]
                .as_array()
                .cloned()
                .unwrap_or_default()
                .iter()
                .filter_map(|entry| {
                    Some((
                        entry["accessPointId"].as_str()?.to_string(),
                        entry["accessPointArn"].as_str()?.to_string(),
                    ))
                })
                .collect();
            assert_eq!(
                listed,
                vec![(access_point_id.clone(), output(&outputs, "ApArn", case))],
                "case {case:?}: expected the one declared access point under the handles the \
                 stack published, got {answered:?}"
            );
        }

        // THE POLICY: the resource IS the document on the file system, so its handle is the
        // file system it was put on and the whole declared document reads back there.
        if row.declares_policy {
            assert_eq!(
                output(&outputs, "PolicyRef", case),
                file_system_arn,
                "case {case:?}: expected the policy's Ref to be the file system it is on"
            );
            let (status, answered) = s3files(
                &router,
                region,
                "GET",
                &format!("/file-systems/{}/policy", bare_id(&file_system_arn)),
            )
            .await;
            assert_eq!(
                status, 200,
                "case {case:?}: expected HTTP 200 from GetFileSystemPolicy, got {status} with \
                 body {answered}"
            );
            let document: Value =
                serde_json::from_str(answered["policy"].as_str().unwrap_or_default())
                    .unwrap_or(Value::Null);
            assert_eq!(
                document,
                json!({
                    "Version": "2012-10-17",
                    "Statement": [{
                        "Effect": "Allow",
                        "Principal": {"AWS": "*"},
                        "Action": "s3files:ClientMount"
                    }]
                }),
                "case {case:?}: expected the declared document to read back whole, got \
                 {answered:?}"
            );
        }

        // THE MOUNT TARGET: its id is the `fsmt-` one that service assigned, and the VPC the
        // stack publishes is the one S3 Files read off the declared subnet.
        if row.declares_mount_target {
            let mount_target_id = output(&outputs, "MtRef", case);
            assert!(
                is_assigned_id("fsmt-", &mount_target_id),
                "case {case:?}: expected the mount target's Ref to be the fsmt- id S3 Files \
                 assigned, got {mount_target_id:?}"
            );
            assert_eq!(
                output(&outputs, "MtId", case),
                mount_target_id,
                "case {case:?}: expected Ref and MountTargetId to be the one handle"
            );
            let reported = read_mount_target(&router, region, &mount_target_id, case).await;
            assert_eq!(
                reported["fileSystemId"],
                json!(file_system_id.clone()),
                "case {case:?}: expected the mount target to be on the declared file system, \
                 got {:?}",
                reported["fileSystemId"]
            );
            assert_eq!(
                reported["subnetId"],
                json!(output(&outputs, "SubnetId", case)),
                "case {case:?}: expected the declared subnet, got {:?}",
                reported["subnetId"]
            );
            assert_eq!(
                reported["securityGroups"],
                json!([output(&outputs, "SgId", case)]),
                "case {case:?}: expected the declared security group, got {:?}",
                reported["securityGroups"]
            );
            assert_eq!(
                output(&outputs, "MtVpc", case),
                reported["vpcId"].as_str().unwrap_or_default(),
                "case {case:?}: expected the VpcId output to be the VPC S3 Files read off the \
                 subnet, got {:?}",
                reported["vpcId"]
            );
            assert_eq!(
                output(&outputs, "MtStatus", case),
                AVAILABLE,
                "case {case:?}: expected the mount target's Status output to be the status S3 \
                 Files reports"
            );
        }

        // Deleting the stack releases the estate in S3 Files: the handle it published no
        // longer resolves there.
        let (status, body) =
            cloudformation(&router, region, "DeleteStack", &[("StackName", stack)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DeleteStack, got {status} with body {body}"
        );
        wait_until_stack_is_gone(&router, region, stack).await;
        let (status, answered) = s3files(
            &router,
            region,
            "GET",
            &format!("/file-systems/{}", bare_id(&file_system_arn)),
        )
        .await;
        assert_eq!(
            (status, answered["errorCode"].as_str()),
            (404, Some("ResourceNotFoundException")),
            "case {case:?}: expected S3 Files to hold no file system once the stack is \
             deleted, got {status} with body {answered}"
        );
        assert_eq!(
            answered["message"].as_str(),
            Some("File system does not exist."),
            "case {case:?}: expected that service's own sentence for a file system it does \
             not hold, got {answered:?}"
        );
    }
}

/// A declaration S3 Files REFUSES fails the resource with that service's own sentence, rolls
/// the stack back, and leaves nothing behind: a bucket whose object versioning is SUSPENDED is
/// one that service will not back a file system with.
#[tokio::test]
async fn a_declaration_s3_files_refuses_leaves_no_file_system_behind() {
    let router = build_router();
    let region = "us-west-2";
    let stack = "s3files-unversioned-bucket";
    let case = "a bucket whose object versioning is suspended";
    let template = r#"{
      "Resources": {
        "Bucket": {
          "Type": "AWS::S3::Bucket",
          "Properties": {"VersioningConfiguration": {"Status": "Suspended"}}
        },
        "Role": {
          "Type": "AWS::IAM::Role",
          "Properties": {
            "AssumeRolePolicyDocument": {
              "Version": "2012-10-17",
              "Statement": [{
                "Effect": "Allow",
                "Principal": {"Service": "s3files.amazonaws.com"},
                "Action": "sts:AssumeRole"
              }]
            }
          }
        },
        "Fs": {
          "Type": "AWS::S3Files::FileSystem",
          "Properties": {
            "Bucket": {"Fn::GetAtt": ["Bucket", "Arn"]},
            "RoleArn": {"Fn::GetAtt": ["Role", "Arn"]}
          }
        }
      },
      "Outputs": {"FsRef": {"Value": {"Ref": "Fs"}}}
    }"#;

    let (status, body) = cloudformation(
        &router,
        region,
        "CreateStack",
        &[
            ("StackName", stack),
            ("TemplateBody", template),
            ("Capabilities.member.1", "CAPABILITY_IAM"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
    );

    let (reached, body) = wait_for_terminal_status(&router, region, stack).await;
    assert_eq!(
        reached, "ROLLBACK_COMPLETE",
        "case {case:?}: expected the refused create to roll the stack back, got {reached:?} \
         with answer {body}"
    );
    let reason = failure_reason(&router, region, stack, "Fs", "CREATE_FAILED").await;
    let (quoted, class) = quoted_and_class(case, &reason);
    // What the provider reports is the exception its own SDK raised: that service's sentence,
    // then the SDK's diagnostic of the refused call. The ids and the attempt count inside the
    // diagnostic are the call's own, so only the fixed parts are asserted.
    assert!(
        quoted.starts_with(VERSIONING_REQUIRED),
        "case {case:?}: expected the quoted refusal to open with S3 Files' own sentence for an \
         unversioned bucket, got {quoted:?}"
    );
    assert!(
        quoted.contains("(Service: S3Files, Status Code: 400, Request ID: ")
            && quoted.contains("(SDK Attempt Count: "),
        "case {case:?}: expected that service's SDK diagnostic after the sentence, got \
         {quoted:?}"
    );
    assert_eq!(
        class, INVALID_REQUEST,
        "case {case:?}: expected the class a refused REQUEST falls in, got {class:?}"
    );
    let held = all_file_systems(&router, region).await;
    assert!(
        held.is_empty(),
        "case {case:?}: expected a refused create to leave no file system behind, got {held:?}"
    );
}

/// A template declaring one of the four types is ADMITTED rather than refused for an
/// unrecognised type, and a near miss of one is still refused — which is the half of the rule
/// the type registry owns: `CreateStack` answers a `StackId` for a type CloudFormation
/// publishes, and HTTP 400 `ValidationError` naming the types it does not recognise for one it
/// does not.
#[tokio::test]
async fn the_registry_admits_the_published_types_and_still_refuses_a_near_miss() {
    let router = build_router();
    let region = "ap-south-1";

    let declarable: &[&str] = &[
        "AWS::S3Files::FileSystem",
        "AWS::S3Files::AccessPoint",
        "AWS::S3Files::FileSystemPolicy",
        "AWS::S3Files::MountTarget",
    ];
    for (index, resource_type) in declarable.iter().enumerate() {
        let stack = format!("s3files-validation-{index}");
        // The declaration is validated before anything is provisioned, and this suite only
        // asks whether the TYPE is admitted — so the change set the template is submitted as
        // is validated and then left alone, which creates nothing in any service.
        let template = format!(
            r#"{{"Resources": {{"R": {{"Type": "{resource_type}", "Properties": {{}}}}}}}}"#
        );
        let (status, body) = cloudformation(
            &router,
            region,
            "CreateChangeSet",
            &[
                ("StackName", stack.as_str()),
                ("ChangeSetName", "a-change-set"),
                ("ChangeSetType", "CREATE"),
                ("TemplateBody", template.as_str()),
            ],
        )
        .await;
        assert_eq!(
            status, 200,
            "case {resource_type:?}: expected the type to pass template validation, got \
             {status} with body {body}"
        );
    }

    // And a near miss of a published type is still refused, with the bracketed list naming it:
    // the registry is the set of types CloudFormation publishes, not a namespace prefix.
    let near_miss = "AWS::S3Files::FileSystems";
    let template =
        format!(r#"{{"Resources": {{"R": {{"Type": "{near_miss}", "Properties": {{}}}}}}}}"#);
    let (status, body) = cloudformation(
        &router,
        region,
        "CreateChangeSet",
        &[
            ("StackName", "s3files-validation-near-miss"),
            ("ChangeSetName", "a-change-set"),
            ("ChangeSetType", "CREATE"),
            ("TemplateBody", template.as_str()),
        ],
    )
    .await;
    assert_eq!(
        status, 400,
        "case {near_miss:?}: expected a near miss of a published type to be refused, got \
         {status} with body {body}"
    );
    assert!(
        body.contains(&format!(
            "Template format error: Unrecognized resource types: [{near_miss}]"
        )),
        "case {near_miss:?}: expected the refusal to name the type it did not recognise, got \
         {body}"
    );
}
