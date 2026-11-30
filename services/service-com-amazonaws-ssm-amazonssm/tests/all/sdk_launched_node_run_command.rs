// SPDX-License-Identifier: CC0-1.0

//! Run Command on a node an SDK client launched ITSELF — `RunInstances` naming an IAM instance
//! profile, with no deployment service in between — from the launch to the command's terminal
//! status.
//!
//! RULE under test, in three parts the parts before them are the premise of:
//!
//! 1. an instance whose instance profile carries a role Amazon EC2 may act as whose policies
//!    permit the call the SSM Agent registers with becomes a managed node a span after its
//!    launch, with nothing but the clock running, so a client polling
//!    `DescribeInstanceInformation` narrowed to that instance's id is eventually answered one
//!    entry for it whose `PingStatus` is `Online` — however the launch was made, because the
//!    registration is derived from the instance, its profile and that role and from nothing
//!    about who created them;
//! 2. a call is decided against the CALLER's own identity-based policies about each resource it
//!    addresses, and a caller no readable document allows is refused HTTP 400
//!    `AccessDeniedException` naming the principal, the action, the resource and the rule that
//!    withheld the grant — and the refused call writes nothing, so the node's own command
//!    history is exactly what it was;
//! 3. a send those policies DO allow mints one command in that node's history, whose invocation
//!    then reaches its terminal status on the clock.
//!
//! The parts are one test because they share one premise: a node only a launch, an instance
//! profile and a registration produce. WHICH instances register is
//! [`crate::ec2_managed_node_registration`]'s table and WHICH resources a send is decided about
//! is [`crate::send_command_authorization`]'s; neither is re-asserted here. What this suite owns
//! is that the SDK-only launch path really hands a usable node over: the registration is waited
//! out on the real clock rather than moved through a store, the history is read NARROWED TO THAT
//! NODE either side of every send, and the allowed send is followed to its terminal status.
//!
//! Every call goes through a front door: the role, its policy attachment and the instance profile
//! over IAM's `awsQuery` wire, the session over AWS STS's `AssumeRole`, the image lookup through
//! this service's own `GetParameter` and the launch over Amazon EC2's `ec2Query` wire, and every
//! Systems Manager call as `POST /` with `X-Amz-Target: AmazonSSM.<Operation>` signed with the
//! access key id of the principal under test. Nothing is seeded into any store and no due instant
//! is moved.
//!
//! The rows differ along what the rule generalises over: what the caller's identity-based policies
//! say about the send — nothing at all, an explicit deny on top of a grant of everything, a grant
//! scoped to another node, a grant scoped to this node, and a grant over the account's resources.

use serde_json::json;

use crate::command_fan_out_per_node_invocations::online;
use crate::ec2_instance_managed_nodes::{Emulator, Grant, REGION, SSM_CORE_POLICY_ARN};
use crate::ec2_managed_node_registration::AL2023_PARAMETER;
use crate::parameter_store::{error_code, error_message};
use crate::run_command_in_the_guest::finished;
use crate::send_command_authorization::{assumed_role, instance_arn, Principal};

/// The published document every send below runs, the one a client reaches for first.
const DOCUMENT: &str = "AWS-RunShellScript";

/// The script every send supplies, as the `commands` parameter that document declares.
const SCRIPT: &str = "echo sdk-launched";

/// The IAM action `SendCommand` is authorized by: this service's `sigv4` signing name and the
/// operation's own name, which is what a refusal names as the action it withheld.
const ACTION: &str = "ssm:SendCommand";

/// The error a call the caller's identity-based policies do not allow is refused with.
const ACCESS_DENIED: &str = "AccessDeniedException";

/// `InstanceInformation$PingStatus` of a node whose agent is responding, from the modelled enum
/// (`smithy_query(query="shape",shape="PingStatus")` — Online, ConnectionLost, Inactive).
const ONLINE: &str = "Online";

/// `InstanceInformation$ResourceType` of a node that is an Amazon EC2 instance, from the modelled
/// enum (`smithy_query(query="shape",shape="ResourceType")` — ManagedInstance, EC2Instance).
const EC2_INSTANCE: &str = "EC2Instance";

/// The terminal status a command invocation of a script the guest performs reaches
/// (`CommandInvocationStatus`).
const SUCCESS: &str = "Success";

/// The name of the role the launched instance's profile carries, which is also what the node it
/// registers reports as its `IamRole`.
const NODE_ROLE: &str = "sdk-launched-node-role";

/// A well-formed managed-node id this account holds no instance under, so a row can grant the
/// send on ANOTHER node's resource (`MANAGED_NODE_ID_PATTERN`: `i-` and 17 hexadecimal digits).
const ANOTHER_NODE_ID: &str = "i-0123456789abcdef0";

/// One row: who signs the send, and what that principal's identity-based policies make of it —
/// the clause a refusal must carry, or `None` where the send is allowed.
struct Row {
    case: &'static str,
    principal: Principal,
    refused_with: Option<String>,
}

/// The clause a refusal carries when an explicit deny decided it.
fn explicit_deny() -> String {
    "with an explicit deny in an identity-based policy".to_string()
}

/// The clause a refusal carries when no readable document allows the action at all.
fn no_policy_allows() -> String {
    format!("because no identity-based policy allows the {ACTION} action")
}

/// The image id the public parameter `name` resolves to, read through this service's own
/// `GetParameter` — the way an SDK client resolves the current image before it launches from it.
async fn image_named_by(emulator: &Emulator, case: &str, name: &str) -> String {
    let (status, answered) = emulator
        .ssm(REGION, "GetParameter", &json!({"Name": name}))
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: GetParameter {name} must resolve an image id, got {status}: {answered}"
    );
    answered["Parameter"]["Value"]
        .as_str()
        .unwrap_or_else(|| {
            panic!("case {case:?}: GetParameter {name} must report a value, got {answered}")
        })
        .to_string()
}

/// The ids of the commands this Region's history holds FOR ONE NODE — `ListCommands` narrowed by
/// `InstanceId`, which is the read a client checks a node's command history with.
async fn commands_of(emulator: &Emulator, case: &str, instance: &str) -> Vec<String> {
    let (status, answered) = emulator
        .ssm(REGION, "ListCommands", &json!({"InstanceId": instance}))
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: ListCommands for {instance} must be served, got {status}: {answered}"
    );
    answered["Commands"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .map(|entry| entry["CommandId"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

/// The whole path of the rule on one SDK-launched node: it comes under management on its own, a
/// send no document allows is refused and writes nothing, and a send that is allowed settles.
#[tokio::test]
async fn a_node_an_sdk_client_launched_takes_the_sends_its_caller_may_make_and_no_others() {
    let emulator = Emulator::new();
    let case = "the SDK launch";

    // The launch an SDK client makes: an instance profile whose role carries the AWS-managed
    // policy AWS documents for a node Systems Manager is to manage, an image resolved through the
    // public parameter that names the current one, and `RunInstances` naming that profile.
    let profile = emulator
        .profile(case, NODE_ROLE, &Grant::Attached(SSM_CORE_POLICY_ARN))
        .await;
    let image = image_named_by(&emulator, case, AL2023_PARAMETER).await;
    let instance = emulator.launch(case, &image, Some(&profile)).await;

    // Part 1. No due instant is moved here: the registration the launch owes falls due with
    // nothing but the clock running, which is all a client waiting for its node can depend on, so
    // the wait is a LOOK AGAIN until it holds rather than a pause of any fixed length.
    let node = online(&emulator, case, &instance).await;
    assert_eq!(
        node["PingStatus"].as_str(),
        Some(ONLINE),
        "case {case:?}: expected the launched instance reported {ONLINE}, got {node}"
    );
    assert_eq!(
        node["ResourceType"].as_str(),
        Some(EC2_INSTANCE),
        "case {case:?}: expected the node of an EC2 instance, got {node}"
    );
    assert_eq!(
        node["IamRole"].as_str(),
        Some(NODE_ROLE),
        "case {case:?}: expected the node to report the role its profile carries, got {node}"
    );

    // A node nothing has been sent to holds no command history of its own.
    let held = commands_of(&emulator, case, &instance).await;
    assert!(
        held.is_empty(),
        "case {case:?}: expected a node nothing was sent to to hold no command, got {held:?}"
    );

    let resource = instance_arn(&instance);
    let allow_everything = r#"{"Version":"2012-10-17","Statement":[
        {"Effect":"Allow","Action":"ssm:*","Resource":"*"}]}"#;
    let allow_everything_but_deny_the_send = format!(
        r#"{{"Version":"2012-10-17","Statement":[
        {{"Effect":"Allow","Action":"ssm:*","Resource":"*"}},
        {{"Effect":"Deny","Action":"{ACTION}","Resource":"*"}}]}}"#
    );
    let allow_another_node = format!(
        r#"{{"Version":"2012-10-17","Statement":[{{"Effect":"Allow",
        "Action":"{ACTION}","Resource":"{}"}}]}}"#,
        instance_arn(ANOTHER_NODE_ID)
    );
    let allow_this_node = format!(
        r#"{{"Version":"2012-10-17","Statement":[{{"Effect":"Allow",
        "Action":"{ACTION}","Resource":"{resource}"}}]}}"#
    );
    let allow_the_send_anywhere = format!(
        r#"{{"Version":"2012-10-17","Statement":[{{"Effect":"Allow",
        "Action":"{ACTION}","Resource":"*"}}]}}"#
    );

    // The refused rows come FIRST, so the history every one of them reads back is still the empty
    // one a fresh node holds, and the allowed rows after them are what puts anything in it.
    let rows = vec![
        Row {
            case: "a session carrying no policy at all",
            principal: assumed_role(&emulator, case, "sdk-send-noperm", None).await,
            refused_with: Some(no_policy_allows()),
        },
        Row {
            case: "a session allowed the send on ANOTHER node",
            principal: assumed_role(
                &emulator,
                case,
                "sdk-send-other-node",
                Some(&allow_another_node),
            )
            .await,
            refused_with: Some(no_policy_allows()),
        },
        Row {
            case: "a session allowed everything with an explicit deny of the send on top",
            principal: assumed_role(
                &emulator,
                case,
                "sdk-send-denied",
                Some(&allow_everything_but_deny_the_send),
            )
            .await,
            refused_with: Some(explicit_deny()),
        },
        Row {
            case: "a session allowed the send on THIS node",
            principal: assumed_role(&emulator, case, "sdk-send-this-node", Some(&allow_this_node))
                .await,
            refused_with: None,
        },
        Row {
            case: "a session allowed the send on the account's resources",
            principal: assumed_role(
                &emulator,
                case,
                "sdk-send-anywhere",
                Some(&allow_the_send_anywhere),
            )
            .await,
            refused_with: None,
        },
        Row {
            case: "a session allowed every call of this service",
            principal: assumed_role(&emulator, case, "sdk-send-admin", Some(allow_everything))
                .await,
            refused_with: None,
        },
    ];

    // Every send that was served, as `(case, command id)`: each one's terminal status is owed from
    // its OWN send, so they are waited for after the loop and the waits overlap.
    let mut served: Vec<(&str, String)> = Vec::new();
    for row in rows {
        let Row {
            case,
            principal,
            refused_with,
        } = row;
        let before = commands_of(&emulator, case, &instance).await;
        let (status, answered) = emulator
            .ssm_as(
                &principal.access_key_id,
                REGION,
                "SendCommand",
                &json!({
                    "DocumentName": DOCUMENT,
                    "InstanceIds": [instance],
                    "Parameters": {"commands": [SCRIPT]},
                }),
            )
            .await;
        match refused_with {
            // Part 2: the refusal, and the history it left alone.
            Some(clause) => {
                assert_eq!(
                    (status, error_code(&answered).as_str()),
                    (400, ACCESS_DENIED),
                    "case {case:?}: expected the send refused {ACCESS_DENIED}, got {status}: \
                     {answered}"
                );
                assert_eq!(
                    error_message(&answered),
                    format!(
                        "User: {} is not authorized to perform: {ACTION} on resource: {resource} \
                         {clause}",
                        principal.arn
                    ),
                    "case {case:?}: expected the refusal to name the principal, the action, the \
                     node's ARN and the rule, got {answered}"
                );
                let after = commands_of(&emulator, case, &instance).await;
                assert_eq!(
                    after, before,
                    "case {case:?}: expected a refused send to leave the node's command history \
                     as it was ({before:?}), got {after:?}"
                );
            }
            // Part 3: the send that is allowed, and the one command it minted.
            None => {
                assert_eq!(
                    status, 200,
                    "case {case:?}: expected the send to be served, got {status}: {answered}"
                );
                let command = answered["Command"]["CommandId"]
                    .as_str()
                    .unwrap_or_else(|| {
                        panic!("case {case:?}: the send must mint a command id, got {answered}")
                    })
                    .to_string();
                assert_eq!(
                    answered["Command"]["InstanceIds"],
                    json!([instance]),
                    "case {case:?}: expected the command to name the node it was sent to, got \
                     {answered}"
                );
                let after = commands_of(&emulator, case, &instance).await;
                assert_eq!(
                    after.len(),
                    before.len() + 1,
                    "case {case:?}: expected the served send to mint one command in the node's \
                     history, got {after:?} where it held {before:?}"
                );
                assert!(
                    after.contains(&command),
                    "case {case:?}: expected the node's history to hold {command}, got {after:?}"
                );
                served.push((case, command));
            }
        }
    }

    for (case, command) in &served {
        let answered = finished(&emulator, case, command, &instance).await;
        assert_eq!(
            answered["Status"].as_str(),
            Some(SUCCESS),
            "case {case:?}: expected the invocation of {command} to reach {SUCCESS}, got \
             {answered}"
        );
        assert_eq!(
            answered["StatusDetails"].as_str(),
            Some(SUCCESS),
            "case {case:?}: expected the detailed status to be the same word, got {answered}"
        );
        assert_eq!(
            answered["ResponseCode"].as_i64(),
            Some(0),
            "case {case:?}: expected the exit code of a script the guest performed, got {answered}"
        );
    }
}
