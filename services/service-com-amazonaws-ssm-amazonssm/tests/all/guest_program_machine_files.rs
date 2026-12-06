// SPDX-License-Identifier: CC0-1.0

//! The FILES OF THE MACHINE a program the guest's interpreter runs reads and writes, driven
//! through Run Command the way a client that uses a managed node as an observation point drives
//! it — Systems Manager, Amazon EC2, IAM and AWS STS on one engine
//! ([`super::ec2_instance_managed_nodes`]).
//!
//! RULE under test: the resolved `commands` of an `aws:runShellScript` step are ONE script, and
//! a program that script hands an interpreter runs ON the machine: the files it opens are the
//! machine's own storage, at the paths the commands around it name. So a file one line of the
//! script writes is the file the program on the next line reads, a file the PROGRAM writes is
//! there for the lines after it and for the next invocation, a file it removes is gone from the
//! machine, and a directory it lists names what the machine holds there.
//!
//! The rows differ along what the rule generalises over: WHERE on the machine the file is (four
//! directories, only one of which a Lambda execution environment would have), which side wrote
//! it (a command of the script, or the program), whether the directory existed before the write,
//! and whether the entry is still there afterwards. The one end-to-end case the rule exists for —
//! a metadata read collected into a file with one command, parsed by the program on the next and
//! sourced back into the shell — is its own suite ([`super::zz_probe_scratch`]), because no
//! single row carries it.

use serde_json::Value;

use super::ec2_instance_managed_nodes::{
    launched_long_enough_ago, Emulator, AL2023_NAME_PATTERN,
};
use super::guest_instance_profile_identity::{online, profile_carrying_role, read_in_guest};

/// One managed node, as every case here needs one: an instance running as a profile whose role
/// lets its agent register, with its guest up.
pub(crate) async fn node(emulator: &Emulator, case: &str, name: &str) -> String {
    let image = emulator.image(case, AL2023_NAME_PATTERN).await;
    let profile = profile_carrying_role(emulator, case, name, name).await;
    let instance = emulator.launch(case, &image, Some(&profile)).await;
    emulator.launched_ago(&instance, launched_long_enough_ago());
    online(emulator, case, &instance).await;
    instance
}

/// The last non-blank line of what the invocation wrote, which is the one-line JSON document a
/// probe's program prints.
pub(crate) fn last_line(written: &str) -> &str {
    written
        .lines()
        .rfind(|line| !line.trim().is_empty())
        .unwrap_or_default()
}

/// RULE: a program the script hands the interpreter reads the file the command before it wrote,
/// and the file that program writes is there for the commands after it — wherever on the
/// machine's storage the file is.
#[tokio::test]
async fn a_program_reads_and_writes_the_files_of_the_machine() {
    let case = "the machine-files table";
    let emulator = Emulator::new();
    let instance = node(&emulator, case, "guest-machine-files-role").await;

    // (what the case is, the directory of the machine the file is in, the value the command
    // writes into it)
    let rows: &[(&str, &str, &str)] = &[
        (
            "the directory a script keeps its working files in",
            "/tmp",
            "collected-in-tmp",
        ),
        (
            "another temporary directory of the machine",
            "/var/tmp",
            "collected-in-var-tmp",
        ),
        (
            "the home directory of the machine's own user",
            "/home/ec2-user",
            "collected-in-a-home-directory",
        ),
        (
            "a directory the machine did not hold before the script made it",
            "/srv/probe/nested",
            "collected-in-a-made-directory",
        ),
    ];

    for (row, directory, value) in rows {
        let collected = format!("{directory}/collected.json");
        let answered = format!("{directory}/answered.txt");
        let commands = vec![
            format!("mkdir -p {directory}"),
            format!("printf '{{\"value\": \"{value}\"}}' > {collected}"),
            format!("export COLLECTED={collected}"),
            format!("export ANSWERED={answered}"),
            "python3 - <<'PROBE'".to_string(),
            "import json, os".to_string(),
            "doc = json.load(open(os.environ[\"COLLECTED\"]))".to_string(),
            "with open(os.environ[\"ANSWERED\"], \"w\") as stream:".to_string(),
            "    stream.write(doc[\"value\"].upper())".to_string(),
            "print(json.dumps({\"read\": doc[\"value\"]}))".to_string(),
            "PROBE".to_string(),
            format!("cat {answered}"),
        ];
        let read = read_in_guest(&emulator, row, &instance, &commands).await;

        // The program read what the command before it wrote.
        let printed: Value = serde_json::from_str(
            read.lines().find(|line| line.starts_with('{')).unwrap_or_default(),
        )
        .unwrap_or(Value::Null);
        assert_eq!(
            printed["read"].as_str(),
            Some(*value),
            "case {row:?}: expected the program to read the file the command before it wrote, \
             got {read:?}"
        );
        // ... and the command after it read what the PROGRAM wrote.
        assert_eq!(
            last_line(&read),
            value.to_uppercase(),
            "case {row:?}: expected the command after the program to read what it wrote, got \
             {read:?}"
        );
    }
}

/// RULE: a file the program wrote is the MACHINE's, so the next invocation's script finds it —
/// and a file the program removed is gone from the machine for that script too.
#[tokio::test]
async fn what_a_program_left_on_the_machine_is_what_the_next_invocation_finds() {
    let case = "a file left for the next invocation";
    let emulator = Emulator::new();
    let instance = node(&emulator, case, "guest-machine-files-kept-role").await;

    // The first invocation: one file the program writes, and one the script writes for it to
    // remove.
    let first = read_in_guest(
        &emulator,
        case,
        &instance,
        &[
            "printf 'to-be-removed' > /tmp/leaving.txt".to_string(),
            "python3 - <<'PROBE'".to_string(),
            "import json, os".to_string(),
            "os.makedirs(\"/opt/kept\", exist_ok=True)".to_string(),
            "with open(\"/opt/kept/by-the-program.txt\", \"w\") as stream:".to_string(),
            "    stream.write(\"written-by-the-program\")".to_string(),
            "os.remove(\"/tmp/leaving.txt\")".to_string(),
            "print(json.dumps({\"removed\": os.path.exists(\"/tmp/leaving.txt\")}))".to_string(),
            "PROBE".to_string(),
        ],
    )
    .await;
    assert_eq!(
        last_line(&first),
        "{\"removed\": false}",
        "case {case:?}: expected the program's own removal to take, got {first:?}"
    );

    // The next invocation, a script of its own: the machine holds what the program left, and no
    // longer holds what it removed.
    let second = read_in_guest(
        &emulator,
        case,
        &instance,
        &[
            "cat /opt/kept/by-the-program.txt".to_string(),
            "if [ -f /tmp/leaving.txt ]; then echo still-there; else echo gone; fi".to_string(),
        ],
    )
    .await;
    assert_eq!(
        second.lines().collect::<Vec<_>>(),
        // The file the program left holds no line TERMINATOR — the program wrote the value
        // and nothing after it — so the stream the next invocation reports has the output of
        // the command after it on that same line: a stream is bytes, and a line of it is
        // finished only by a terminator
        // (`::service_common::posix_shell_session::ShellSession::output`).
        vec!["written-by-the-programgone"],
        "case {case:?}: expected the next invocation to read what the program left and to find \
         the removed file gone, got {second:?}"
    );
}

/// RULE: the machine's own storage is what the program's filesystem calls answer out of, so a
/// directory it LISTS names the files the script wrote there.
#[tokio::test]
async fn a_program_lists_the_files_the_script_wrote_in_a_directory_of_the_machine() {
    let case = "a directory listing of the machine";
    let emulator = Emulator::new();
    let instance = node(&emulator, case, "guest-machine-files-listing-role").await;

    let read = read_in_guest(
        &emulator,
        case,
        &instance,
        &[
            "mkdir -p /var/collected".to_string(),
            "printf 'first' > /var/collected/one.txt".to_string(),
            "printf 'second' > /var/collected/two.txt".to_string(),
            "python3 - <<'PROBE'".to_string(),
            "import json, os".to_string(),
            "print(json.dumps(sorted(os.listdir(\"/var/collected\"))))".to_string(),
            "PROBE".to_string(),
        ],
    )
    .await;
    assert_eq!(
        last_line(&read),
        "[\"one.txt\", \"two.txt\"]",
        "case {case:?}: expected the program to list what the script wrote, got {read:?}"
    );
}
