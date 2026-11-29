// SPDX-License-Identifier: CC0-1.0

//! The USERLAND a Run Command script runs against inside a managed node's guest, driven end to
//! end with Systems Manager, Amazon EC2 and IAM on one engine.
//!
//! RULE under test: A SCRIPT AN INVOCATION DELIVERS TO A NODE IS PERFORMED AGAINST THE
//! MACHINE'S OWN USERLAND — the standard utilities of its image and the programs its platform
//! ships — and each of them answers out of that machine's own state in the form the utility or
//! the service it stands for is specified to answer: the temporary file utility makes an entry
//! nothing else holds and writes its path, the init system reports the state its own boot
//! reached, the socket utility reports the sockets the machine is listening on, the text and
//! arithmetic utilities compute over what the commands before them wrote, and the node's
//! metadata service answers each request with its own HTTP status.
//!
//! Every case goes through the front door: `AmazonSSM.SendCommand` and
//! `AmazonSSM.GetCommandInvocation` over `awsJson1_1`, with the instance launched over EC2's
//! `ec2Query` wire and its role, policy and instance profile created over IAM's `awsQuery`
//! wire. The node is never seeded: it is the managed node the launched instance became
//! (`ec2_instance_managed_nodes`).
//!
//! The rows span what the rule generalises over: which utility is invoked, which option form it
//! is invoked in, whether it reads the machine's storage or its services, how many values the
//! computation runs over, and which requests the metadata service serves and refuses.

use serde_json::{json, Value};

use super::ec2_instance_managed_nodes::{
    launched_long_enough_ago, Emulator, Grant, AL2023_NAME_PATTERN, REGION, SSM_CORE_POLICY_ARN,
};
use super::run_command_in_the_guest::{finish_due, finished, send};

/// The instance type every case launches, so the rows differ in what the rule is about rather
/// than in the hardware.
const INSTANCE_TYPE: &str = "t3.micro";

/// The port the SSH daemon of a Linux image listens on, which the machine reports whatever any
/// security group admits.
const SSH_PORT: &str = "22";

/// The address a daemon of these machines listens on: every interface of the machine.
const EVERY_ADDRESS: &str = "0.0.0.0";

/// The address a node's metadata service is published at.
const METADATA_ADDRESS: &str = "169.254.169.254";

/// The longest lifetime a token request may state: "the maximum is 21,600 seconds (6 hours)".
const LONGEST_TOKEN_LIFETIME: i64 = 21_600;

/// Launch an instance that becomes a managed node and answer its id.
async fn node(emulator: &Emulator, case: &str, role: &str) -> String {
    let image = emulator.image(case, AL2023_NAME_PATTERN).await;
    let profile = emulator
        .profile(case, role, &Grant::Attached(SSM_CORE_POLICY_ARN))
        .await;
    let instance = emulator.launch(case, &image, Some(&profile)).await;
    registered(emulator, case, &instance).await;
    instance
}

/// Make the instance's registration due and assert it became a managed node.
async fn registered(emulator: &Emulator, case: &str, instance: &str) {
    emulator.launched_ago(instance, launched_long_enough_ago());
    let reported = emulator.nodes(case, REGION).await;
    assert!(
        reported.contains_key(instance),
        "case {case:?}: the launched instance must become a managed node first, got {:?}",
        reported.keys().collect::<Vec<_>>()
    );
}

/// Run `script` in the node's guest and answer the whole invocation.
async fn ran(emulator: &Emulator, case: &str, instance: &str, script: &[&str]) -> Value {
    let command_id = send(emulator, case, instance, script).await;
    finish_due(emulator, &command_id);
    finished(emulator, case, &command_id, instance).await
}

/// What `script` wrote to standard output, with the invocation asserted to have succeeded and
/// written nothing to standard error — which is what a script naming only programs the guest
/// has comes to.
async fn output(emulator: &Emulator, case: &str, instance: &str, script: &[&str]) -> String {
    let answered = ran(emulator, case, instance, script).await;
    assert_eq!(
        answered["Status"].as_str(),
        Some("Success"),
        "case {case:?}: expected the script to run to its end, got {answered}"
    );
    assert_eq!(
        answered["StandardErrorContent"].as_str(),
        Some(""),
        "case {case:?}: a script naming only programs the guest has writes no diagnostic, got \
         {answered}"
    );
    answered["StandardOutputContent"]
        .as_str()
        .unwrap_or_default()
        .to_string()
}

/// Launch a managed node whose metadata options state `tokens` for the session token a read has
/// to present (`MetadataOptions.HttpTokens`), and answer its id.
async fn metadata_node(
    emulator: &Emulator,
    case: &str,
    image: &str,
    profile: &str,
    tokens: &str,
) -> String {
    let instance = Emulator::answered(
        &emulator
            .ec2(
                case,
                "RunInstances",
                &[
                    ("ImageId", image),
                    ("InstanceType", INSTANCE_TYPE),
                    ("MinCount", "1"),
                    ("MaxCount", "1"),
                    ("IamInstanceProfile.Name", profile),
                    ("MetadataOptions.HttpTokens", tokens),
                ],
            )
            .await,
        "instanceId",
    )
    .unwrap_or_else(|| panic!("case {case:?}: RunInstances must mint an instance"));
    registered(emulator, case, &instance).await;
    instance
}

/// RULE: the guest's temporary-file utility makes an entry nothing else holds and writes its
/// path, so the commands after it read and write the file it named.
#[tokio::test]
async fn the_temporary_file_utility_names_an_entry_the_script_can_use() {
    let case = "the temporary file table";
    let emulator = Emulator::new();
    let instance = node(&emulator, case, "temporary-role").await;

    // (case, the script, what it writes)
    let rows: [(&str, &[&str], &str); 5] = [
        (
            "a file made, written, read back and removed",
            &[
                "f=$(mktemp)",
                "echo held > \"$f\"",
                "cat \"$f\"",
                "test -f \"$f\" && echo there",
                "rm -f \"$f\"",
                "test -f \"$f\" || echo gone",
            ],
            "held\nthere\ngone\n",
        ),
        (
            // "If TEMPLATE is not specified, use tmp.XXXXXXXXXX, and --tmpdir is implied."
            "the path it names lies in the temporary directory",
            &[
                "f=$(mktemp)",
                "echo \"$f\" | grep -q '^/tmp/tmp\\.' && echo under-tmp",
            ],
            "under-tmp\n",
        ),
        (
            "a template the invocation names",
            &[
                "f=$(mktemp /tmp/probe.XXXXXX)",
                "echo \"$f\" | grep -qE '^/tmp/probe\\.[A-Za-z0-9]{6}$' && echo templated",
            ],
            "templated\n",
        ),
        (
            // "-d, --directory: create a directory, not a file."
            "a directory rather than a file",
            &[
                "d=$(mktemp -d)",
                "test -d \"$d\" && echo directory",
                "echo inside > \"$d/file\"",
                "cat \"$d/file\"",
            ],
            "directory\ninside\n",
        ),
        (
            // "-u, --dry-run: do not create anything; merely print a name."
            "a name nothing was made under",
            &["f=$(mktemp -u)", "test -e \"$f\" || echo absent"],
            "absent\n",
        ),
    ];
    for (row, script, expected) in rows {
        let written = output(&emulator, row, &instance, script).await;
        assert_eq!(
            written, expected,
            "case {row:?}: expected {expected:?}, got {written:?}"
        );
    }

    // Two invocations name two entries: the name is drawn per invocation, so a script that
    // collects its own output never writes the path another one is using.
    let first = output(&emulator, case, &instance, &["mktemp"]).await;
    let second = output(&emulator, case, &instance, &["mktemp"]).await;
    assert_ne!(
        first, second,
        "case {case:?}: expected two invocations to name two entries, both named {first:?}"
    );

    // A template carrying too few placeholders is the utility's own failure, reported in its
    // own wording: "TEMPLATE must contain at least 3 consecutive 'X's in last component".
    let answered = ran(&emulator, case, &instance, &["mktemp /tmp/short"]).await;
    assert_eq!(
        answered["Status"].as_str(),
        Some("Failed"),
        "case {case:?}: a template the utility refuses is a failed invocation, got {answered}"
    );
    assert_eq!(
        answered["StandardErrorContent"].as_str(),
        Some("mktemp: too few X's in template '/tmp/short'\n"),
        "case {case:?}: expected the utility's own diagnostic, got {answered}"
    );
}

/// RULE: the guest's init system reports the state the initialisation of its OWN boot reached,
/// and the output of that boot's program is on the machine's storage where the init system
/// captures it.
#[tokio::test]
async fn the_init_system_reports_its_own_boot() {
    let case = "the initialisation table";
    let emulator = Emulator::new();
    let image = emulator.image(case, AL2023_NAME_PATTERN).await;
    let profile = emulator
        .profile(case, "cloud-init-role", &Grant::Attached(SSM_CORE_POLICY_ARN))
        .await;
    // A boot program that COMPUTES something and writes it, so what the read-back reads is what
    // the machine's own program produced rather than a line this test wrote.
    let instance = emulator
        .launch_with_user_data(
            case,
            &image,
            Some(&profile),
            Some(
                "#!/bin/bash\n\
                 total=0\n\
                 for i in $(seq 1 100); do total=$((total + i)); done\n\
                 echo \"BOOT-TOTAL $total\"\n",
            ),
        )
        .await;
    registered(&emulator, case, &instance).await;

    // (case, the script, what it writes)
    let rows: [(&str, &[&str], &str); 3] = [
        (
            // "cloud-init status … report whether cloud-init is running, done, disabled or
            // errored", which for a boot that has been materialised is the finished state.
            "the state the boot reached",
            &["cloud-init status"],
            "status: done\n",
        ),
        (
            "the state a script waits for",
            &["cloud-init status --wait"],
            "status: done\n",
        ),
        (
            // The output of the boot's own program, read back off the machine's storage.
            "what the boot's own program wrote",
            &["cat /var/log/cloud-init-output.log"],
            "BOOT-TOTAL 5050\n",
        ),
    ];
    for (row, script, expected) in rows {
        let written = output(&emulator, row, &instance, script).await;
        assert_eq!(
            written, expected,
            "case {row:?}: expected {expected:?}, got {written:?}"
        );
    }

    // The long form carries the members of the report beside the state, the data source among
    // them: the local metadata service of an EC2 instance.
    let written = output(&emulator, case, &instance, &["cloud-init status --long"]).await;
    for carried in ["status: done", "detail: DataSourceEc2Local", "last_update: "] {
        assert!(
            written.contains(carried),
            "case {case:?}: expected {carried:?} among the report, got {written:?}"
        );
    }
}

/// RULE: the guest reports the sockets it is LISTENING on — the daemon of its image among them,
/// whatever any security group admits — and stops reporting one whose unit a program stopped.
#[tokio::test]
async fn the_guest_reports_the_sockets_it_is_listening_on() {
    let case = "the socket table";
    let emulator = Emulator::new();
    let instance = node(&emulator, case, "socket-role").await;

    // (case, the script, the text the report carries)
    let rows: [(&str, &[&str], &str); 4] = [
        (
            "the listening TCP sockets",
            &["ss -ltn"],
            &format!("{EVERY_ADDRESS}:{SSH_PORT}"),
        ),
        (
            // "-p, --processes: show process using socket."
            "the process listening on one",
            &["ss -ltnp"],
            "\"sshd\"",
        ),
        (
            "the filter a probe narrows the report with",
            &["ss -H -ltn '( sport = :22 )'"],
            &format!("{EVERY_ADDRESS}:{SSH_PORT}"),
        ),
        (
            "the state the init system reports for that daemon's unit",
            &["systemctl is-active sshd"],
            "active",
        ),
    ];
    for (row, script, carried) in rows {
        let written = output(&emulator, row, &instance, script).await;
        assert!(
            written.contains(carried),
            "case {row:?}: expected {carried:?} in the report, got {written:?}"
        );
    }

    // A unit a program of the guest STOPPED is listening on nothing, and the machine reports
    // neither its socket nor its unit as active any more.
    let written = output(
        &emulator,
        case,
        &instance,
        &["systemctl stop sshd", "ss -H -ltn", "systemctl is-active sshd || true"],
    )
    .await;
    assert!(
        !written.contains(&format!("{EVERY_ADDRESS}:{SSH_PORT}")),
        "case {case:?}: expected no socket for the stopped daemon, got {written:?}"
    );
    assert!(
        written.contains("inactive"),
        "case {case:?}: expected the unit reported inactive, got {written:?}"
    );
}

/// RULE: the text and arithmetic utilities of the guest compute over what the commands before
/// them wrote, so a script that builds a computation out of a column of values reads back the
/// value that computation comes to.
#[tokio::test]
async fn the_guests_utilities_compute_over_what_the_script_wrote() {
    let case = "the computation table";
    let emulator = Emulator::new();
    let instance = node(&emulator, case, "computation-role").await;

    // (case, the script, what it writes). Every row computes the SAME value a different way,
    // which is what makes the rows about the utilities rather than about the number.
    let rows: [(&str, &[&str], &str); 6] = [
        (
            // The column of values merged into one expression and evaluated.
            "a sum merged by paste and evaluated by bc",
            &["seq 1 100 | paste -sd+ | bc"],
            "5050\n",
        ),
        (
            "the same sum accumulated by the shell's own arithmetic",
            &[
                "total=0",
                "for i in $(seq 1 100); do total=$((total + i)); done",
                "echo $total",
            ],
            "5050\n",
        ),
        (
            "the same sum accumulated through the expression utility",
            &[
                "total=0",
                "for i in $(seq 1 100); do total=$(expr $total + $i); done",
                "echo $total",
            ],
            "5050\n",
        ),
        (
            // The expression a program BUILDS out of the column, evaluated in one expansion.
            "an expression built out of the column",
            &["echo $(( $(seq 1 100 | tr '\\n' '+')0 ))"],
            "5050\n",
        ),
        (
            "a shorter column, merged with the delimiter the invocation names",
            &["seq 1 4 | paste -sd,"],
            "1,2,3,4\n",
        ),
        (
            "a loop that leaves early counts only what it ran over",
            &[
                "total=0",
                "for i in $(seq 1 100); do total=$((total + i)); if [ $i -ge 10 ]; then break; \
                 fi; done",
                "echo $total",
            ],
            "55\n",
        ),
    ];
    for (row, script, expected) in rows {
        let written = output(&emulator, row, &instance, script).await;
        assert_eq!(
            written, expected,
            "case {row:?}: expected {expected:?}, got {written:?}"
        );
    }
}

/// RULE: the node's metadata service answers each request a program inside the guest makes with
/// its OWN HTTP status, which the client writes where the invocation asked for it — so the
/// enforcement boundary of that service is what a script reads back.
#[tokio::test]
async fn the_metadata_service_answers_each_request_with_its_own_status() {
    let case = "the metadata status table";
    let emulator = Emulator::new();
    let image = emulator.image(case, AL2023_NAME_PATTERN).await;
    let profile = emulator
        .profile(case, "metadata-role", &Grant::Attached(SSM_CORE_POLICY_ARN))
        .await;
    // A node whose metadata options let an unauthenticated read be served: "if the state is
    // optional, you can choose to retrieve instance metadata with or without a session token".
    let instance = metadata_node(&emulator, case, &image, &profile, "optional").await;

    // (case, the request, the status the service answers)
    let rows: [(&str, String, &str); 5] = [
        (
            "a category the node publishes",
            format!(
                "curl -s -o /dev/null -w '%{{http_code}}' \
                 http://{METADATA_ADDRESS}/latest/meta-data/instance-id"
            ),
            "200",
        ),
        (
            "a path it publishes nothing at",
            format!(
                "curl -s -o /dev/null -w '%{{http_code}}' \
                 http://{METADATA_ADDRESS}/latest/meta-data/nothing-here"
            ),
            "404",
        ),
        (
            // "The maximum is 21,600 seconds (6 hours)."
            "a token request stating the longest lifetime",
            format!(
                "curl -s -X PUT -H 'X-aws-ec2-metadata-token-ttl-seconds: \
                 {LONGEST_TOKEN_LIFETIME}' -o /dev/null -w '%{{http_code}}' \
                 http://{METADATA_ADDRESS}/latest/api/token"
            ),
            "200",
        ),
        (
            "one stating a lifetime past it",
            format!(
                "curl -s -X PUT -H 'X-aws-ec2-metadata-token-ttl-seconds: {}' -o /dev/null \
                 -w '%{{http_code}}' http://{METADATA_ADDRESS}/latest/api/token",
                LONGEST_TOKEN_LIFETIME + 1
            ),
            "400",
        ),
        (
            // The token path takes the PUT that asks for a token and nothing else.
            "a GET of the token path",
            format!(
                "curl -s -o /dev/null -w '%{{http_code}}' \
                 http://{METADATA_ADDRESS}/latest/api/token"
            ),
            "405",
        ),
    ];
    for (row, request, expected) in &rows {
        let written = output(&emulator, row, &instance, &[request.as_str()]).await;
        // The session keeps a program's output line by line, so the status the client wrote is
        // compared as the line it is.
        assert_eq!(
            written.trim(),
            *expected,
            "case {row:?}: expected the status {expected:?}, got {written:?}"
        );
    }

    // A node whose metadata options REQUIRE a session token answers a read made without one
    // with the status that enforcement is observed by, and serves the same read once the
    // program presents the token it was issued.
    let enforced = metadata_node(&emulator, case, &image, &profile, "required").await;

    let unauthenticated = output(
        &emulator,
        case,
        &enforced,
        &[&format!(
            "curl -s -o /dev/null -w '%{{http_code}}' \
             http://{METADATA_ADDRESS}/latest/meta-data/instance-id"
        )],
    )
    .await;
    assert_eq!(
        unauthenticated.trim(),
        "401",
        "case {case:?}: expected the read without a token to be refused, got \
         {unauthenticated:?}"
    );
    let with_token = output(
        &emulator,
        case,
        &enforced,
        &[
            &format!(
                "T=$(curl -s -X PUT -H 'X-aws-ec2-metadata-token-ttl-seconds: 21600' \
                 http://{METADATA_ADDRESS}/latest/api/token)"
            ),
            &format!(
                "curl -s -H \"X-aws-ec2-metadata-token: $T\" -o /dev/null \
                 -w '%{{http_code}}' http://{METADATA_ADDRESS}/latest/meta-data/instance-id"
            ),
        ],
    )
    .await;
    assert_eq!(
        with_token.trim(),
        "200",
        "case {case:?}: expected the token-bearing read to be served, got {with_token:?}"
    );

    // What the node publishes is still the node's own fact: the id the service answers is the
    // instance EC2 minted, which is what a program inside the guest reads itself from.
    let published = output(
        &emulator,
        case,
        &instance,
        &[&format!(
            "curl -s http://{METADATA_ADDRESS}/latest/meta-data/instance-id"
        )],
    )
    .await;
    assert_eq!(
        published.trim(),
        instance,
        "case {case:?}: expected the node's own id, got {published:?}"
    );

    // The same node, read through the API: nothing of the guest's reads moved it.
    let (status, answered) = emulator
        .ssm(
            REGION,
            "DescribeInstanceInformation",
            &json!({"Filters": [{"Key": "InstanceIds", "Values": [instance.clone()]}]}),
        )
        .await;
    assert_eq!(
        status, 200,
        "case {case:?}: the describe must be served, got {status}: {answered}"
    );
    assert_eq!(
        answered["InstanceInformationList"][0]["InstanceId"].as_str(),
        Some(instance.as_str()),
        "case {case:?}: expected the node still reported, got {answered}"
    );
}
