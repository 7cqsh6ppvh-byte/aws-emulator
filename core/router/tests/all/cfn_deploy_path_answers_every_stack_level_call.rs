// SPDX-License-Identifier: CC0-1.0

//! Nothing on the CloudFormation deploy path is answered by NOT answering, on the assembled
//! emulator — the one `core/router/src/lib.rs` builds for the binary.
//!
//! RULE under test: **every stack-level call a client makes — `CreateStack`, `UpdateStack`,
//! `DeleteStack` — is ANSWERED: either it opens an operation, which is answered `200` and then
//! leaves its `*_IN_PROGRESS` status for one of the terminal members of
//! `com.amazonaws.cloudformation#StackStatus` once what holds it open releases, or it is refused
//! with a modelled error — HTTP 400 carrying an `Error/Code` and an `Error/Message` built from
//! the stack the request named, that stack's own id and the status it is in — and a refusal
//! disturbs nothing: the operation already open settles terminally all the same.**
//!
//! Why it matters: a client's deploy loop is a stack-level call followed by a waiter over
//! `DescribeStacks`, and nothing in it can proceed on silence. A call that neither opens an
//! operation nor refuses, and an operation that is opened and then stays open, blocks the AWS
//! CLI's `cloudformation wait stack-create-complete`, the SDK waiters and any CI deploy script
//! until their own timeout, with no status to read and no code or message to branch on. The
//! reported case was exactly that: a deployment that produced neither a converged estate nor a
//! diagnosable failure, so not one leg of the client's run was ever decided.
//!
//! The rows differ along what the rule generalises over: WHICH stack-level call arrives
//! ([`ROWS`]: a create, an update, a delete) and WHAT STATE the stack it names is in when it
//! arrives ([`Arrives`]: a name the Region holds no stack under, a stack whose create is still
//! open, a stack whose update is still open) — the two things that decide whether a call opens
//! an operation or is refused. [`OPERATIONS`] drives the other half of the rule over all three
//! stack-level operations of one estate in turn, each of which has to settle on its own terminal
//! status with the deploy-path reads answering at every poll.
//!
//! What only this suite reads is the ANSWERING of that path, call by call. The neighbours own
//! the rest: [`super::cfn_order_intake_estate_settles_terminally`] pins that an estate settles
//! terminally however many resources, dependency levels and owning services it spans (and this
//! suite polls and reads with its helper, so the two cannot drift), and
//! [`super::cfn_redeploy_reaches_a_terminal_status`] pins the same over the change-set path.
//!
//! Three crates have to agree for the rule to hold — CloudFormation drives the deployment, and
//! Amazon SQS and Amazon CloudWatch each own a resource the template declares and each decide
//! when theirs is ready — so the suite lives here rather than in any one of them.
//!
//! Nothing is waited out and nothing races a clock: each operation is held open by a
//! `AWS::CloudFormation::WaitCondition` whose signal this suite sends, so the calls that have to
//! arrive while an operation is open really do, and each wait ends as soon as the stack has left
//! `*_IN_PROGRESS` after that signal.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

// The awsQuery CloudFormation caller, the whole-emulator router, the settle poll and the XML
// readers are each written ONCE in this test crate: a suite that copies one drifts from the
// others.
use crate::cfn_order_intake_estate_settles_terminally::{
    settled_status, DEPLOY_READS, TEARDOWN_READS,
};
use crate::cloudformation_apigatewayv2_resources::cloudformation;
use crate::cloudwatch_alarm_action_reaches_its_subscribed_queue::router as emulator;
use crate::query_wire::opt_element;

/// The terminal `StackStatus` members the operations below settle on
/// (`com.amazonaws.cloudformation#StackStatus`; the whole terminal catalogue is
/// [`crate::cfn_order_intake_estate_settles_terminally::TERMINAL_STATUSES`], which
/// [`settled_status`] holds every settle to).
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";
const UPDATE_COMPLETE: &str = "UPDATE_COMPLETE";
const DELETE_COMPLETE: &str = "DELETE_COMPLETE";

/// The suffix every NON-terminal member of that enum ends in, which is what "an operation of this
/// stack is still open" means on the wire.
const IN_PROGRESS: &str = "_IN_PROGRESS";

/// The awsQuery error codes the refusals carry: `AlreadyExistsException` is modelled on
/// `CreateStack` (`awsQueryError` code `AlreadyExistsException`, HTTP 400), and `ValidationError`
/// is the code CloudFormation refuses a request it cannot carry out with.
const ALREADY_EXISTS_EXCEPTION: &str = "AlreadyExistsException";
const VALIDATION_ERROR: &str = "ValidationError";

/// The logical ids the estate declares its resources under.
const QUEUE: &str = "OrderQueue";
const ARCHIVE_QUEUE: &str = "ArchiveQueue";
const ALARM: &str = "BacklogAlarm";
const CREATE_GATE: &str = "CreateGate";
const UPDATE_GATE: &str = "UpdateGate";

/// The stack this suite deploys, and a name no stack of the Region ever carries.
const STACK: &str = "cfn-deploy-path-answers";
const NO_SUCH_STACK: &str = "cfn-deploy-path-holds-no-stack";

/// What a gate's `CreationPolicy` asks for: one signal, and a span far longer than the suite
/// takes, since the gate is released by the SIGNAL below and never by running out.
const GATE_TIMEOUT: &str = "PT10M";
const GATE_SIGNALS: usize = 1;

/// The `UniqueId` this suite signals a gate with — "a unique ID of the signal", whose only job is
/// to tell one signal from another.
const SIGNAL_ID: &str = "released-by-the-suite";

/// One gate: an `AWS::CloudFormation::WaitCondition` whose `CreationPolicy.ResourceSignal` holds
/// the stack operation that creates it open until the signal it waits for arrives.
///
/// This is what makes the calls of [`ROWS`] arrive while an operation really is open, without
/// anything here racing a clock or sleeping for one.
fn gate() -> Value {
    json!({
        "Type": "AWS::CloudFormation::WaitCondition",
        "CreationPolicy": {
            "ResourceSignal": { "Count": GATE_SIGNALS, "Timeout": GATE_TIMEOUT }
        }
    })
}

/// One `AWS::SQS::Queue` declaration under `name`.
fn queue(name: String, visibility_timeout: u64) -> Value {
    json!({
        "Type": "AWS::SQS::Queue",
        "Properties": {
            "QueueName": name,
            "VisibilityTimeout": visibility_timeout
        }
    })
}

/// The estate every call here deploys: a queue and a CloudWatch alarm on that queue's own backlog
/// metric — two owning services over two dependency levels, the alarm reading the name the queue
/// publishes — plus the gates `gates` names.
///
/// `visibility_timeout` is what the queue is declared with and `with_an_archive_queue` whether a
/// second queue is declared, so an UPDATE of this estate has both an in-place change and an
/// addition to carry out.
fn estate(
    stack: &str,
    visibility_timeout: u64,
    with_an_archive_queue: bool,
    gates: &[&str],
) -> String {
    let mut resources = json!({
        QUEUE: queue(format!("{stack}-orders"), visibility_timeout),
        ALARM: {
            "Type": "AWS::CloudWatch::Alarm",
            "Properties": {
                "AlarmName": format!("{stack}-backlog"),
                "AlarmDescription": "orders are piling up in the queue",
                "Namespace": "AWS/SQS",
                "MetricName": "ApproximateNumberOfMessagesVisible",
                "Dimensions": [
                    { "Name": "QueueName", "Value": { "Fn::GetAtt": [QUEUE, "QueueName"] } }
                ],
                "Statistic": "Sum",
                "Period": 300,
                "EvaluationPeriods": 1,
                "Threshold": 1,
                "ComparisonOperator": "GreaterThanThreshold",
                "TreatMissingData": "notBreaching"
            }
        }
    });
    let declarations = resources
        .as_object_mut()
        .expect("the declarations are an object");
    if with_an_archive_queue {
        declarations.insert(
            ARCHIVE_QUEUE.to_string(),
            queue(format!("{stack}-archive"), visibility_timeout),
        );
    }
    for logical_id in gates {
        declarations.insert((*logical_id).to_string(), gate());
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Description": "a queue and an alarm on the backlog it holds",
        "Resources": resources
    })
    .to_string()
}

/// The estate as the CREATE declares it: held open by its own gate.
fn held_create(stack: &str) -> String {
    estate(stack, 30, false, &[CREATE_GATE])
}

/// The estate as the UPDATE declares it: the queue retimed, a queue added, and a second gate that
/// holds the update open the way the first held the create.
fn held_update(stack: &str) -> String {
    estate(stack, 60, true, &[CREATE_GATE, UPDATE_GATE])
}

/// The template a REFUSED call submits: a well-formed body, so what the refusal answers is the
/// state of the stack the call named and never the body it carried.
fn submitted_by_a_refused_call(stack: &str) -> String {
    estate(stack, 90, true, &[CREATE_GATE])
}

/// The state the stack a row's call names is in when that call ARRIVES.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Arrives {
    /// The Region holds no stack under the name the call names.
    AtNoSuchStack,
    /// The stack's CREATE is still open.
    WhileTheCreateIsOpen,
    /// The stack's UPDATE is still open.
    WhileTheUpdateIsOpen,
}

impl Arrives {
    /// The prefix of the `StackStatus` such a stack is in where an operation of it is open: what
    /// makes the row's call a SECOND stack-level operation on a busy stack, which is the premise
    /// each of those rows is read under.
    fn open_operation(self) -> Option<&'static str> {
        match self {
            Arrives::AtNoSuchStack => None,
            Arrives::WhileTheCreateIsOpen => Some("CREATE"),
            Arrives::WhileTheUpdateIsOpen => Some("UPDATE"),
        }
    }
}

/// The stack a row's call names, as the row's expected message is built from it: the name the call
/// spells, the stack's own id, and the status the stack is in — read from the service immediately
/// before the call, never taken from any one recorded run.
struct Addressed {
    name: String,
    stack_id: String,
    status: String,
}

/// One row: a stack-level call that is REFUSED, and the modelled refusal it has to be answered
/// with.
struct Row {
    case: &'static str,
    /// The state the stack is in when this call arrives.
    arrives: Arrives,
    /// The stack-level call.
    action: &'static str,
    /// Whether the call submits a template: `CreateStack` and `UpdateStack` do, `DeleteStack`
    /// takes none.
    submits_a_template: bool,
    /// The `Error/Code` the refusal has to carry.
    code: &'static str,
    /// The `Error/Message` it has to carry, built from what the request named and what the service
    /// holds.
    message: fn(&Addressed) -> String,
}

const ROWS: &[Row] = &[
    Row {
        case: "an update of a stack the Region holds none of",
        arrives: Arrives::AtNoSuchStack,
        action: "UpdateStack",
        submits_a_template: true,
        code: VALIDATION_ERROR,
        message: |addressed| format!("Stack [{}] does not exist", addressed.name),
    },
    Row {
        case: "a create repeating the name of a stack whose create is still open",
        arrives: Arrives::WhileTheCreateIsOpen,
        action: "CreateStack",
        submits_a_template: true,
        code: ALREADY_EXISTS_EXCEPTION,
        message: |addressed| format!("Stack [{}] already exists", addressed.name),
    },
    Row {
        case: "an update arriving while the create is still open",
        arrives: Arrives::WhileTheCreateIsOpen,
        action: "UpdateStack",
        submits_a_template: true,
        code: VALIDATION_ERROR,
        message: |addressed| {
            format!(
                "Stack:{} is in {} state and can not be updated.",
                addressed.stack_id, addressed.status
            )
        },
    },
    Row {
        case: "an update arriving while an update is still open",
        arrives: Arrives::WhileTheUpdateIsOpen,
        action: "UpdateStack",
        submits_a_template: true,
        code: VALIDATION_ERROR,
        message: |addressed| {
            format!(
                "Stack:{} is in {} state and can not be updated.",
                addressed.stack_id, addressed.status
            )
        },
    },
    Row {
        case: "a delete arriving while an update is still open",
        arrives: Arrives::WhileTheUpdateIsOpen,
        action: "DeleteStack",
        submits_a_template: false,
        code: VALIDATION_ERROR,
        message: |addressed| {
            format!(
                "Stack [{}] cannot be deleted while in status {}",
                addressed.stack_id, addressed.status
            )
        },
    },
];

/// One stack-level operation the client opens, and the terminal status it has to settle on.
struct Opened {
    case: &'static str,
    action: &'static str,
    /// The template this call submits, where it submits one.
    template: Option<fn(&str) -> String>,
    /// The rows that arrive while the operation this call opens is still open.
    arrives: Option<Arrives>,
    /// The gate that holds the operation open, which this suite signals once those calls have
    /// been made.
    released_by_signalling: Option<&'static str>,
    /// The terminal `StackStatus` it has to settle on.
    settles_in: &'static str,
    /// Whether the stack is addressed by its ID from here on: a deleted stack's name resolves to
    /// no stack, while its events stay addressable by the id the create published.
    addressed_by_id: bool,
}

const OPERATIONS: &[Opened] = &[
    Opened {
        case: "the create of the estate",
        action: "CreateStack",
        template: Some(held_create),
        arrives: Some(Arrives::WhileTheCreateIsOpen),
        released_by_signalling: Some(CREATE_GATE),
        settles_in: CREATE_COMPLETE,
        addressed_by_id: false,
    },
    Opened {
        case: "the update that retimes the queue and adds a table",
        action: "UpdateStack",
        template: Some(held_update),
        arrives: Some(Arrives::WhileTheUpdateIsOpen),
        released_by_signalling: Some(UPDATE_GATE),
        settles_in: UPDATE_COMPLETE,
        addressed_by_id: false,
    },
    Opened {
        case: "the teardown of the estate",
        action: "DeleteStack",
        template: None,
        arrives: None,
        released_by_signalling: None,
        settles_in: DELETE_COMPLETE,
        addressed_by_id: true,
    },
];

/// Make one stack-level call and answer what it was answered with.
async fn stack_level_call(
    router: &MultiServiceRouter,
    action: &str,
    stack: &str,
    template: Option<&str>,
) -> (u16, String) {
    let mut members: Vec<(&str, &str)> = vec![("StackName", stack)];
    if let Some(body) = template {
        members.push(("TemplateBody", body));
    }
    cloudformation(router, action, &members).await
}

/// The `StackStatus` `DescribeStacks` reports for `stack` — a read that has to answer.
async fn reported_status(router: &MultiServiceRouter, case: &str, stack: &str) -> String {
    let (http, body) = cloudformation(router, "DescribeStacks", &[("StackName", stack)]).await;
    assert_eq!(
        http, 200,
        "case {case:?}: expected HTTP 200 from DescribeStacks for {stack}, got {http} with body \
         {body}"
    );
    opt_element(&body, "StackStatus")
        .unwrap_or_else(|| panic!("case {case:?}: expected a StackStatus for {stack}, got {body}"))
}

/// Send the one signal `gate` waits for, which is what releases the operation holding it open.
async fn signal_the_gate(router: &MultiServiceRouter, case: &str, stack: &str, gate: &str) {
    let (http, body) = cloudformation(
        router,
        "SignalResource",
        &[
            ("StackName", stack),
            ("LogicalResourceId", gate),
            ("UniqueId", SIGNAL_ID),
            ("Status", "SUCCESS"),
        ],
    )
    .await;
    assert_eq!(
        http, 200,
        "case {case:?}: expected HTTP 200 from SignalResource for {gate}, got {http} with body \
         {body}"
    );
}

/// Every row whose call arrives in `arrives`: each is answered with the modelled refusal the row
/// states — an HTTP 400 carrying the code and the message — rather than with silence and rather
/// than with a second operation.
async fn refused_calls_that_arrive(
    router: &MultiServiceRouter,
    arrives: Arrives,
    addressed: &Addressed,
) {
    let submitted = submitted_by_a_refused_call(&addressed.name);
    for row in ROWS.iter().filter(|row| row.arrives == arrives) {
        let case = row.case;
        let (http, body) = stack_level_call(
            router,
            row.action,
            &addressed.name,
            row.submits_a_template.then_some(submitted.as_str()),
        )
        .await;
        assert_eq!(
            http, 400,
            "case {case:?}: expected {} to be refused with HTTP 400, got {http} with body {body}",
            row.action
        );
        assert_eq!(
            opt_element(&body, "Code").unwrap_or_default(),
            row.code,
            "case {case:?}: expected the refusal to carry the code {:?}, got {body}",
            row.code
        );
        assert_eq!(
            opt_element(&body, "Message").unwrap_or_default(),
            (row.message)(addressed),
            "case {case:?}: expected the refusal to name what it refused, got {body}"
        );
    }
}

/// RULE: every stack-level call on the deploy path is answered — each of the three opens an
/// operation that settles on its own terminal `StackStatus` once what holds it open releases,
/// every call that cannot be carried out is refused with a modelled code and a message naming
/// what it refused, and a refusal leaves the operation already open to settle terminally all the
/// same.
#[tokio::test]
async fn every_stack_level_call_on_the_deploy_path_is_answered() {
    let router = emulator();

    // A call naming a stack the Region holds none of is refused rather than left unanswered —
    // asked before anything is deployed, which is the state that makes it so.
    refused_calls_that_arrive(
        &router,
        Arrives::AtNoSuchStack,
        &Addressed {
            name: NO_SUCH_STACK.to_string(),
            stack_id: String::new(),
            status: String::new(),
        },
    )
    .await;

    // ...and the one stack-level call that is SERVED for such a name is served: a delete of a
    // stack the Region holds no live one under asks for the state the service is already in, so
    // it succeeds without opening anything rather than refusing or going quiet.
    let case = "a delete of a stack the Region holds none of";
    let (http, body) = stack_level_call(&router, "DeleteStack", NO_SUCH_STACK, None).await;
    assert_eq!(
        http, 200,
        "case {case:?}: expected HTTP 200 from DeleteStack for a name nothing holds, got {http} \
         with body {body}"
    );
    // Served, and nothing opened: the name still resolves to no stack, so that success recorded
    // no operation a client could be left polling.
    let (http, body) = cloudformation(&router, "DescribeStacks", &[("StackName", NO_SUCH_STACK)])
        .await;
    assert_eq!(
        http, 400,
        "case {case:?}: expected the name to still resolve to no stack, got {http} with body \
         {body}"
    );
    assert_eq!(
        opt_element(&body, "Message").unwrap_or_default(),
        format!("Stack with id {NO_SUCH_STACK} does not exist"),
        "case {case:?}: expected the read to refuse the name it holds no stack under, got {body}"
    );

    // The three stack-level operations of one estate in turn: opened, probed while it is open,
    // released, and then waited for.
    let mut stack_id = String::new();
    for opened in OPERATIONS {
        let case = opened.case;
        let submitted = opened.template.map(|build| build(STACK));
        let (http, body) =
            stack_level_call(&router, opened.action, STACK, submitted.as_deref()).await;
        assert_eq!(
            http, 200,
            "case {case:?}: expected HTTP 200 from {}, got {http} with body {body}",
            opened.action
        );
        if stack_id.is_empty() {
            stack_id = opt_element(&body, "StackId").unwrap_or_default();
            assert!(
                !stack_id.is_empty(),
                "case {case:?}: expected {} to publish a StackId, got {body}",
                opened.action
            );
        }

        if let Some(arrives) = opened.arrives {
            // The premise of those rows: the operation this call opened is still open, and it is
            // the operation they arrive beside. The gate declared for it is what holds it there.
            let status = reported_status(&router, case, STACK).await;
            let opening = arrives.open_operation().unwrap_or_default();
            assert!(
                status.ends_with(IN_PROGRESS) && status.starts_with(opening),
                "case {case:?}: expected the stack to still be in a {opening}{IN_PROGRESS} status \
                 while the calls that arrive beside it are made, got {status:?}"
            );
            refused_calls_that_arrive(
                &router,
                arrives,
                &Addressed {
                    name: STACK.to_string(),
                    stack_id: stack_id.clone(),
                    status,
                },
            )
            .await;
        }

        if let Some(gate) = opened.released_by_signalling {
            signal_the_gate(&router, case, STACK, gate).await;
        }

        // ...and the operation settles on its own terminal status, with every read on the deploy
        // path answering at every poll — the refusals above having disturbed nothing.
        let identifier = if opened.addressed_by_id {
            stack_id.as_str()
        } else {
            STACK
        };
        let reads: &[&str] = if opened.addressed_by_id {
            &TEARDOWN_READS
        } else {
            &DEPLOY_READS
        };
        let (settled, described) = settled_status(&router, case, identifier, reads).await;
        assert_eq!(
            settled, opened.settles_in,
            "case {case:?}: expected {} to settle on {:?}, got {settled:?} in {described}",
            opened.action, opened.settles_in
        );
    }
}
