// SPDX-License-Identifier: CC0-1.0

//! The PROCESS TABLE a running container's program reads, over HTTP end to end.
//!
//! RULE: a running container's processes exist and are visible to a program inside it — the
//! program the container was exec'd with, and every utility that program runs while it runs,
//! the one reading the table included — and WHICH containers' processes one listing holds is
//! what the task definition's `pidMode` decides: "if `task` is specified, all containers within
//! the specified task share the same process namespace. If no value is specified, the The
//! default is a private namespace for each container", and "if `host` is specified, all
//! containers within the tasks that specified the `host` PID mode on the same container
//! instance share the same process namespace" (`TaskDefinition$pidMode`).
//!
//! Three suites, each a table over what the rule generalises over:
//!
//! 1. WHO a container sees inside one task — the `pidMode` the definition states (`task`, none)
//!    against the sibling container's own argument vector.
//! 2. WHAT one listing writes — the format the invocation names (`-o` field lists, the `-e`
//!    selection, repeated options), against the titles and the columns each asks for.
//! 3. WHO a container sees across the tasks of one container instance — `pidMode` `host`
//!    against none.
//!
//! CloudWatch Logs is mounted BESIDE Amazon ECS on the SAME engine, so each listing travels the
//! real in-process callback into the real log service and is read back with that service's own
//! `GetLogEvents`: nothing here reads a process table in process.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::ecs_wire::{
    cluster_with_capacity, create_cluster, emulator_with_cloudwatch_and_logs, list, logs, ok,
    poll_until, present_count, register_instance, string, SIGNED_REGION,
};

/// The log group every container of this suite delivers its listing to, created through
/// CloudWatch Logs' own API before any task is launched.
const LOG_GROUP: &str = "/emulator/ecs/process-table";

/// The `awslogs-stream-prefix` the task definitions below configure, and so the first segment
/// of every stream name they deliver to.
const STREAM_PREFIX: &str = "ps";

/// The image the containers start from: one this emulator holds no image of, so what every row
/// observes is the container's own program and nothing an image shipped into it.
const IMAGE: &str = "public.ecr.aws/docker/library/busybox:1.36";

/// The line a container writes before its listing, and the one after it, so the test reads the
/// listing as the program delimited it rather than by counting events.
const BEGIN: &str = "BEGIN-PS";
const END: &str = "END-PS";

/// The volume the two containers of one task share, which is how the observer waits for its
/// sibling to be UP before it reads the process table: a file the sibling creates after its own
/// program has started is a condition, not a span.
const SHARED_VOLUME: &str = "shared";

/// Where that volume is mounted in both containers.
const SHARED_PATH: &str = "/shared";

/// The file the sibling creates once it is running.
const UP_FILE: &str = "/shared/up";

/// Create the log group every row delivers to.
async fn create_log_group(router: &MultiServiceRouter, case: &str) {
    let (status, body) = logs(
        router,
        "CreateLogGroup",
        json!({ "logGroupName": LOG_GROUP }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected CreateLogGroup to answer 200, got {status} with {body}"
    );
}

/// The messages CloudWatch Logs holds in `stream`, oldest first. An unknown stream reads as no
/// messages, which is what a stream nothing was delivered to holds.
async fn delivered(router: &MultiServiceRouter, stream: &str) -> Vec<String> {
    let (status, body) = logs(
        router,
        "GetLogEvents",
        json!({
            "logGroupName": LOG_GROUP,
            "logStreamName": stream,
            "startFromHead": true,
        }),
    )
    .await;
    if status != 200 {
        return Vec::new();
    }
    body["events"]
        .as_array()
        .map(|events| {
            events
                .iter()
                .filter_map(|event| event["message"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// The stream the `awslogs` driver delivers one container of one task to:
/// `<prefix>/<container name>/<task id>`, the naming that driver's own
/// `awslogs-stream-prefix` documentation states. Spelled out here rather than imported, so a
/// wrong naming in the implementation cannot make a row pass.
fn stream_of(container: &str, task_arn: &str) -> String {
    let task_id = task_arn.rsplit('/').next().unwrap_or_default();
    format!("{STREAM_PREFIX}/{container}/{task_id}")
}

/// Wait until the whole listing one container wrote has been delivered — the lines between
/// [`BEGIN`] and [`END`] — and answer the lines of that stream.
async fn wrote_a_listing(router: &MultiServiceRouter, stream: &str, case: &str) -> Vec<String> {
    let delivered = poll_until(
        case,
        &format!("the listing the container wrote in {stream}"),
        || async { json!(delivered(router, stream).await) },
        |lines| {
            lines
                .as_array()
                .is_some_and(|lines| lines.iter().any(|line| line.as_str() == Some(END)))
        },
    )
    .await;
    delivered
        .as_array()
        .map(|lines| {
            lines
                .iter()
                .filter_map(|line| line.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// One container definition that runs `command`, delivering its output to [`LOG_GROUP`] through
/// the `awslogs` driver. `shared` mounts the volume the containers of one task share.
fn container(name: &str, command: &[&str], essential: bool, shared: bool) -> Value {
    let mut definition = json!({
        "name": name,
        "image": IMAGE,
        "memory": 128,
        "essential": essential,
        "command": command,
        "logConfiguration": {
            "logDriver": "awslogs",
            "options": {
                "awslogs-group": LOG_GROUP,
                "awslogs-region": SIGNED_REGION,
                "awslogs-stream-prefix": STREAM_PREFIX,
            },
        },
    });
    if shared {
        definition["mountPoints"] = json!([{
            "sourceVolume": SHARED_VOLUME,
            "containerPath": SHARED_PATH,
            "readOnly": false,
        }]);
    }
    definition
}

/// Register one revision of `family` holding `containers`, with the `pidMode` `pid_mode` names
/// and, when `shared`, the volume those containers mount.
async fn register(
    router: &MultiServiceRouter,
    family: &str,
    pid_mode: Option<&str>,
    containers: Vec<Value>,
    shared: bool,
    case: &str,
) -> String {
    let mut request = json!({
        "family": family,
        "containerDefinitions": containers,
    });
    if let Some(pid_mode) = pid_mode {
        request["pidMode"] = json!(pid_mode);
    }
    if shared {
        request["volumes"] = json!([{ "name": SHARED_VOLUME, "host": {} }]);
    }
    let body = ok(router, "RegisterTaskDefinition", request, case).await;
    // The registration reads the member back, which is what the containers' namespaces are
    // resolved from.
    let read_back = body["taskDefinition"]["pidMode"].as_str().map(str::to_string);
    assert_eq!(
        read_back.as_deref(),
        pid_mode,
        "case {case:?}: expected the revision to read back pidMode {pid_mode:?}, got \
         {read_back:?}"
    );
    string(&body["taskDefinition"], "taskDefinitionArn", case)
}

/// Launch one standalone task of `task_definition` in `cluster` and answer its ARN.
async fn run_task(
    router: &MultiServiceRouter,
    cluster: &str,
    task_definition: &str,
    case: &str,
) -> String {
    let body = ok(
        router,
        "RunTask",
        json!({
            "cluster": cluster,
            "taskDefinition": task_definition,
            "launchType": "EC2",
        }),
        case,
    )
    .await;
    let tasks = list(&body, "tasks", case);
    assert_eq!(
        tasks.len(),
        1,
        "case {case:?}: expected RunTask to place one task, got {body}"
    );
    string(&tasks[0], "taskArn", case)
}

/// Place one task of `task_definition` on the container instance `instance_arn` and answer its
/// ARN — which is how two tasks are put on the SAME host.
async fn start_task(
    router: &MultiServiceRouter,
    cluster: &str,
    task_definition: &str,
    instance_arn: &str,
    case: &str,
) -> String {
    let body = ok(
        router,
        "StartTask",
        json!({
            "cluster": cluster,
            "taskDefinition": task_definition,
            "containerInstances": [instance_arn],
        }),
        case,
    )
    .await;
    let tasks = list(&body, "tasks", case);
    assert_eq!(
        tasks.len(),
        1,
        "case {case:?}: expected StartTask to place one task, got {body}"
    );
    string(&tasks[0], "taskArn", case)
}

/// The exit status the container `container` of `task_arn` ended with, once it has one.
async fn exit_code(
    router: &MultiServiceRouter,
    cluster: &str,
    task_arn: &str,
    container: &str,
    case: &str,
) -> i64 {
    let task = poll_until(
        case,
        &format!("the exitCode of container {container}"),
        || async {
            ok(
                router,
                "DescribeTasks",
                json!({ "cluster": cluster, "tasks": [task_arn] }),
                case,
            )
            .await
        },
        |body| {
            body["tasks"][0]["containers"]
                .as_array()
                .is_some_and(|containers| {
                    containers.iter().any(|reported| {
                        reported["name"].as_str() == Some(container)
                            && !reported["exitCode"].is_null()
                    })
                })
        },
    )
    .await;
    let containers = list(&task["tasks"][0], "containers", case);
    let reported = containers
        .iter()
        .find(|reported| reported["name"].as_str() == Some(container))
        .cloned()
        .unwrap_or(Value::Null);
    present_count(&reported, "exitCode", case).unwrap_or(-1)
}

/// The LISTING a container wrote: the header line's words, and the rows after it, taken from
/// between the markers the program wrote around them.
fn listing(lines: &[String], case: &str) -> (Vec<String>, Vec<String>) {
    let begin = lines
        .iter()
        .position(|line| line == BEGIN)
        .unwrap_or_else(|| panic!("case {case:?}: expected a {BEGIN} line, got {lines:?}"));
    let end = lines
        .iter()
        .position(|line| line == END)
        .unwrap_or_else(|| panic!("case {case:?}: expected an {END} line, got {lines:?}"));
    assert!(
        end > begin + 1,
        "case {case:?}: expected a non-empty process listing between the markers, got {lines:?}"
    );
    let header = lines[begin + 1]
        .split_whitespace()
        .map(str::to_string)
        .collect();
    let rows = lines[begin + 2..end].to_vec();
    (header, rows)
}

/// The process id one row of a listing opens with, and `None` for a line that does not open
/// with one — which no row of a listing whose first field is `pid` may be.
fn row_pid(row: &str) -> Option<i64> {
    row.split_whitespace().next()?.parse().ok()
}

/// The COMMAND one row of a listing names: the row with its first `columns` fields — the
/// numeric ones — taken off, so a row is read by the process it describes rather than by text
/// that also appears inside another process's command line.
fn row_command(row: &str, columns: usize) -> String {
    let mut rest = row.trim_start();
    for _ in 0..columns {
        rest = match rest.split_once(char::is_whitespace) {
            Some((_, after)) => after.trim_start(),
            None => "",
        };
    }
    rest.to_string()
}

/// RULE, first half: a container's own processes are there, and `pidMode` decides whether its
/// SIBLING's are too.
///
/// The rows differ in the one thing the rule turns on — the `pidMode` the task definition states
/// — and each one's observer reads the table only after its sibling has started, which the
/// sibling signals by creating a file on the volume they share.
#[tokio::test]
async fn a_containers_listing_holds_the_processes_its_pid_mode_puts_in_its_namespace() {
    let router = emulator_with_cloudwatch_and_logs();
    let cluster = "pidmodes";
    cluster_with_capacity(&router, cluster, "process namespaces").await;
    create_log_group(&router, "process namespaces").await;

    struct Case {
        name: &'static str,
        pid_mode: Option<&'static str>,
        /// Whether the observer's listing must hold the sibling's own argument vector.
        sees_the_sibling: bool,
    }

    let cases = [
        Case {
            name: "pidMode task shares one namespace across the task's containers",
            pid_mode: Some("task"),
            sees_the_sibling: true,
        },
        Case {
            name: "no pidMode is a private namespace for each container",
            pid_mode: None,
            sees_the_sibling: false,
        },
    ];

    for (index, case) in cases.iter().enumerate() {
        let name = case.name;
        // The sibling's own `$0`, which is a word of its argument vector and so a column of its
        // process: what the observer's listing either holds or does not.
        let marker = format!("sibling-marker-{index}");
        let sleeper_command = format!("touch {UP_FILE}; while :; do sleep 1; done");
        let sleeper = container(
            "sleeper",
            &["sh", "-c", &sleeper_command, &marker],
            false,
            true,
        );
        // The observer waits for the CONDITION that its sibling is up, then reads the table
        // once; the counter only keeps a container whose sibling never starts from running on.
        let observer_command = format!(
            "n=0; while [ ! -f {UP_FILE} ]; do n=$((n+1)); if [ $n -gt 60 ]; then break; fi; \
             sleep 1; done; echo {BEGIN}; ps -o pid,ppid,args; echo {END}"
        );
        let observer = container("observer", &["sh", "-c", &observer_command], true, true);
        let family = format!("pidmode-{index}");
        let definition = register(
            &router,
            &family,
            case.pid_mode,
            vec![sleeper, observer],
            true,
            name,
        )
        .await;
        let task_arn = run_task(&router, cluster, &definition, name).await;
        let stream = stream_of("observer", &task_arn);
        let lines = wrote_a_listing(&router, &stream, name).await;
        let (header, rows) = listing(&lines, name);

        assert_eq!(
            header,
            vec!["PID", "PPID", "COMMAND"],
            "case {name:?}: expected the titles `ps -o pid,ppid,args` writes, got {header:?} \
             in {lines:?}"
        );
        // Every row is a process: a positive id, and no id twice.
        let mut pids: Vec<i64> = Vec::new();
        for row in &rows {
            let pid = row_pid(row).unwrap_or_else(|| {
                panic!("case {name:?}: expected every row to open with a process id, got {row:?}")
            });
            assert!(
                pid > 0,
                "case {name:?}: expected a positive process id, got {pid} in {row:?}"
            );
            assert!(
                !pids.contains(&pid),
                "case {name:?}: expected each process id once, got {pid} twice in {rows:?}"
            );
            pids.push(pid);
        }

        // The container sees ITSELF: the utility reading the table is a process of the
        // namespace while it reads it.
        let reader = rows
            .iter()
            .find(|row| row_command(row, 2) == "ps -o pid,ppid,args")
            .cloned()
            .unwrap_or_else(|| {
                panic!(
                    "case {name:?}: expected the listing to hold the `ps` reading it, got \
                     {rows:?}"
                )
            });
        // And its own program: the shell the container was exec'd with, which is the reader's
        // parent.
        let own_program = format!("sh -c {observer_command}");
        let shell = rows
            .iter()
            .find(|row| row_command(row, 2) == own_program)
            .cloned()
            .unwrap_or_else(|| {
                panic!(
                    "case {name:?}: expected the listing to hold the container's own program, \
                     got {rows:?}"
                )
            });
        let shell_pid = row_pid(&shell).unwrap_or_default();
        let reader_parent: i64 = reader
            .split_whitespace()
            .nth(1)
            .and_then(|parent| parent.parse().ok())
            .unwrap_or_default();
        assert_eq!(
            reader_parent, shell_pid,
            "case {name:?}: expected the `ps` process to report its shell {shell_pid} as its \
             parent, got {reader:?} beside {shell:?}"
        );

        let sees = rows
            .iter()
            .any(|row| row_command(row, 2).contains(marker.as_str()));
        assert_eq!(
            sees, case.sees_the_sibling,
            "case {name:?}: expected the sibling's process to be {} in the observer's listing, \
             got {rows:?}",
            if case.sees_the_sibling {
                "listed"
            } else {
                "absent"
            }
        );
        if !case.sees_the_sibling {
            // A private namespace numbers its own processes from one, and the first of them is
            // the program the container was exec'd with.
            let first = rows
                .iter()
                .find(|row| row_pid(row) == Some(1))
                .cloned()
                .unwrap_or_else(|| {
                    panic!("case {name:?}: expected a process 1 in a private namespace, got {rows:?}")
                });
            assert_eq!(
                row_command(&first, 2),
                own_program,
                "case {name:?}: expected process 1 to be the container's own program, got \
                 {first:?}"
            );
        }

        let status = exit_code(&router, cluster, &task_arn, "observer", name).await;
        assert_eq!(
            status, 0,
            "case {name:?}: expected the observer's program to end successfully, got {status} \
             with {lines:?}"
        );
    }
}

/// RULE, second half: one listing is written in the FORMAT the invocation names.
///
/// The rows differ along the format: which fields, written as one list or as repeated options,
/// with and without the selection that asks for every process, and with the list glued to the
/// option.
#[tokio::test]
async fn a_listing_is_written_in_the_format_the_invocation_names() {
    let router = emulator_with_cloudwatch_and_logs();
    let cluster = "pslistings";
    cluster_with_capacity(&router, cluster, "listing formats").await;
    create_log_group(&router, "listing formats").await;

    struct Case {
        name: &'static str,
        /// The arguments the program gives `ps`, as it writes them.
        form: &'static str,
        /// The titles the listing must carry, in order.
        titles: &'static [&'static str],
        /// The commands rows of the listing must name, each read as the whole of one row's
        /// command columns — so a command that also appears INSIDE the shell's own command line
        /// is not mistaken for a process of its own.
        names: &'static [&'static str],
        /// How many of the leading columns are process ids, each of which must be an integer.
        numeric_columns: usize,
    }

    let cases = [
        Case {
            name: "one field list",
            form: "-o pid,args",
            titles: &["PID", "COMMAND"],
            names: &["ps -o pid,args"],
            numeric_columns: 1,
        },
        Case {
            name: "the process ids alone",
            form: "-o pid",
            titles: &["PID"],
            names: &[],
            numeric_columns: 1,
        },
        Case {
            name: "the selection that asks for every process, glued to the format",
            form: "-eo pid,args",
            titles: &["PID", "COMMAND"],
            names: &["ps -eo pid,args"],
            numeric_columns: 1,
        },
        Case {
            name: "repeated format options",
            form: "-o pid -o ppid -o args",
            titles: &["PID", "PPID", "COMMAND"],
            names: &["ps -o pid -o ppid -o args"],
            numeric_columns: 2,
        },
        Case {
            name: "the program names the kernel holds",
            form: "-o comm",
            titles: &["COMMAND"],
            names: &["ps", "sh"],
            numeric_columns: 0,
        },
        Case {
            // `cmd` is one of the names the command line is asked for by, beside `args` and
            // `command`.
            name: "the command line under another of its names, beside the parent's id",
            form: "-o ppid,cmd",
            titles: &["PPID", "COMMAND"],
            names: &["ps -o ppid,cmd"],
            numeric_columns: 1,
        },
    ];

    for (index, case) in cases.iter().enumerate() {
        let name = case.name;
        let command = format!("echo {BEGIN}; ps {}; echo {END}", case.form);
        let family = format!("listing-{index}");
        let definition = register(
            &router,
            &family,
            None,
            vec![container("reader", &["sh", "-c", &command], true, false)],
            false,
            name,
        )
        .await;
        let task_arn = run_task(&router, cluster, &definition, name).await;
        let stream = stream_of("reader", &task_arn);
        let lines = wrote_a_listing(&router, &stream, name).await;
        let (header, rows) = listing(&lines, name);

        assert_eq!(
            header,
            case.titles
                .iter()
                .map(|title| title.to_string())
                .collect::<Vec<String>>(),
            "case {name:?}: expected the titles of `ps {}`, got {header:?} in {lines:?}",
            case.form
        );
        for row in &rows {
            let columns: Vec<&str> = row.split_whitespace().collect();
            assert!(
                columns.len() >= case.numeric_columns,
                "case {name:?}: expected every row to carry its columns, got {row:?}"
            );
            for column in 0..case.numeric_columns {
                let value = columns.get(column).copied().unwrap_or_default();
                let parsed: Result<i64, _> = value.parse();
                // A process id, or — for a parent outside this namespace — the no-process id
                // `/proc` reports for one. That the process's OWN id is positive and unique is
                // asserted where the namespace's processes are read.
                assert!(
                    parsed.is_ok_and(|pid| pid >= 0),
                    "case {name:?}: expected column {column} of {row:?} to be a process id, \
                     got {value:?}"
                );
            }
        }
        let commands: Vec<String> = rows
            .iter()
            .map(|row| row_command(row, case.numeric_columns))
            .collect();
        for named in case.names {
            assert!(
                commands.iter().any(|command| command == named),
                "case {name:?}: expected a row naming {named:?}, got {commands:?}"
            );
        }
        // A container always has at least its own program and the utility reading the table.
        assert!(
            rows.len() >= 2,
            "case {name:?}: expected the container's own program and the `ps` reading the \
             table, got {rows:?}"
        );
        let status = exit_code(&router, cluster, &task_arn, "reader", name).await;
        assert_eq!(
            status, 0,
            "case {name:?}: expected the program to end successfully, got {status} with \
             {lines:?}"
        );
    }
}

/// RULE, third half: `pidMode` `host` shares ONE namespace across the host-mode tasks of one
/// container instance, and a definition stating no `pidMode` shares none.
///
/// Both rows place two tasks on the SAME container instance, and the observer's task is placed
/// only once the other task's container has WRITTEN a line — so its program, and therefore its
/// process, was running when the table was read.
#[tokio::test]
async fn host_pid_mode_shares_one_namespace_across_a_container_instances_tasks() {
    let router = emulator_with_cloudwatch_and_logs();
    let cluster = "hostpidmode";
    create_cluster(&router, cluster, "host process namespace").await;
    let instance_arn = register_instance(
        &router,
        cluster,
        "i-0ba5e0ba5e0ba5e00",
        "host process namespace",
    )
    .await;
    create_log_group(&router, "host process namespace").await;

    struct Case {
        name: &'static str,
        pid_mode: Option<&'static str>,
        /// Whether the observer's listing must hold the other TASK's process.
        sees_the_other_task: bool,
    }

    let cases = [
        Case {
            name: "pidMode host shares the instance's namespace",
            pid_mode: Some("host"),
            sees_the_other_task: true,
        },
        Case {
            name: "no pidMode keeps each container to its own namespace",
            pid_mode: None,
            sees_the_other_task: false,
        },
    ];

    for (index, case) in cases.iter().enumerate() {
        let name = case.name;
        let marker = format!("host-marker-{index}");
        let resident_command = "echo UP; while :; do sleep 1; done".to_string();
        let resident = register(
            &router,
            &format!("resident-{index}"),
            case.pid_mode,
            vec![container(
                "resident",
                &["sh", "-c", &resident_command, &marker],
                true,
                false,
            )],
            false,
            name,
        )
        .await;
        let resident_task = start_task(&router, cluster, &resident, &instance_arn, name).await;
        // Its program has run far enough to write a line, so its process is in the instance's
        // namespace before the observer is placed at all.
        let resident_stream = stream_of("resident", &resident_task);
        poll_until(
            name,
            "the resident container's first line",
            || async { json!(delivered(&router, &resident_stream).await) },
            |lines| {
                lines
                    .as_array()
                    .is_some_and(|lines| lines.iter().any(|line| line.as_str() == Some("UP")))
            },
        )
        .await;

        let observer_command = format!("echo {BEGIN}; ps -o pid,args; echo {END}");
        let observer = register(
            &router,
            &format!("hostobserver-{index}"),
            case.pid_mode,
            vec![container(
                "observer",
                &["sh", "-c", &observer_command],
                true,
                false,
            )],
            false,
            name,
        )
        .await;
        let observer_task = start_task(&router, cluster, &observer, &instance_arn, name).await;
        let stream = stream_of("observer", &observer_task);
        let lines = wrote_a_listing(&router, &stream, name).await;
        let (_, rows) = listing(&lines, name);

        let commands: Vec<String> = rows.iter().map(|row| row_command(row, 1)).collect();
        assert!(
            commands.iter().any(|command| command == "ps -o pid,args"),
            "case {name:?}: expected the container to see the `ps` reading its own table, got \
             {commands:?}"
        );
        let sees = commands
            .iter()
            .any(|command| command.contains(marker.as_str()));
        assert_eq!(
            sees, case.sees_the_other_task,
            "case {name:?}: expected the other task's process to be {} in this container's \
             listing, got {commands:?}",
            if case.sees_the_other_task {
                "listed"
            } else {
                "absent"
            }
        );

        let status = exit_code(&router, cluster, &observer_task, "observer", name).await;
        assert_eq!(
            status, 0,
            "case {name:?}: expected the observer's program to end successfully, got {status} \
             with {lines:?}"
        );
    }
}
