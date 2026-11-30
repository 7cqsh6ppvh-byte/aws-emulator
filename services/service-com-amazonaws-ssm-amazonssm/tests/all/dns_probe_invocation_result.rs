// SPDX-License-Identifier: CC0-1.0

//! What a READ of an in-guest DNS probe's invocation reports — the result of the program the
//! request shipped, driven end to end with Systems Manager, Amazon EC2, IAM, Route 53 and
//! Route 53 Resolver on one engine.
//!
//! RULE under test: A RUN COMMAND INVOCATION'S TERMINAL STATUS, RESPONSE CODE AND TWO STREAMS
//! ARE THE ONES THE PROGRAM THE REQUEST SHIPPED PRODUCED IN THE NODE'S GUEST — so a probe that
//! runs to its end and exits zero is reported `Success`/`Success` with `ResponseCode` 0, the
//! line it printed as `StandardOutputContent` verbatim and nothing on `StandardErrorContent`;
//! a probe that ends on a status of its own is reported with THAT status and its own output;
//! and the shell's could-not-run status belongs to one case only, a command naming a program
//! the guest does not have, which carries the shell's diagnostic naming it. Beside the run, the
//! read projects the members it carries OF THE COMMAND whether or not the send configured them:
//! the document's own plugin as `PluginName`, the comment as the empty string and the CloudWatch
//! output configuration with its members at their defaults.
//!
//! Every case goes through the front door: the VPC, its subnet and the launch over EC2's
//! `ec2Query` wire, the role and instance profile over IAM's `awsQuery` wire, the private
//! hosted zone and its records over Route 53's `restXml` wire, the DNS Firewall rule group and
//! its association over Route 53 Resolver's `awsJson1_1` wire, and the probe itself as a script
//! `AmazonSSM.SendCommand` delivers, read back with `AmazonSSM.GetCommandInvocation`. The
//! estate, the send and the read are the shared ones the sibling guest suites drive
//! (`tests/all/guest_program_name_resolution.rs`, `tests/all/run_command_in_the_guest.rs`).
//!
//! The rows span what the rule generalises over: the FORM the probe is shipped in (an inline
//! interpreter program on standard input, one on the command line, a resolver client of the
//! guest's own), which authority answers the name it asks about (a private hosted zone of the
//! VPC, the VPC's DNS Firewall, a public name a DNS standard fixes), and the status the shipped
//! program ends on (zero, one it chose itself, and the could-not-run status of a command whose
//! program the guest does not have).

use serde_json::{json, Value};

use super::guest_program_name_resolution::{
    estate, ABSENT_NAME, DOCUMENTATION_ADDRESS, LINK_LOCAL_RESOLVER, OVERRIDDEN_NAME,
    OVERRIDE_TARGET, RECORD_ADDRESS, ZONE,
};
use super::run_command_in_the_guest::{finish_due, finished, send};

/// The step the published `AWS-RunShellScript` document declares, which is the plugin a read
/// reports and the name `GetCommandInvocation` accepts back on input
/// (`GetCommandInvocationRequest$PluginName`).
const PLUGIN: &str = "aws:runShellScript";

/// The status a shell answers for a utility it could not find (POSIX), which is what a guest
/// with no such program answers — and nothing else here does.
const COULD_NOT_RUN: i64 = 127;

/// The status the probe below ends itself on when the name it asked about resolved nothing,
/// which is the program's own choice and so the invocation's.
const PROBE_GAVE_UP: i64 = 3;

/// What a row expects of a stream: a program's own output is exact, while a resolver client's
/// is its own several lines, of which the row names what must be in them.
enum Expect {
    /// Exactly this text.
    Exactly(String),
    /// Text carrying each of these.
    Carrying(Vec<String>),
}

impl Expect {
    /// Check `written` against this expectation, naming the case and what was written.
    fn assert(&self, case: &str, stream: &str, written: &str) {
        match self {
            Expect::Exactly(expected) => assert_eq!(
                written, expected,
                "case {case:?}: expected {expected:?} on {stream}, got {written:?}"
            ),
            Expect::Carrying(markers) => {
                for marker in markers {
                    assert!(
                        written.contains(marker.as_str()),
                        "case {case:?}: expected {stream} to carry {marker:?}, got {written:?}"
                    );
                }
            }
        }
    }
}

/// One row: the probe sent, and the result the read reports for it.
struct ProbeCase {
    case: &'static str,
    commands: Vec<String>,
    status: &'static str,
    response_code: i64,
    output: Expect,
    errors: Expect,
}

/// The probe idiom: an inline interpreter program on standard input that asks for the whole
/// answer to `name` and prints one line for the client to parse, ending itself on
/// [`PROBE_GAVE_UP`] when the name resolved nothing.
fn probe_on_standard_input(name: &str) -> Vec<String> {
    vec![
        "python3 - <<'PROBE'".to_string(),
        "import socket, sys".to_string(),
        "try:".to_string(),
        format!("    cname, aliases, addresses = socket.gethostbyname_ex({name:?})"),
        "    print('cname', cname, 'aliases', aliases, 'addresses', addresses)".to_string(),
        "except OSError:".to_string(),
        "    print('unresolved')".to_string(),
        format!("    sys.exit({PROBE_GAVE_UP})"),
        "PROBE".to_string(),
    ]
}

/// The same question shipped on the interpreter's own command line, which is the other form a
/// script writes a one-line probe in.
fn probe_on_the_command_line(name: &str) -> Vec<String> {
    vec![format!(
        "python3 -c 'import socket; print(\"address\", \
         socket.gethostbyname({name:?}))'"
    )]
}

/// RULE: the status, the response code and the two streams a read reports are the ones the
/// shipped probe produced in the guest.
#[tokio::test]
async fn a_probe_invocation_reports_the_run_the_shipped_program_made() {
    let case = "the probe result table";
    let estate = estate(case).await;
    let rows = vec![
        // A name a private hosted zone of the node's VPC holds: the program runs, prints its
        // one line and exits zero, so the invocation succeeded.
        ProbeCase {
            case: "a probe of a name the VPC's own zone holds",
            commands: probe_on_standard_input(&format!("app.{ZONE}")),
            status: "Success",
            response_code: 0,
            output: Expect::Exactly(format!(
                "cname app.{ZONE} aliases [] addresses ['{RECORD_ADDRESS}']\n"
            )),
            errors: Expect::Exactly(String::new()),
        },
        // A name the VPC's DNS Firewall substitutes a record for: the chain the program
        // reports is the firewall's, and the run is still a successful one.
        ProbeCase {
            case: "a probe of a name the VPC's DNS Firewall answers with a record of its own",
            commands: probe_on_standard_input(OVERRIDDEN_NAME),
            status: "Success",
            response_code: 0,
            output: Expect::Exactly(format!(
                "cname {OVERRIDE_TARGET} aliases ['{OVERRIDDEN_NAME}'] \
                 addresses ['{DOCUMENTATION_ADDRESS}']\n"
            )),
            errors: Expect::Exactly(String::new()),
        },
        // The same probe in the other form, asking about a public name a DNS standard fixes
        // the address of: the form the program arrives in is no part of its result.
        ProbeCase {
            case: "a probe shipped on the interpreter's command line",
            commands: probe_on_the_command_line(OVERRIDE_TARGET),
            status: "Success",
            response_code: 0,
            output: Expect::Exactly(format!("address {DOCUMENTATION_ADDRESS}\n")),
            errors: Expect::Exactly(String::new()),
        },
        // A probe run with a resolver client of the guest's own rather than an interpreter:
        // the client writes its own several lines, and the query it was answered exits zero.
        ProbeCase {
            case: "a probe run with the guest's own resolver client",
            commands: vec![format!(
                "dig +short @{LINK_LOCAL_RESOLVER} app.{ZONE} A"
            )],
            status: "Success",
            response_code: 0,
            output: Expect::Carrying(vec![RECORD_ADDRESS.to_string()]),
            errors: Expect::Exactly(String::new()),
        },
        ProbeCase {
            case: "a probe run with the guest's own lookup client",
            commands: vec![format!("nslookup app.{ZONE} {LINK_LOCAL_RESOLVER}")],
            status: "Success",
            response_code: 0,
            output: Expect::Carrying(vec![RECORD_ADDRESS.to_string()]),
            errors: Expect::Exactly(String::new()),
        },
        // A name the firewall answers as one that does not exist: the program handled that
        // itself and ended on a status of its own, which is the one the invocation reports.
        ProbeCase {
            case: "a probe that ends itself when the name resolved nothing",
            commands: probe_on_standard_input(ABSENT_NAME),
            status: "Failed",
            response_code: PROBE_GAVE_UP,
            output: Expect::Exactly("unresolved\n".to_string()),
            errors: Expect::Exactly(String::new()),
        },
        // The ONE case the could-not-run status belongs to: a command naming a program the
        // guest does not have, where nothing ran and the shell says which command it was.
        ProbeCase {
            case: "a command naming a probe program the guest does not have",
            commands: vec![format!("/usr/bin/dns-probe --name app.{ZONE}")],
            status: "Failed",
            response_code: COULD_NOT_RUN,
            output: Expect::Exactly(String::new()),
            errors: Expect::Exactly(
                "sh: /usr/bin/dns-probe: command not found\n".to_string(),
            ),
        },
    ];

    for row in &rows {
        let answered = read_back(&estate.emulator, row.case, &estate.instance, &row.commands).await;
        assert_eq!(
            answered["Status"].as_str(),
            Some(row.status),
            "case {:?}: expected status {:?}, got {answered}",
            row.case,
            row.status
        );
        assert_eq!(
            answered["StatusDetails"].as_str(),
            Some(row.status),
            "case {:?}: the detailed status is the same word, got {answered}",
            row.case
        );
        assert_eq!(
            answered["ResponseCode"].as_i64(),
            Some(row.response_code),
            "case {:?}: expected the status the shipped program ended on, got {answered}",
            row.case
        );
        row.output.assert(
            row.case,
            "standard output",
            answered["StandardOutputContent"].as_str().unwrap_or_default(),
        );
        row.errors.assert(
            row.case,
            "standard error",
            answered["StandardErrorContent"].as_str().unwrap_or_default(),
        );
        assert_command_projection(row.case, &answered);
    }
}

/// RULE: a read reports, and does not change, what the invocation holds — so a client polling
/// for a probe's result is answered the same run however often it asks.
#[tokio::test]
async fn polling_a_finished_probe_reports_the_same_run_every_time() {
    let case = "the repeated poll";
    let estate = estate(case).await;
    let commands = probe_on_standard_input(OVERRIDDEN_NAME);
    let first = read_back(&estate.emulator, case, &estate.instance, &commands).await;
    assert_eq!(
        first["Status"].as_str(),
        Some("Success"),
        "case {case:?}: the probe ran to its end, so the invocation succeeded, got {first}"
    );
    let command_id = first["CommandId"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: the read reports the command id: {first}"))
        .to_string();
    // The members a client watching an invocation reads; none of them may move because the
    // invocation was read again.
    let watched = [
        "Status",
        "StatusDetails",
        "ResponseCode",
        "StandardOutputContent",
        "StandardErrorContent",
        "PluginName",
        "ExecutionStartDateTime",
        "ExecutionEndDateTime",
        "ExecutionElapsedTime",
    ];
    for poll in 1..=3 {
        let (status, again) = estate
            .emulator
            .ssm(
                super::ec2_instance_managed_nodes::REGION,
                "GetCommandInvocation",
                &json!({"CommandId": command_id, "InstanceId": estate.instance}),
            )
            .await;
        assert_eq!(
            status, 200,
            "case {case:?}: poll {poll} must be served, got {status}: {again}"
        );
        for member in watched {
            assert_eq!(
                again[member], first[member],
                "case {case:?}: poll {poll} must report the same {member}, got {again}"
            );
        }
        assert_command_projection(case, &again);
    }
}

/// Send `commands` to the node, make the clock-owed finish due rather than waiting out the span
/// it is owed after, and answer what the read reports for the finished invocation.
async fn read_back(
    emulator: &super::ec2_instance_managed_nodes::Emulator,
    case: &str,
    instance: &str,
    commands: &[String],
) -> Value {
    let lines: Vec<&str> = commands.iter().map(String::as_str).collect();
    let command_id = send(emulator, case, instance, &lines).await;
    finish_due(emulator, &command_id);
    finished(emulator, case, &command_id, instance).await
}

/// The members a read projects OF THE COMMAND, for a send that configured none of them: the
/// document's own plugin, the comment as the empty string, and the CloudWatch output
/// configuration with its members at their defaults.
fn assert_command_projection(case: &str, answered: &Value) {
    assert_eq!(
        answered["PluginName"].as_str(),
        Some(PLUGIN),
        "case {case:?}: expected the plugin the document invokes, got {answered}"
    );
    assert_eq!(
        answered["Comment"].as_str(),
        Some(""),
        "case {case:?}: a send that carried no comment reports the empty string, got {answered}"
    );
    assert_eq!(
        answered["CloudWatchOutputConfig"],
        json!({"CloudWatchLogGroupName": "", "CloudWatchOutputEnabled": false}),
        "case {case:?}: a send that asked for no CloudWatch output reports that structure at \
         its defaults, got {answered}"
    );
}
