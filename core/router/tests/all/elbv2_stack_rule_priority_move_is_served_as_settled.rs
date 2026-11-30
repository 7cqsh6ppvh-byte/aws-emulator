// SPDX-License-Identifier: CC0-1.0

//! A listener rule MOVED to another priority by a stack update, on the emulator a client
//! STARTS: the built binary, on its own port, with request authentication on, driven through
//! CloudFormation's own wire — and the load balancer's own address reached in the clear, by a
//! client that holds that address and nothing else.
//!
//! RULE: a listener's rule priorities are ONE namespace per listener, so a deployment that
//! moves a rule onto a priority another rule of that listener holds is REFUSED by Elastic Load
//! Balancing, which fails that resource and rolls the stack back to the configuration it never
//! replaced — the rule keeps its ARN, its priority and its action, the listener keeps exactly
//! the rules it had, and the address the load balancer published goes on answering out of those
//! rules, lowest priority first — while a move onto a FREE priority is applied in place, on the
//! same rule, and answered from at once.
//!
//! Why it is pinned HERE as well as in process: a client judges a configuration to be in force
//! only once the address answers it REPEATEDLY — this suite asks for a run of
//! [`AGREEING_ANSWERS`] agreeing answers over ONE connection it keeps, which is what a stock
//! HTTP client does — and the per-resource socket a load balancer publishes is a socket only a
//! running process accepts connections on. The sibling in-process suite
//! `services/service-com-amazonaws-cloudformation-cloudformation/tests/all/elbv2_rule_priority_collision_update.rs`
//! spans the same rows on a router a test assembles in its own process, where the address is
//! dispatched to rather than dialled; what is new here is the ANSWER a real client gets on a real
//! socket — a run of reads over one connection it keeps — and the follow-up move onto a free
//! priority that corrects the refused one, which is the whole sequence a deployment runs.
//!
//! The rows differ along the priority the move TARGETS: one in the middle of the range and each
//! published bound of `RulePriority` (range 1..50000,
//! `smithy_query(query="operation",operation="CreateRule")`), each held by the listener's other
//! rule, and — the control — one no rule holds. The first row goes on to move the same rule
//! onto a free priority, which is the whole sequence a deployment runs into a collision and
//! then corrects.

use std::time::{Duration, Instant};

use crate::cfn_deployed_pipeline_on_a_started_emulator::Started;
// The ONE reading this test crate keeps of whether an address a load balancer PUBLISHED is one
// of this emulator's own, rather than a name in Elastic Load Balancing's zone that resolves to
// nothing on this machine.
use crate::elbv2_published_address_enforces_its_web_acl::dialable_port;
use crate::query_wire::{elements, members_of, opt_element, outputs_of};

/// How long a step waits for the condition it needs — a stack operation's terminal status, the
/// answers the published address gives — and how often it looks again.
///
/// Every wait is on a CONDITION; the deadline is only the backstop that turns something nothing
/// will ever satisfy into a readable failure instead of a hang, so it is generous. `pub(crate)`
/// for the reason [`template`] is: the sibling leg
/// [`crate::zz_elbv2_rule_priority_collision_probe`] waits on the same estate, and a second
/// spelling of either span could drift from this one.
pub(crate) const SETTLE_DEADLINE: Duration = Duration::from_secs(120);
pub(crate) const LOOK: Duration = Duration::from_millis(100);

/// How long one exchange on the published address may take.
pub(crate) const EXCHANGE_TIMEOUT: Duration = Duration::from_secs(10);

/// How many answers in a row the published address must give before this suite takes a body as
/// the configuration in force: one read could come out of any rule order, a run cannot.
const AGREEING_ANSWERS: usize = 5;

/// The statuses a stack operation settles in, and the resource status a refused change carries.
pub(crate) const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";
const UPDATE_ROLLBACK_COMPLETE: &str = "UPDATE_ROLLBACK_COMPLETE";
const UPDATE_FAILED: &str = "UPDATE_FAILED";

/// The logical id of the rule each update moves, and of its sibling, which no update names.
const MOVED_RULE: &str = "RuleA";
const SIBLING_RULE: &str = "RuleB";

/// The classification a resource handler gives a place another resource already occupies, which
/// is the fixed clause the refused change's reason carries whatever sentence the owning service
/// worded its refusal with. One of CloudFormation's own `HandlerErrorCode` values.
const TAKEN_PRIORITY_CLASS: &str = "HandlerErrorCode: AlreadyExists";

/// The priority the moved rule is created at, and the bodies the two rules render.
pub(crate) const CREATED_PRIORITY: i64 = 10;
pub(crate) const CREATED_BODY: &str = "a1";
const UPDATED_BODY: &str = "a2";
pub(crate) const SIBLING_BODY: &str = "b1";

/// The path BOTH rules of every row match, so the two really compete and the priority decides
/// which of them answers.
pub(crate) const PATH: &str = "/a";

/// One row: the priority the sibling rule holds throughout, the priority the update moves the
/// first rule to, and the free priority a following update moves it to where the row drives the
/// whole sequence.
struct Row {
    case: &'static str,
    stack: &'static str,
    sibling_priority: i64,
    target_priority: i64,
    then_free: Option<i64>,
}

impl Row {
    /// Whether the move asks for a priority the listener's other rule holds.
    fn collides(&self) -> bool {
        self.target_priority == self.sibling_priority
    }

    /// The priority the moved rule evaluates at once the stack has settled: the one it was
    /// created at where the move was refused and rolled back, the target where it was applied.
    fn settled_priority(&self) -> i64 {
        match self.collides() {
            true => CREATED_PRIORITY,
            false => self.target_priority,
        }
    }

    /// The body the moved rule renders once the stack has settled.
    fn settled_body(&self) -> &'static str {
        match self.collides() {
            true => CREATED_BODY,
            false => UPDATED_BODY,
        }
    }

    /// The status the stack settles in.
    fn settled_status(&self) -> &'static str {
        match self.collides() {
            true => UPDATE_ROLLBACK_COMPLETE,
            false => UPDATE_COMPLETE,
        }
    }
}

const ROWS: &[Row] = &[
    Row {
        case: "a rule moved onto the priority its sibling holds, and then onto a free one",
        stack: "started-rule-move-mid",
        sibling_priority: 20,
        target_priority: 20,
        then_free: Some(15),
    },
    // The lowest priority a rule may evaluate at (`RulePriority` range 1..50000), held by the
    // sibling — which is then the rule that answers the shared path.
    Row {
        case: "a rule moved onto the lowest priority a rule may hold, which its sibling holds",
        stack: "started-rule-move-low",
        sibling_priority: 1,
        target_priority: 1,
        then_free: None,
    },
    // ...and the highest.
    Row {
        case: "a rule moved onto the highest priority a rule may hold, which its sibling holds",
        stack: "started-rule-move-high",
        sibling_priority: 50_000,
        target_priority: 50_000,
        then_free: None,
    },
    // The control: nothing holds the priority the move asks for, so the move is applied.
    Row {
        case: "a rule moved onto a priority no rule of the listener holds",
        stack: "started-rule-move-free",
        sibling_priority: 20,
        target_priority: 15,
        then_free: None,
    },
];

/// The body the published address serves at the shared path while the moved rule evaluates at
/// `moved` and renders `rendered`: the rules are evaluated in ascending priority order, so the
/// lower of the two answers.
fn served(row: &Row, moved: i64, rendered: &'static str) -> &'static str {
    match moved < row.sibling_priority {
        true => rendered,
        false => SIBLING_BODY,
    }
}

/// The template of one row: the network the load balancer is placed in, the internet gateway
/// and the attachment that puts it on the VPC, an internet-facing Application Load Balancer, its
/// HTTP listener answering a fixed 404 by default, and the two rules that compete for [`PATH`].
///
/// `pub(crate)` for the reason [`settled`] is: the sibling leg
/// [`crate::zz_elbv2_rule_priority_collision_probe`] deploys the same estate to ask what the
/// address it published answers when it is addressed the other way, and a second spelling of the
/// template would make the two legs talk about different estates.
pub(crate) fn template(first_priority: i64, first_body: &str, second_priority: i64) -> String {
    format!(
        "Resources:
  Vpc:
    Type: AWS::EC2::VPC
    Properties:
      CidrBlock: 10.8.0.0/16
  SubnetA:
    Type: AWS::EC2::Subnet
    Properties:
      VpcId: !Ref Vpc
      CidrBlock: 10.8.1.0/24
      AvailabilityZone: us-east-1a
  SubnetB:
    Type: AWS::EC2::Subnet
    Properties:
      VpcId: !Ref Vpc
      CidrBlock: 10.8.2.0/24
      AvailabilityZone: us-east-1b
  Igw:
    Type: AWS::EC2::InternetGateway
  IgwAttach:
    Type: AWS::EC2::VPCGatewayAttachment
    Properties:
      VpcId: !Ref Vpc
      InternetGatewayId: !Ref Igw
  Routes:
    Type: AWS::EC2::RouteTable
    Properties:
      VpcId: !Ref Vpc
  DefaultRoute:
    Type: AWS::EC2::Route
    DependsOn: IgwAttach
    Properties:
      RouteTableId: !Ref Routes
      DestinationCidrBlock: 0.0.0.0/0
      GatewayId: !Ref Igw
  Sg:
    Type: AWS::EC2::SecurityGroup
    Properties:
      GroupDescription: the group the load balancer is placed in
      VpcId: !Ref Vpc
      SecurityGroupIngress:
        - IpProtocol: tcp
          FromPort: 80
          ToPort: 80
          CidrIp: 0.0.0.0/0
  Alb:
    Type: AWS::ElasticLoadBalancingV2::LoadBalancer
    Properties:
      Type: application
      Scheme: internet-facing
      Subnets:
        - !Ref SubnetA
        - !Ref SubnetB
      SecurityGroups:
        - !Ref Sg
  Listener:
    Type: AWS::ElasticLoadBalancingV2::Listener
    Properties:
      LoadBalancerArn: !Ref Alb
      Port: 80
      Protocol: HTTP
      DefaultActions:
        - Type: fixed-response
          FixedResponseConfig:
            StatusCode: \"404\"
            ContentType: text/plain
            MessageBody: no rule matched
{moved}{sibling}Outputs:
  AlbDns:
    Value: !GetAtt Alb.DNSName
  ListenerArn:
    Value: !Ref Listener
  MovedRuleArn:
    Value: !Ref {MOVED_RULE}
  SiblingRuleArn:
    Value: !Ref {SIBLING_RULE}
",
        moved = rule_of(MOVED_RULE, first_priority, first_body),
        sibling = rule_of(SIBLING_RULE, second_priority, SIBLING_BODY),
    )
}

/// One rule declaration: the same path as its sibling, a fixed response of its own.
fn rule_of(logical_id: &str, priority: i64, body: &str) -> String {
    format!(
        "  {logical_id}:
    Type: AWS::ElasticLoadBalancingV2::ListenerRule
    Properties:
      ListenerArn: !Ref Listener
      Priority: {priority}
      Conditions:
        - Field: path-pattern
          Values:
            - {PATH}
      Actions:
        - Type: fixed-response
          FixedResponseConfig:
            StatusCode: \"200\"
            ContentType: text/plain
            MessageBody: {body}
"
    )
}

/// Read the stack until it reports a status that is no longer in progress, and answer that
/// read's body.
pub(crate) fn settled(emulator: &Started, case: &str, stack: &str) -> String {
    let started = Instant::now();
    loop {
        let (code, body) = emulator.cloudformation("DescribeStacks", &[("StackName", stack)]);
        assert_eq!(
            code, 200,
            "case {case:?}: expected 200 from DescribeStacks, got {code} with {body}"
        );
        let reported = opt_element(&body, "StackStatus").unwrap_or_default();
        if !reported.ends_with("_IN_PROGRESS") {
            return body;
        }
        assert!(
            started.elapsed() < SETTLE_DEADLINE,
            "case {case:?}: the stack operation never settled; last status {reported:?}, and the \
             reasons its events carried were {:?}; the emulator's log:\n{}",
            reasons(emulator, stack),
            emulator.log()
        );
        std::thread::sleep(LOOK);
    }
}

/// Every (`LogicalResourceId`, `ResourceStatus`, `ResourceStatusReason`) the stack's event
/// stream carries, read INSIDE the event that carries them.
fn events(emulator: &Started, stack: &str) -> Vec<(String, String, String)> {
    let (_, body) = emulator.cloudformation("DescribeStackEvents", &[("StackName", stack)]);
    members_of(&body)
        .iter()
        .map(|event| {
            (
                opt_element(event, "LogicalResourceId").unwrap_or_default(),
                opt_element(event, "ResourceStatus").unwrap_or_default(),
                opt_element(event, "ResourceStatusReason").unwrap_or_default(),
            )
        })
        .collect()
}

/// Every reason the stack's events carry, for the message of a wait that gave up.
pub(crate) fn reasons(emulator: &Started, stack: &str) -> Vec<String> {
    let (_, body) = emulator.cloudformation("DescribeStackEvents", &[("StackName", stack)]);
    elements(&body, "ResourceStatusReason")
}

/// Submit an update of `stack` with the template the arguments state, and answer the settled
/// stack.
fn updated(
    emulator: &Started,
    case: &str,
    stack: &str,
    first_priority: i64,
    second_priority: i64,
) -> String {
    let (code, body) = emulator.cloudformation(
        "UpdateStack",
        &[
            ("StackName", stack),
            (
                "TemplateBody",
                &template(first_priority, UPDATED_BODY, second_priority),
            ),
        ],
    );
    assert_eq!(
        code, 200,
        "case {case:?}: expected 200 from UpdateStack, got {code} with {body}"
    );
    settled(emulator, case, stack)
}

/// The (`Priority`, fixed-response `MessageBody`) one rule reports, read through Elastic Load
/// Balancing's own wire by the ARN the stack published — one rule per read, so no value can be
/// taken from a neighbouring rule's description.
fn reported_rule(emulator: &Started, case: &str, rule_arn: &str) -> (String, String) {
    let (code, body) = emulator.form_call(
        "elasticloadbalancing",
        "2015-12-01",
        "DescribeRules",
        &[("RuleArns.member.1", rule_arn)],
    );
    assert_eq!(
        code, 200,
        "case {case:?}: expected 200 from DescribeRules on {rule_arn}, got {code} with {body}"
    );
    (
        opt_element(&body, "Priority").unwrap_or_default(),
        opt_element(&body, "MessageBody").unwrap_or_default(),
    )
}

/// Every rule ARN the listener holds, as `DescribeRules` reports them — its default rule
/// among them.
fn rule_arns(emulator: &Started, case: &str, listener_arn: &str) -> Vec<String> {
    let (code, body) = emulator.form_call(
        "elasticloadbalancing",
        "2015-12-01",
        "DescribeRules",
        &[("ListenerArn", listener_arn)],
    );
    assert_eq!(
        code, 200,
        "case {case:?}: expected 200 from DescribeRules on {listener_arn}, got {code} with {body}"
    );
    elements(&body, "RuleArn")
}

/// One exchange on the address the load balancer published, as a client handed that address
/// sends it: a request in the clear over the connection this client keeps.
///
/// `pub(crate)`, with [`dialling_client`], for the reason [`template`] is: the sibling leg reads
/// the same address, and a second spelling of how an unreachable one is reported would make the
/// two legs judge it differently.
pub(crate) fn exchange(
    client: &reqwest::blocking::Client,
    published: &str,
    path: &str,
) -> (u16, String) {
    match client.get(format!("http://{published}{path}")).send() {
        Ok(answer) => {
            let status = answer.status().as_u16();
            (status, answer.text().unwrap_or_default())
        }
        // An address that answers nothing is a case the run below judges like any other
        // disagreeing answer, so a client that cannot reach it at all is reported as that
        // rather than as a panic.
        Err(error) => (0, format!("no answer: {error}")),
    }
}

/// The client one wait dials with: built once per wait, so the looks it takes share the
/// connection it opened, exactly as a stock client's do.
///
/// The form of the published address is read first, as the one reading of it in this crate: a
/// `host:port` on the interface the core binds, which is what makes the dial the client's own.
pub(crate) fn dialling_client(case: &str, published: &str) -> reqwest::blocking::Client {
    let _port = dialable_port(case, published);
    reqwest::blocking::Client::builder()
        .timeout(EXCHANGE_TIMEOUT)
        .build()
        .expect("a client that dials a plaintext address")
}

/// Assert the published address answers `path` with `status` and `body` on the FIRST read taken
/// after the deployment settled — no waiting at all, which is what makes a configuration the
/// deployment never put in force (one it applied and then rolled back) a failure here rather
/// than something a later read can paper over.
fn assert_answers_at_once(case: &str, published: &str, status: u16, body: &str) {
    let client = dialling_client(case, published);
    let answered = exchange(&client, published, PATH);
    assert_eq!(
        answered,
        (status, body.to_string()),
        "case {case:?}: the first read after the stack settled must answer the configuration in \
         force, {status} {body:?}, at http://{published}{PATH}"
    );
}

/// Assert the published address answers `path` with `status` and `body` [`AGREEING_ANSWERS`]
/// times IN A ROW over one kept connection — looked for again until it does, since a load
/// balancer comes up over a span the clock owes and a change takes effect at the next request.
///
/// The run is what makes the body the load balancer's CONFIGURATION rather than one lucky read:
/// a plane answering out of a rule order it does not hold would serve the other rule's body in
/// between.
fn assert_answers(case: &str, published: &str, status: u16, body: &str) {
    let client = dialling_client(case, published);
    let expected = (status, body.to_string());
    let started = Instant::now();
    let mut agreeing = 0usize;
    while agreeing < AGREEING_ANSWERS {
        let answered = exchange(&client, published, PATH);
        if answered == expected {
            agreeing += 1;
            continue;
        }
        agreeing = 0;
        assert!(
            started.elapsed() < SETTLE_DEADLINE,
            "case {case:?}: expected http://{published}{PATH} to answer {status} {body:?} \
             {AGREEING_ANSWERS} times in a row, and the last answer was {answered:?}"
        );
        std::thread::sleep(LOOK);
    }
}

/// RULE: a deployment that moves a listener rule onto a priority another rule of that listener
/// holds is refused and rolled back, leaving the rule and what the published address serves as
/// it found them, while a move onto a free priority is applied on the same rule and served.
#[test]
fn a_rule_moved_onto_a_taken_priority_leaves_the_estate_the_deployment_found() {
    let emulator = Started::start();
    for row in ROWS {
        let case = row.case;

        // The create: the stack settles, and the address it published answers out of the two
        // rules it declared — the lower priority first.
        let (code, body) = emulator.cloudformation(
            "CreateStack",
            &[
                ("StackName", row.stack),
                (
                    "TemplateBody",
                    &template(CREATED_PRIORITY, CREATED_BODY, row.sibling_priority),
                ),
            ],
        );
        assert_eq!(
            code, 200,
            "case {case:?}: expected 200 from CreateStack, got {code} with {body}"
        );
        let described = settled(&emulator, case, row.stack);
        assert_eq!(
            opt_element(&described, "StackStatus").as_deref(),
            Some(CREATE_COMPLETE),
            "case {case:?}: the create must complete; its reasons were {:?}; the emulator's \
             log:\n{}",
            reasons(&emulator, row.stack),
            emulator.log()
        );
        let published = outputs_of(&described)
            .get("AlbDns")
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: the stack published no AlbDns"));
        let listener_arn = outputs_of(&described)
            .get("ListenerArn")
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: the stack published no ListenerArn"));
        let moved_arn = outputs_of(&described)
            .get("MovedRuleArn")
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: the stack published no MovedRuleArn"));
        let sibling_arn = outputs_of(&described)
            .get("SiblingRuleArn")
            .cloned()
            .unwrap_or_else(|| panic!("case {case:?}: the stack published no SiblingRuleArn"));
        let held = rule_arns(&emulator, case, &listener_arn);
        assert_answers(
            case,
            &published,
            200,
            served(row, CREATED_PRIORITY, CREATED_BODY),
        );

        // The move: refused where the priority it asks for is held, applied where it is free.
        let described = updated(
            &emulator,
            case,
            row.stack,
            row.target_priority,
            row.sibling_priority,
        );
        let reported = events(&emulator, row.stack);
        assert_eq!(
            opt_element(&described, "StackStatus").as_deref(),
            Some(row.settled_status()),
            "case {case:?}: expected the stack at {}, got its events {reported:?}",
            row.settled_status()
        );
        let failures: Vec<&(String, String, String)> = reported
            .iter()
            .filter(|(_, status, _)| status == UPDATE_FAILED)
            .collect();
        if row.collides() {
            assert!(
                failures.iter().any(|(logical_id, _, reason)| {
                    logical_id == MOVED_RULE && reason.contains(TAKEN_PRIORITY_CLASS)
                }),
                "case {case:?}: expected the moved rule's failure to classify the priority it \
                 asked for as one already taken — {TAKEN_PRIORITY_CLASS} — got {failures:?}"
            );
            assert!(
                failures
                    .iter()
                    .all(|(logical_id, _, _)| logical_id == MOVED_RULE),
                "case {case:?}: only the refused change may fail the update — the rule the \
                 deployment did not name among them — got {failures:?}"
            );
        } else {
            assert!(
                failures.is_empty(),
                "case {case:?}: nothing holds the priority the move asked for, so no resource \
                 may fail, got {failures:?}"
            );
        }

        // Whatever the deployment came to, the published address answers the configuration in
        // force on the FIRST read after the stack settled — a refused move that had applied
        // part of itself would be answering something else here — and goes on answering it.
        let settled_answer = served(row, row.settled_priority(), row.settled_body());
        assert_answers_at_once(case, &published, 200, settled_answer);

        // Whatever the deployment came to, the listener holds exactly the rules it held, each
        // under the ARN it was created with, and the moved rule carries the priority and the
        // action the settled stack states.
        assert_eq!(
            rule_arns(&emulator, case, &listener_arn),
            held,
            "case {case:?}: the deployment may neither add a rule to the listener nor replace \
             one: a refused move leaves the rules it found, and an applied one moves the rule \
             that exists"
        );
        assert_eq!(
            reported_rule(&emulator, case, &moved_arn),
            (
                row.settled_priority().to_string(),
                row.settled_body().to_string()
            ),
            "case {case:?}: expected the moved rule at priority {} rendering {:?}",
            row.settled_priority(),
            row.settled_body()
        );
        assert_eq!(
            reported_rule(&emulator, case, &sibling_arn),
            (row.sibling_priority.to_string(), SIBLING_BODY.to_string()),
            "case {case:?}: the rule the deployment did not name keeps its priority and its \
             action"
        );
        assert_answers(case, &published, 200, settled_answer);

        // ...and the same rule moved onto a FREE priority is applied in place, which the
        // published address answers from.
        if let Some(free) = row.then_free {
            let described = updated(&emulator, case, row.stack, free, row.sibling_priority);
            assert_eq!(
                opt_element(&described, "StackStatus").as_deref(),
                Some(UPDATE_COMPLETE),
                "case {case:?}: the move onto a free priority must complete; its events were \
                 {:?}",
                events(&emulator, row.stack)
            );
            assert_eq!(
                outputs_of(&described).get("MovedRuleArn"),
                Some(&moved_arn),
                "case {case:?}: the stack must publish the same rule it moved"
            );
            assert_eq!(
                reported_rule(&emulator, case, &moved_arn),
                (free.to_string(), UPDATED_BODY.to_string()),
                "case {case:?}: expected the moved rule at the free priority {free} rendering \
                 {UPDATED_BODY:?}"
            );
            assert_answers_at_once(case, &published, 200, served(row, free, UPDATED_BODY));
            assert_answers(case, &published, 200, served(row, free, UPDATED_BODY));
        }
    }
}
