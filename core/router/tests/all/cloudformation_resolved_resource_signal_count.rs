// SPDX-License-Identifier: CC0-1.0

//! What a `CreationPolicy`'s `ResourceSignal` asks for when the attribute is written as an
//! INTRINSIC FUNCTION.
//!
//! The RULE under test: **a resource attribute is EVALUATED before CloudFormation acts on it.**
//! A `CreationPolicy`'s `ResourceSignal` holds a resource's creation open until `Count` success
//! signals have arrived — "CloudFormation doesn't proceed with a stack creation or update until
//! resources receive the required number of signals or the timeout period is exceeded"
//! (`SignalResource`) — and a template may write `Count` (and `Timeout`) as an intrinsic
//! function, which is how a group's policy asks for one signal per instance the stack is
//! deployed with: `Count: !Ref DesiredCapacity`. What the policy asks for is then the value
//! that function RESOLVES to for this stack's own parameter values, never the expression's
//! text — so the number of signals the create waits for, and the number it reports still
//! outstanding when it gives up, are that resolved value.
//!
//! What a client reads it off: the failure the wait reports when the signals do not arrive,
//! `Failed to receive <n> resource signal(s) within the specified duration`, whose only
//! variable part is the number still outstanding — the resolved `Count` less the SUCCESS
//! signals counted. A policy whose `Count` was read as its unresolved expression waits for the
//! documented default of one signal instead, so a stack whose instances never signal reports
//! one outstanding however many the policy asked for, and a stack with one signalling instance
//! out of three COMPLETES instead of holding its group open.
//!
//! The rows span what the rule generalises over: the capacity the stack is deployed with (two
//! and three), and whether the policy writes its `Count` as a number, as a `Ref` to a
//! parameter, or as an `Fn::If` over one — each with the `Timeout` written as a `Ref` as well,
//! because the same rule governs every member of the attribute. The last row is the control
//! that keeps the rows above evidence rather than a stack that never completes: the group's
//! instances DO signal, and the stack reaches `CREATE_COMPLETE`.
//!
//! This needs CloudFormation, Amazon EC2 Auto Scaling and Amazon EC2 to agree over one engine
//! — the stack declares the launch template and the group, that service launches the instances
//! and Amazon EC2 holds the boot program each of them runs — which is why the suite lives
//! here. Nothing here waits for a span to pass: every wait polls for the CONDITION it is
//! about.

use std::time::{Duration, Instant};

use bytes::Bytes;
use smithy_server_runtime::MultiServiceRouter;

// The ONE percent-encoder and element readers this test crate keeps for query suites
// (`all/query_wire.rs`: "Nothing new should write another one — call this module").
use crate::query_wire::{element, elements, form_encode, members_of};

/// The Region every request below is signed for.
const REGION: &str = "us-west-2";

/// The API versions the services' query requests carry.
const CFN_VERSION: &str = "2010-05-15";

/// The image and instance type the declared launch data names.
const IMAGE_ID: &str = "ami-0abcdef1234567890";
const INSTANCE_TYPE: &str = "t3.micro";

/// The logical id the template declares the group under, which is what its instances' signals
/// name (`SignalResource$LogicalResourceId`).
const GROUP: &str = "Asg";

/// The parameter the policy reads its `Count` from, which is also the group's own
/// `DesiredCapacity` — the shape AWS documents for a signalled group.
const CAPACITY_PARAMETER: &str = "DesiredCapacity";

/// The parameter the policy reads its `Timeout` from, so the ATTRIBUTE's other member is
/// written as an intrinsic too.
const TIMEOUT_PARAMETER: &str = "SignalTimeout";

/// The `Timeout` a row that waits for signals nothing sends is given: short, because what the
/// row reads is the failure that wait reports, and it is an ISO 8601 duration as the member
/// documents ("in ISO8601 duration format").
const EXPIRING_TIMEOUT: &str = "PT3S";

/// ...and the one a row whose instances DO signal is given: far longer than the suite takes, so
/// that row's gate is released by the signals rather than by a span running out.
const PATIENT_TIMEOUT: &str = "PT10M";

/// The fixed text of the failure a resource-signal wait reports when the signals do not arrive,
/// around the number still outstanding.
const UNSIGNALLED_BEFORE: &str = "Failed to receive ";
const UNSIGNALLED_AFTER: &str = " resource signal(s) within the specified duration";

/// How long a row gives the stack to settle, and how often it looks. Generous — a row settles
/// in seconds — and only here so a failure is a failure rather than a hang.
const DEADLINE: Duration = Duration::from_secs(240);
const POLL: Duration = Duration::from_millis(25);

/// The whole emulator over one engine, exactly as the binary assembles it.
fn router() -> MultiServiceRouter {
    let engine = aws_emulator_router::new_engine();
    let mut router = aws_emulator_router::build_router(engine);
    // Signature verification is the front door's concern, not this suite's.
    router.set_request_authentication(false);
    router
}

/// Call one query operation of `service`, answered with its status and XML body.
async fn query(
    router: &MultiServiceRouter,
    service: &str,
    version: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{service}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header(
            "authorization",
            format!(
                "AWS4-HMAC-SHA256 Credential=AKIDEXAMPLE/20260101/{REGION}/{service}/\
                 aws4_request, SignedHeaders=host, Signature=0000"
            ),
        )
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    (
        response.status().as_u16(),
        String::from_utf8_lossy(response.body()).to_string(),
    )
}

/// One CloudFormation operation that must succeed.
async fn cfn(router: &MultiServiceRouter, action: &str, members: &[(&str, &str)]) -> String {
    let (status, body) = query(router, "cloudformation", CFN_VERSION, action, members).await;
    assert_eq!(
        status, 200,
        "CloudFormation {action} must succeed, got {status} with body {body}"
    );
    body
}

/// How one row's policy WRITES the two members of its `ResourceSignal`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Written {
    /// As numbers and strings, which is the value itself.
    Literally,
    /// As a `Ref` to the stack's own parameter: "the intrinsic function `Ref` returns the value
    /// of the specified parameter".
    AsARef,
    /// As an `Fn::If` over a condition whose chosen branch is that `Ref`, so the value is one
    /// the evaluation has to walk INTO rather than read off the attribute.
    AsACondition,
}

impl Written {
    /// The `Count` member as this row writes it, for a stack deployed with `capacity`.
    fn count(self, capacity: usize) -> String {
        match self {
            Self::Literally => capacity.to_string(),
            Self::AsARef => format!(r#"{{"Ref":"{CAPACITY_PARAMETER}"}}"#),
            Self::AsACondition => format!(
                r#"{{"Fn::If":["Signalled",{{"Ref":"{CAPACITY_PARAMETER}"}},1]}}"#
            ),
        }
    }

    /// The `Timeout` member as this row writes it.
    fn timeout(self, timeout: &str) -> String {
        match self {
            Self::Literally => format!(r#""{timeout}""#),
            Self::AsARef | Self::AsACondition => {
                format!(r#"{{"Ref":"{TIMEOUT_PARAMETER}"}}"#)
            }
        }
    }
}

/// The boot program an instance of the group runs: the invocation of the helper script AWS
/// documents an instance signalling its stack with ("you can use the `cfn-signal` helper script
/// … to signal"), or a program that signals NOTHING at all.
fn boot_program(stack: &str, signals: bool) -> String {
    if !signals {
        return "#!/bin/bash\necho the bootstrap of this instance signals nothing\n".to_string();
    }
    format!(
        "#!/bin/bash\n/opt/aws/bin/cfn-signal --exit-code 0 --stack {stack} --resource {GROUP} \
         --region {REGION}\n"
    )
}

/// One row: a stack deployed with `capacity` whose group's `CreationPolicy` writes its
/// `ResourceSignal` the way `written` says, with instances that signal it or do not.
struct Row {
    case: &'static str,
    stack: &'static str,
    /// The `DesiredCapacity` parameter value the stack is deployed with, which is what the
    /// policy's `Count` resolves to.
    capacity: usize,
    written: Written,
    /// Whether the group's instances signal the stack.
    signals: bool,
}

impl Row {
    /// The `Timeout` this row's policy asks for: a row whose instances never signal reads the
    /// failure the wait reports, so its wait is a short one.
    fn timeout(&self) -> &'static str {
        if self.signals {
            PATIENT_TIMEOUT
        } else {
            EXPIRING_TIMEOUT
        }
    }

    /// The template this row deploys: a launch template whose boot program signals the group (or
    /// does not), and a group whose `CreationPolicy` asks for one signal per instance.
    fn template(&self) -> String {
        let encoded = aws_smithy_types::base64::encode(boot_program(self.stack, self.signals));
        let count = self.written.count(self.capacity);
        let timeout = self.written.timeout(self.timeout());
        let Row { stack, .. } = self;
        format!(
            r#"{{"Parameters":{{
  "{CAPACITY_PARAMETER}":{{"Type":"Number"}},
  "{TIMEOUT_PARAMETER}":{{"Type":"String"}}}},
"Conditions":{{"Signalled":{{"Fn::Equals":[{{"Ref":"{TIMEOUT_PARAMETER}"}},"{timeout_value}"]}}}},
"Resources":{{
  "Vpc":{{"Type":"AWS::EC2::VPC","Properties":{{"CidrBlock":"10.0.0.0/16"}}}},
  "Subnet":{{"Type":"AWS::EC2::Subnet","Properties":{{
    "VpcId":{{"Ref":"Vpc"}},"CidrBlock":"10.0.0.0/24","AvailabilityZone":"{REGION}a"}}}},
  "Lt":{{"Type":"AWS::EC2::LaunchTemplate","Properties":{{
    "LaunchTemplateName":"{stack}-lt",
    "LaunchTemplateData":{{"ImageId":"{IMAGE_ID}","InstanceType":"{INSTANCE_TYPE}",
      "UserData":"{encoded}"}}}}}},
  "{GROUP}":{{"Type":"AWS::AutoScaling::AutoScalingGroup",
    "CreationPolicy":{{"ResourceSignal":{{"Count":{count},"Timeout":{timeout}}}}},
    "Properties":{{
    "MinSize":"1","MaxSize":"6","DesiredCapacity":{{"Ref":"{CAPACITY_PARAMETER}"}},
    "LaunchTemplate":{{"LaunchTemplateId":{{"Ref":"Lt"}},
      "Version":{{"Fn::GetAtt":["Lt","LatestVersionNumber"]}}}},
    "VPCZoneIdentifier":[{{"Ref":"Subnet"}}]}}}}}}}}"#,
            timeout_value = self.timeout()
        )
    }
}

/// Whether a stack status is one the stack settles at, rather than one it passes through.
fn settled(status: &str) -> bool {
    status.ends_with("_COMPLETE") || status.ends_with("_FAILED")
}

/// Every reason the stack reports on a FAILED resource event, newest first.
async fn failure_reasons(router: &MultiServiceRouter, stack: &str) -> Vec<String> {
    let body = cfn(router, "DescribeStackEvents", &[("StackName", stack)]).await;
    members_of(&body)
        .into_iter()
        .filter_map(|event| {
            let status = elements(event, "ResourceStatus").into_iter().next()?;
            if !status.contains("FAILED") {
                return None;
            }
            elements(event, "ResourceStatusReason").into_iter().next()
        })
        .collect()
}

/// Poll `DescribeStacks` until the stack reports a settled status, answering it.
async fn wait_for_settled(router: &MultiServiceRouter, case: &str, stack: &str) -> String {
    let deadline = Instant::now() + DEADLINE;
    loop {
        let body = cfn(router, "DescribeStacks", &[("StackName", stack)]).await;
        let status = element(&body, "StackStatus");
        if settled(&status) {
            return status;
        }
        assert!(
            Instant::now() < deadline,
            "case {case:?}: the stack never settled: it is {status:?}, with the failures {:?}",
            failure_reasons(router, stack).await
        );
        tokio::time::sleep(POLL).await;
    }
}

/// Deploy one row and hold what the stack reports to the rule.
async fn a_signalled_create(row: &Row) {
    let case = row.case;
    let router = router();
    cfn(
        &router,
        "CreateStack",
        &[
            ("StackName", row.stack),
            ("TemplateBody", row.template().as_str()),
            ("Parameters.member.1.ParameterKey", CAPACITY_PARAMETER),
            (
                "Parameters.member.1.ParameterValue",
                row.capacity.to_string().as_str(),
            ),
            ("Parameters.member.2.ParameterKey", TIMEOUT_PARAMETER),
            ("Parameters.member.2.ParameterValue", row.timeout()),
        ],
    )
    .await;
    let status = wait_for_settled(&router, case, row.stack).await;

    if row.signals {
        // The control: the group's instances signal the resolved `Count`, so the gate is
        // released and the stack completes.
        assert_eq!(
            status, "CREATE_COMPLETE",
            "case {case:?}: the group's {} instances signal success, so the create must \
             complete, with the failures {:?}",
            row.capacity,
            failure_reasons(&router, row.stack).await
        );
        return;
    }

    // Nothing signalled, so the wait ran out — and what it reports outstanding is the number
    // the policy's own `Count` RESOLVES to, every one of them still missing.
    assert_eq!(
        status, "ROLLBACK_COMPLETE",
        "case {case:?}: a create whose signals never arrive fails and rolls back, got \
         {status:?} with the failures {:?}",
        failure_reasons(&router, row.stack).await
    );
    let reported = failure_reasons(&router, row.stack).await;
    let expected = format!("{UNSIGNALLED_BEFORE}{}{UNSIGNALLED_AFTER}", row.capacity);
    assert!(
        reported.contains(&expected),
        "case {case:?}: expected the group's failure to be {expected:?} — the {} signals its \
         policy asks for, none of which arrived — got {reported:?}",
        row.capacity
    );
}

#[tokio::test]
async fn a_policy_counting_signals_through_a_ref_waits_for_the_resolved_number() {
    a_signalled_create(&Row {
        case: "a two-instance group whose policy reads its Count from the stack's parameter",
        stack: "signal-count-ref-two",
        capacity: 2,
        written: Written::AsARef,
        signals: false,
    })
    .await;
}

#[tokio::test]
async fn a_policy_counting_signals_through_a_condition_waits_for_the_resolved_number() {
    a_signalled_create(&Row {
        case: "a three-instance group whose policy reads its Count through an Fn::If",
        stack: "signal-count-condition-three",
        capacity: 3,
        written: Written::AsACondition,
        signals: false,
    })
    .await;
}

#[tokio::test]
async fn a_policy_counting_signals_literally_waits_for_the_number_it_states() {
    a_signalled_create(&Row {
        case: "a three-instance group whose policy states its Count as a number",
        stack: "signal-count-literal-three",
        capacity: 3,
        written: Written::Literally,
        signals: false,
    })
    .await;
}

#[tokio::test]
async fn a_group_whose_instances_signal_the_resolved_count_completes() {
    a_signalled_create(&Row {
        case: "a two-instance group whose instances signal the Count its policy resolves to",
        stack: "signal-count-ref-signalled",
        capacity: 2,
        written: Written::AsARef,
        signals: true,
    })
    .await;
}
