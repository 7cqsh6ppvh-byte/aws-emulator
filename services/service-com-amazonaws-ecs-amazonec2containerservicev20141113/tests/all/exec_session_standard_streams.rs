// SPDX-License-Identifier: CC0-1.0

//! Both STREAMS an execute-command session writes, and the CREDENTIALS the calls it makes
//! present — driven end to end over the data channel the session's own `streamUrl` names.
//!
//! # The rule under test
//!
//! > The session `ExecuteCommand` opens on a `RUNNING`, exec-enabled task whose
//! > `ExecuteCommandAgent` managed agent is running is the CONTAINER's own session carried
//! > whole: what a line typed into it writes on standard output and what it writes on standard
//! > error both reach the client on that session's channel, each wherever the shell's own
//! > redirections send it; and the AWS calls that session makes are signed with the
//! > credentials of the role `TaskDefinition$taskRoleArn` names — "the role that grants
//! > containers in the task permission to call Amazon Web Services APIs on your behalf" — so
//! > the identity such a call reports is that role's own session, opened under the task it was
//! > opened for, and never another role's.
//!
//! # What the rows span
//!
//! For the streams: which of the two a line writes on, lines that write on both, and every way
//! the shell moves one of them — output duplicated onto the error stream, a diagnostic sent to
//! a file instead of the stream, output sent to a file, and a diagnostic duplicated onto
//! standard output so a pipeline stage reads it. The rows run in ORDER inside one session,
//! because the later ones read back what the earlier ones wrote to the container's filesystem.
//!
//! For the credentials: the FORM of the call the client types — the answer as the CLI prints it
//! by default, as tab-separated values, addressed at a Region of its own, projected down to the
//! ARN alone, and inside a program that branches on the call's status — and whether this
//! account's IAM holds a record of the task role at all.
//!
//! Nothing is asserted off a state struct: the cluster, the revisions and the launches go
//! through Amazon ECS's own front door, the roles through IAM's own `CreateRole` and
//! `PutRolePolicy`, every session is opened through `ExecuteCommand`'s own wire call, and every
//! byte asserted on is read off a real connection to the announced channel, framed by the one
//! Session Manager client these suites share ([`crate::exec_session_data_channel::dial`]).

use std::sync::Arc;

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    cluster_with_capacity, iam, list, ok, poll_until, string, ACCOUNT, SIGNED_REGION,
};
use crate::exec_session_data_channel::{
    agent_status, dial, long_running_container, session_of, Channel,
};

/// The cluster every task of this suite runs in.
const CLUSTER: &str = "execstreams";

/// The one container of every revision below.
const CONTAINER: &str = "app";

/// The command a client asks an interactive session for.
const SHELL: &str = "/bin/sh";

/// The status a started task and a connected agent both report.
const RUNNING: &str = "RUNNING";

/// The service principal Amazon ECS assumes a task's role as, and the action it performs to do
/// it.
const ECS_TASKS_PRINCIPAL: &str = "ecs-tasks.amazonaws.com";
const ASSUME_ROLE: &str = "sts:AssumeRole";

/// The actions the execute-command agent needs on the Systems Manager message gateway to
/// connect its channels at all, named here by the service wildcard that covers them: a task
/// role granting none of them leaves the agent unconnected, so no session is opened on it.
const CHANNEL_WILDCARD: [&str; 1] = ["ssmmessages:*"];

/// A path the container's filesystem holds nothing under, and what `cat` says about one — the
/// shared reading of that utility words it `cat: <path>: <what the filesystem answered>`
/// (`service_common::posix_shell_files`), and a path that resolves to nothing answers
/// `No such file or directory`.
const ABSENT_PATH: &str = "/tmp/exec-streams-absent";
const ABSENT_DIAGNOSTIC: &str = "cat: /tmp/exec-streams-absent: No such file or directory";

/// One row of the stream table: the line a client types, and what the channel must and must not
/// carry for it.
struct StreamRow {
    case: &'static str,
    /// The line typed into the session.
    line: &'static str,
    /// What the stream must carry once that line has run.
    present: &'static [&'static str],
    /// What it must NOT carry — a stream the shell sent somewhere else.
    absent: &'static [&'static str],
}

/// The rows, in the order one session runs them: each writes on one or both streams, and the
/// ones that read a file back read what an earlier row wrote.
///
/// Every expected value is COMPUTED by the session rather than typed, so a terminal's echo of
/// the keystrokes cannot satisfy an assertion: the words a row types are assembled from a
/// variable the session holds.
const STREAM_ROWS: &[StreamRow] = &[
    StreamRow {
        case: "a line writing on standard output",
        line: "WHERE=out; echo written-on-$WHERE",
        present: &["written-on-out"],
        absent: &[],
    },
    StreamRow {
        case: "a line whose output is duplicated onto the error stream",
        line: "WHERE=err; echo written-on-$WHERE 1>&2",
        present: &["written-on-err"],
        absent: &[],
    },
    StreamRow {
        case: "a command whose diagnostic is its own",
        line: "cat /tmp/exec-streams-absent",
        present: &[ABSENT_DIAGNOSTIC],
        absent: &[],
    },
    StreamRow {
        case: "one line writing on both streams",
        line: "PAIR=pair; echo $PAIR-to-output; echo $PAIR-to-error 1>&2",
        present: &["pair-to-output", "pair-to-error"],
        absent: &[],
    },
    StreamRow {
        case: "output a redirection sends to a file instead of the stream",
        line: "GONE=nowhere; echo seen-$GONE > /tmp/exec-streams-out",
        present: &[],
        absent: &["seen-nowhere"],
    },
    StreamRow {
        case: "that file, read back",
        line: "cat /tmp/exec-streams-out",
        present: &["seen-nowhere"],
        absent: &[],
    },
    StreamRow {
        case: "a diagnostic a redirection keeps off the stream",
        line: "cat /tmp/exec-streams-absent 2> /tmp/exec-streams-diag",
        present: &[],
        absent: &[ABSENT_DIAGNOSTIC],
    },
    StreamRow {
        case: "the file that diagnostic went to, read back",
        line: "cat /tmp/exec-streams-diag",
        present: &[ABSENT_DIAGNOSTIC],
        absent: &[],
    },
    StreamRow {
        case: "a diagnostic duplicated onto standard output and read by a pipeline stage",
        line: "cat /tmp/exec-streams-absent 2>&1 | grep directory",
        present: &[ABSENT_DIAGNOSTIC],
        absent: &[],
    },
];

/// A router carrying Amazon ECS, IAM — which HOLDS the task roles a session's credentials are
/// vended for — and the token service, which MINTS those sessions and answers the identity call
/// a client types, over ONE shared engine.
fn emulator() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_ecs_amazonec2containerservicev20141113::EmulatedService::new(
            Arc::clone(&engine),
        ),
    );
    router.register_service(
        service_com_amazonaws_iam_awsidentitymanagementv20100508::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(
        service_com_amazonaws_sts_awssecuritytokenservicev20110615::EmulatedService::new(engine),
    );
    router
}

/// Create one role through IAM's OWN API, trusted by Amazon ECS to assume it and allowing
/// `actions`, and answer its ARN.
async fn create_role(
    router: &MultiServiceRouter,
    name: &str,
    actions: &[&str],
    case: &str,
) -> String {
    let trust = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": [ECS_TASKS_PRINCIPAL] },
            "Action": [ASSUME_ROLE],
        }],
    })
    .to_string();
    iam(
        router,
        "CreateRole",
        &[
            ("RoleName", name.to_string()),
            ("AssumeRolePolicyDocument", trust),
        ],
        case,
    )
    .await;
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [{ "Effect": "Allow", "Action": actions, "Resource": "*" }],
    })
    .to_string();
    iam(
        router,
        "PutRolePolicy",
        &[
            ("RoleName", name.to_string()),
            ("PolicyName", "execStreams".to_string()),
            ("PolicyDocument", document),
        ],
        case,
    )
    .await;
    role_arn(name)
}

/// The ARN of a role of this account, whether or not its IAM holds a record of it.
fn role_arn(name: &str) -> String {
    format!("arn:aws:iam::{ACCOUNT}:role/{name}")
}

/// One task read back through `DescribeTasks`.
async fn describe_task(router: &MultiServiceRouter, task_arn: &str, case: &str) -> Value {
    let body = ok(
        router,
        "DescribeTasks",
        json!({ "cluster": CLUSTER, "tasks": [task_arn] }),
        case,
    )
    .await;
    list(&body, "tasks", case)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the task back, got {body}"))
}

/// Register one revision of `family` running under `role_arn`, place ONE exec-enabled task of
/// it, and answer that task's ARN. The task is NOT waited for here, so a case that places
/// several waits for the longest of them rather than for their sum.
async fn placed_task(
    router: &MultiServiceRouter,
    family: &str,
    role_arn: &str,
    case: &str,
) -> String {
    ok(
        router,
        "RegisterTaskDefinition",
        json!({
            "family": family,
            "taskRoleArn": role_arn,
            "containerDefinitions": [long_running_container(CONTAINER)],
        }),
        case,
    )
    .await;
    let body = ok(
        router,
        "RunTask",
        json!({
            "cluster": CLUSTER,
            "taskDefinition": family,
            "count": 1,
            "enableExecuteCommand": true,
        }),
        case,
    )
    .await;
    let tasks = list(&body, "tasks", case);
    string(
        tasks
            .first()
            .unwrap_or_else(|| panic!("case {case:?}: expected one launched task, got {body}")),
        "taskArn",
        case,
    )
}

/// Look at one task again until it is RUNNING with its execute-command agent connected — the
/// condition a session is opened on. Both the start and the agent's connection are owed by the
/// CLOCK, so the condition is polled for rather than slept on.
async fn ready_task(router: &MultiServiceRouter, task_arn: &str, case: &str) {
    poll_until(
        case,
        "the task to reach RUNNING with its execute-command agent connected",
        || describe_task(router, task_arn, case),
        |task| {
            task["lastStatus"].as_str() == Some(RUNNING)
                && agent_status(task, CONTAINER, case).as_deref() == Some(RUNNING)
        },
    )
    .await;
}

/// Open a session on `task_arn`'s container and dial the channel its `streamUrl` names.
async fn carried_session(router: &MultiServiceRouter, task_arn: &str, case: &str) -> Channel {
    let answer = ok(
        router,
        "ExecuteCommand",
        json!({
            "cluster": CLUSTER,
            "task": task_arn,
            "container": CONTAINER,
            "command": SHELL,
            "interactive": true,
        }),
        case,
    )
    .await;
    let (_, stream_url, token) = session_of(&answer, case);
    dial(case, &stream_url, &token)
        .await
        .unwrap_or_else(|| panic!("case {case:?}: the session's channel must carry it"))
}

/// Type `line` into a carried session and answer everything the stream delivered for it.
///
/// A SENTINEL line is typed after it and read for, so a case deciding that something is ABSENT
/// has read the whole of what the line wrote before it decides: the session answers one
/// message per message it is sent, in order, so the sentinel's arrival is the proof that the
/// line before it is over.
async fn typed_and_read(channel: &mut Channel, case: &str, line: &str, sentinel: &str) -> String {
    channel.type_line(case, line).await;
    channel
        .type_line(case, &format!("echo {sentinel}"))
        .await;
    channel.read_until(case, sentinel).await
}

/// RULE: both of the streams a line typed into an execute-command session writes on reach the
/// client on that session's channel, each wherever the shell's own redirections send it.
#[tokio::test]
async fn both_streams_of_a_session_reach_the_client_on_its_channel() {
    let case = "the streams of an exec session";
    let router = emulator();
    cluster_with_capacity(&router, CLUSTER, case).await;
    let role = create_role(&router, "execStreamsTaskRole", &CHANNEL_WILDCARD, case).await;
    let task_arn = placed_task(&router, "execstreams", &role, case).await;
    ready_task(&router, &task_arn, case).await;
    let mut channel = carried_session(&router, &task_arn, case).await;

    for (index, row) in STREAM_ROWS.iter().enumerate() {
        let case = format!("{case}: {}", row.case);
        let sentinel = format!("row-{index}-is-over");
        let read = typed_and_read(&mut channel, &case, row.line, &sentinel).await;
        for wanted in row.present {
            assert!(
                read.contains(wanted),
                "case {case:?}: expected the stream to carry {wanted:?}, got {read:?}"
            );
        }
        for unwanted in row.absent {
            assert!(
                !read.contains(unwanted),
                "case {case:?}: expected the stream to carry none of {unwanted:?}, got {read:?}"
            );
        }
    }

    // The absent path really is absent: a row above asserted the diagnostic a missing file
    // earns, so the stream's own report of that file says it is still missing rather than
    // something the rows created.
    let case = format!("{case}: the path the diagnostics were about");
    let read = typed_and_read(
        &mut channel,
        &case,
        &format!("cat {ABSENT_PATH}"),
        "absence-is-over",
    )
    .await;
    assert!(
        read.contains(ABSENT_DIAGNOSTIC),
        "case {case:?}: expected the container's own diagnostic for a path it holds nothing \
         under, got {read:?}"
    );
}

/// RULE: the AWS calls an execute-command session makes are signed with the credentials of the
/// task's own `taskRoleArn` role, so the identity a call typed into the session reports is that
/// role's session — opened under the task it was opened for — and never another role's; a role
/// this account's IAM holds no record of is one nothing can be shown about, so the session's
/// calls present the credential every other in-process call of this emulator presents.
#[tokio::test]
async fn a_sessions_own_calls_report_the_identity_of_its_task_role() {
    let case = "the credentials of an exec session";
    let router = emulator();
    cluster_with_capacity(&router, CLUSTER, case).await;

    // The role this account HOLDS, and a second role of the same account that it holds nothing
    // under — the two sides of what can be shown about a task role.
    let held_name = "execIdentityTaskRole";
    let held = create_role(&router, held_name, &CHANNEL_WILDCARD, case).await;
    let unheld_name = "execIdentityUnknownRole";
    let unheld = role_arn(unheld_name);
    // A role of its own, named by no task below: its session must appear nowhere.
    let other_name = "execIdentityOtherRole";
    create_role(&router, other_name, &CHANNEL_WILDCARD, case).await;

    // Both tasks are placed first and waited for afterwards, so the suite waits for the longer
    // of the two launches rather than for their sum.
    let held_task = placed_task(&router, "execidentityheld", &held, "a task of a held role").await;
    let unheld_task =
        placed_task(&router, "execidentityunheld", &unheld, "a task of an unheld role").await;
    ready_task(&router, &held_task, "a task of a held role").await;
    ready_task(&router, &unheld_task, "a task of an unheld role").await;

    let task_id = held_task.rsplit('/').next().unwrap_or_default().to_string();
    // The session a task's role is assumed under is named for the TASK
    // (`arn:<partition>:sts::<account>:assumed-role/<role name>/<task id>`).
    let wanted_session = format!("assumed-role/{held_name}/{task_id}");
    let other_session = format!("assumed-role/{other_name}");

    let mut channel = carried_session(&router, &held_task, "a session of a held role").await;

    // The rows differ in the FORM of the call the client types, not in what it asks: each is
    // really performed, so what comes back is the identity the token service answered.
    let rows: [(&str, String, bool, &str); 5] = [
        (
            "the answer as the CLI prints it by default",
            "aws sts get-caller-identity".to_string(),
            true,
            "",
        ),
        (
            "the answer as tab-separated values",
            "aws sts get-caller-identity --output text".to_string(),
            true,
            "",
        ),
        (
            "the call addressing a Region of its own",
            format!("aws sts get-caller-identity --region {SIGNED_REGION}"),
            true,
            "",
        ),
        (
            "the answer projected down to the ARN alone",
            "aws sts get-caller-identity --query Arn --output text".to_string(),
            true,
            "",
        ),
        (
            "a program branching on the status of the call",
            "if aws sts get-caller-identity > /tmp/exec-identity; then echo call-ok; else echo \
             call-failed; fi"
                .to_string(),
            false,
            "call-ok",
        ),
    ];
    for (index, (row, line, reports_identity, also)) in rows.into_iter().enumerate() {
        let case = format!("{case}: {row}");
        let sentinel = format!("identity-{index}-is-over");
        let read = typed_and_read(&mut channel, &case, &line, &sentinel).await;
        if reports_identity {
            assert!(
                read.contains(&wanted_session),
                "case {case:?}: expected the session of the task's own role \
                 {wanted_session:?}, got {read:?}"
            );
            assert!(
                read.contains(ACCOUNT),
                "case {case:?}: expected the account the identity belongs to, got {read:?}"
            );
        }
        if !also.is_empty() {
            assert!(
                read.contains(also),
                "case {case:?}: expected the stream to carry {also:?}, got {read:?}"
            );
        }
        assert!(
            !read.contains(&other_session),
            "case {case:?}: expected no other role's session anywhere on the stream, got \
             {read:?}"
        );
    }

    // The branching row sent the answer to a file, so the identity it wrote is read back
    // through the container's own filesystem: the call it branched on really answered one.
    let case_file = format!("{case}: the file the branching call wrote");
    let read = typed_and_read(
        &mut channel,
        &case_file,
        "cat /tmp/exec-identity",
        "identity-file-is-over",
    )
    .await;
    assert!(
        read.contains(&wanted_session),
        "case {case_file:?}: expected the identity the call wrote to the file, got {read:?}"
    );

    // A task role this account's IAM holds NO record of is a role whose session was never
    // opened, so a session of such a task reports no session of it: what the identity of a
    // role nothing could be shown about stands in as is not this rule's, and is pinned
    // nowhere here.
    let case_unheld = format!("{case}: a session of a role this account holds nothing under");
    let mut unheld_channel = carried_session(&router, &unheld_task, &case_unheld).await;
    let read = typed_and_read(
        &mut unheld_channel,
        &case_unheld,
        "aws sts get-caller-identity --query Arn --output text",
        "unheld-is-over",
    )
    .await;
    assert!(
        !read.contains("assumed-role/"),
        "case {case_unheld:?}: expected no assumed-role session at all for a role that was \
         never resolved, got {read:?}"
    );
}
