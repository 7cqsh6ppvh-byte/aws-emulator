// SPDX-License-Identifier: CC0-1.0

//! The FILES a program the guest's interpreter runs reads and writes, driven end to end with
//! Systems Manager, Amazon EC2 and IAM on one engine.
//!
//! RULE under test: A PROGRAM THE GUEST'S INTERPRETER RUNS READS AND WRITES THE FILES OF THE
//! MACHINE'S OWN STORAGE — the one tree the script's own redirections write and its `cat`, `ls`
//! and `test` read — so a file the program writes is there for the commands after it in the same
//! script and for a later invocation of that node, and a file an earlier command wrote is what
//! the program reads. It is not a store of the interpreter's own: nothing a program writes is
//! kept where the machine cannot be reached through it.
//!
//! That is what the universal in-guest idiom rests on: a script writes a file, hands an inline
//! `python3` program the work of computing over it, and `cat`s the document that program wrote
//! back for the client to parse — so `StandardOutputContent`'s last non-blank line is the
//! program's own JSON document rather than a diagnostic about a file nothing holds.
//!
//! Every case goes through the front door: `AmazonSSM.SendCommand` and
//! `AmazonSSM.GetCommandInvocation` over `awsJson1_1`, with the instance launched over EC2's
//! `ec2Query` wire and its role and instance profile created over IAM's `awsQuery` wire. The
//! node is the managed node the launched instance became
//! (`tests/all/ec2_instance_managed_nodes.rs`), and the send and the read are the shared ones
//! the sibling guest suites drive (`tests/all/run_command_in_the_guest.rs`).
//!
//! The rows span what the rule generalises over: WHICH DIRECTION the file travels (the program
//! writes what a later command reads, or reads what an earlier one wrote), WHERE on the machine
//! it is (`/tmp`, `/var/tmp`, a directory the program makes itself), WHICH CALL the program
//! makes (`open` for reading, writing and appending, `os.listdir`, `os.remove`, `os.makedirs`,
//! the questions `os.path` asks), and WHETHER its bytes are text.

use serde_json::Value;

use super::ec2_instance_managed_nodes::{
    launched_long_enough_ago, Emulator, Grant, AL2023_NAME_PATTERN, REGION, SSM_CORE_POLICY_ARN,
};
use super::run_command_in_the_guest::{finish_due, finished, send};

/// One row of the table: the script sent, and what the invocation reports for it.
struct StorageCase {
    case: &'static str,
    commands: Vec<&'static str>,
    /// What the whole script wrote to standard output, exactly.
    output: &'static str,
}

/// Launch an instance that becomes a managed node and answer its id.
async fn node(emulator: &Emulator, case: &str, role: &str) -> String {
    let image = emulator.image(case, AL2023_NAME_PATTERN).await;
    let profile = emulator
        .profile(case, role, &Grant::Attached(SSM_CORE_POLICY_ARN))
        .await;
    let instance = emulator.launch(case, &image, Some(&profile)).await;
    emulator.launched_ago(&instance, launched_long_enough_ago());
    let reported = emulator.nodes(case, REGION).await;
    assert!(
        reported.contains_key(&instance),
        "case {case:?}: the launched instance must become a managed node first, got {:?}",
        reported.keys().collect::<Vec<_>>()
    );
    instance
}

/// Send one script, wait for the invocation and answer what it reports.
async fn ran(emulator: &Emulator, case: &str, instance: &str, commands: &[&str]) -> Value {
    let command_id = send(emulator, case, instance, commands).await;
    finish_due(emulator, &command_id);
    finished(emulator, case, &command_id, instance).await
}

/// The last non-blank line of `written`, read the way a client that parses a command's output
/// reads it.
fn last_line(written: &str) -> &str {
    written
        .lines()
        .rfind(|line| !line.trim().is_empty())
        .unwrap_or_default()
}

/// RULE: the files a guest program reads and writes are the machine's own, so the commands
/// around it in the same script see exactly what it did to them.
#[tokio::test]
async fn a_program_works_over_the_machines_own_storage() {
    let emulator = Emulator::new();
    let instance = node(&emulator, "the storage table", "program-storage-role").await;

    let rows = [
        // The program WRITES, and the next command of the same script reads what it wrote.
        StorageCase {
            case: "a file the program wrote, read by the next command",
            commands: vec![
                "python3 - <<'PY'",
                "with open('/tmp/written-by-the-program', 'w') as fh:",
                "    fh.write('from the program\\n')",
                "PY",
                "cat /tmp/written-by-the-program",
            ],
            output: "from the program\n",
        },
        // The other direction: a file an EARLIER command wrote is what the program reads.
        StorageCase {
            case: "a file an earlier command wrote, read by the program",
            commands: vec![
                "echo from-the-script > /tmp/written-by-the-script",
                "python3 - <<'PY'",
                "with open('/tmp/written-by-the-script') as fh:",
                "    print(fh.read().strip())",
                "PY",
            ],
            output: "from-the-script\n",
        },
        // Another directory of the machine: the rule is about the machine's storage, not about
        // one directory of it.
        StorageCase {
            case: "a directory of the machine other than its /tmp",
            commands: vec![
                "echo seeded > /var/tmp/storage-one",
                "python3 - <<'PY'",
                "with open('/var/tmp/storage-one') as fh:",
                "    held = fh.read()",
                "with open('/var/tmp/storage-two', 'w') as fh:",
                "    fh.write(held.upper())",
                "PY",
                "cat /var/tmp/storage-two",
            ],
            output: "SEEDED\n",
        },
        // A directory the PROGRAM makes, which the script then finds on the machine.
        StorageCase {
            case: "a directory the program made itself",
            commands: vec![
                "python3 - <<'PY'",
                "import os",
                "os.makedirs('/tmp/made/deeper', exist_ok=True)",
                "with open('/tmp/made/deeper/file', 'w') as fh:",
                "    fh.write('deep\\n')",
                "PY",
                "cat /tmp/made/deeper/file",
                "test -d /tmp/made/deeper && echo made",
            ],
            output: "deep\nmade\n",
        },
        // What the program LISTS is what the script put there.
        StorageCase {
            case: "the program lists the directory the script filled",
            commands: vec![
                "mkdir -p /tmp/listed",
                "echo a > /tmp/listed/alpha",
                "echo b > /tmp/listed/beta",
                "python3 - <<'PY'",
                "import os",
                "print(','.join(sorted(os.listdir('/tmp/listed'))))",
                "PY",
            ],
            output: "alpha,beta\n",
        },
        // A file the program REMOVES is gone from the machine, which is what the script's own
        // question about it answers.
        StorageCase {
            case: "a file the program removed",
            commands: vec![
                "echo gone > /tmp/removed-by-the-program",
                "python3 - <<'PY'",
                "import os",
                "os.remove('/tmp/removed-by-the-program')",
                "PY",
                "test -f /tmp/removed-by-the-program; echo $?",
            ],
            output: "1\n",
        },
        // An APPEND adds to what the script wrote rather than replacing it.
        StorageCase {
            case: "the program appends to a file the script wrote",
            commands: vec![
                "echo first > /tmp/appended",
                "python3 - <<'PY'",
                "with open('/tmp/appended', 'a') as fh:",
                "    fh.write('second\\n')",
                "PY",
                "cat /tmp/appended",
            ],
            output: "first\nsecond\n",
        },
        // The questions `os.path` asks are answered out of the machine's own tree.
        StorageCase {
            case: "what the program asks about what the machine holds",
            commands: vec![
                "printf '%s' abcde > /tmp/sized",
                "python3 - <<'PY'",
                "import os",
                "print(os.path.exists('/tmp/sized'), os.path.getsize('/tmp/sized'), end=' ')",
                "print(os.path.isdir('/tmp'), os.path.exists('/tmp/nothing-is-here'))",
                "PY",
            ],
            output: "True 5 True False\n",
        },
        // A file whose bytes the program wrote as BYTES is the same file to the script.
        StorageCase {
            case: "bytes the program wrote without reading them as text",
            commands: vec![
                "python3 - <<'PY'",
                "with open('/tmp/raw', 'wb') as fh:",
                "    fh.write(b'raw-bytes\\n')",
                "PY",
                "cat /tmp/raw",
            ],
            output: "raw-bytes\n",
        },
        // A file of a machine's storage is BYTES, so one whose bytes are no text at all is an
        // entry of its directory and a file the commands around it read exactly as any other
        // file is — which is what a script that lists what its program wrote depends on.
        StorageCase {
            case: "bytes the program wrote that are no text at all",
            commands: vec![
                "mkdir -p /tmp/parts",
                "python3 - <<'PY'",
                "with open('/tmp/parts/text', 'wb') as fh:",
                "    fh.write(b'plain\\n')",
                "with open('/tmp/parts/raw', 'wb') as fh:",
                "    fh.write(bytes(range(256)))",
                "PY",
                "ls /tmp/parts",
                "test -f /tmp/parts/raw; echo $?",
                "python3 - <<'PY'",
                "with open('/tmp/parts/raw', 'rb') as fh:",
                "    held = fh.read()",
                "print(len(held), held[:4].hex(), held[-1])",
                "PY",
            ],
            output: "raw\ntext\n0\n256 00010203 255\n",
        },
    ];

    for row in &rows {
        let answered = ran(&emulator, row.case, &instance, &row.commands).await;
        assert_eq!(
            answered["StandardOutputContent"].as_str(),
            Some(row.output),
            "case {:?}: expected the script and its program to work over one tree, got \
             {answered}",
            row.case
        );
        assert_eq!(
            answered["StandardErrorContent"].as_str(),
            Some(""),
            "case {:?}: expected nothing on standard error, got {answered}",
            row.case
        );
        assert_eq!(
            (
                answered["Status"].as_str(),
                answered["ResponseCode"].as_i64()
            ),
            (Some("Success"), Some(0)),
            "case {:?}: expected the script to run to its end, got {answered}",
            row.case
        );
    }
}

/// RULE, as the in-guest idiom rests on it: the program computes over a file of the machine and
/// writes the document it computed where the script `cat`s it from, so the last non-blank line
/// of `StandardOutputContent` is that document — WHOLE, up to the length the member reporting it
/// is modelled with (`len 0..24000`), because a document cut in half is no document at all — and
/// what it says about the file is what the machine's own utilities say about the same file.
///
/// The digests are cross-checked INSIDE the guest rather than written into this test: the
/// script's own `sha256sum` and `wc -c` read the same file the program digested, so the row
/// pins that both read one tree without pinning any value of one run. The manifest carries an
/// entry per part the program measured, so the one line it writes is thousands of bytes long —
/// the shape the shipped job prints, and far past what one line of a run's output used to be
/// kept to.
#[tokio::test]
async fn the_document_a_program_computed_is_what_the_script_reads_back() {
    let case = "the manifest idiom";
    let emulator = Emulator::new();
    let instance = node(&emulator, case, "program-manifest-role").await;

    let answered = ran(
        &emulator,
        case,
        &instance,
        &[
            "set -uo pipefail",
            "cat > /tmp/source <<'SRC'",
            "alpha",
            "beta",
            "SRC",
            "sha256sum /tmp/source | cut -c1-64",
            "wc -c < /tmp/source",
            "python3 - <<'PY'",
            "import hashlib, json",
            "with open('/tmp/source', 'rb') as fh:",
            "    raw = fh.read()",
            "manifest = {",
            "    'size': len(raw),",
            "    'sha256': hashlib.sha256(raw).hexdigest(),",
            "    'md5': hashlib.md5(raw).hexdigest(),",
            "}",
            // One entry per part a job of this shape writes, each carrying its own digests:
            // the document is then one LINE of several kibibytes, which is what the client
            // parses.
            "for index in range(24):",
            "    part = ('part-%02d' % index).encode()",
            "    manifest['out/' + part.decode()] = {",
            "        'size': len(part),",
            "        'sha256': hashlib.sha256(part).hexdigest(),",
            "        'md5': hashlib.md5(part).hexdigest(),",
            "    }",
            "with open('/tmp/manifest.json', 'w') as fh:",
            "    json.dump(manifest, fh)",
            "PY",
            "cat /tmp/manifest.json",
        ],
    )
    .await;

    assert_eq!(
        (
            answered["Status"].as_str(),
            answered["ResponseCode"].as_i64()
        ),
        (Some("Success"), Some(0)),
        "case {case:?}: expected the script to run to its end, got {answered}"
    );
    let written = answered["StandardOutputContent"]
        .as_str()
        .unwrap_or_default();
    let mut lines = written.lines().filter(|line| !line.trim().is_empty());
    let digest = lines
        .next()
        .unwrap_or_else(|| panic!("case {case:?}: expected the guest's own digest, got {written:?}"))
        .to_string();
    let counted = lines
        .next()
        .and_then(|line| line.trim().parse::<u64>().ok())
        .unwrap_or_else(|| panic!("case {case:?}: expected the guest's own count, got {written:?}"));

    let document = last_line(written);
    let manifest: Value = serde_json::from_str(document).unwrap_or_else(|error| {
        panic!(
            "case {case:?}: expected the last line to be the JSON document the program wrote, \
             got {document:?} ({error})"
        )
    });
    assert_eq!(
        manifest["sha256"].as_str(),
        Some(digest.as_str()),
        "case {case:?}: expected the program and the machine's own utility to digest one file, \
         got {manifest}"
    );
    assert_eq!(
        manifest["size"].as_u64(),
        Some(counted),
        "case {case:?}: expected the program and the machine's own utility to measure one file, \
         got {manifest}"
    );
    let md5 = manifest["md5"].as_str().unwrap_or_default();
    assert!(
        md5.len() == 32 && md5.chars().all(|digit| digit.is_ascii_hexdigit()),
        "case {case:?}: expected the program's own MD5 of the file, got {manifest}"
    );
    // The document is ONE line of several kibibytes, kept whole: a line of a run's output is cut
    // where the member reporting it is modelled to be (`len 0..24000`) and never before.
    assert!(
        document.len() > 3_000 && document.len() < 24_000,
        "case {case:?}: expected the whole of a document thousands of bytes long, got {} bytes",
        document.len()
    );
    assert_eq!(
        manifest.as_object().map(::serde_json::Map::len),
        Some(27),
        "case {case:?}: expected every entry the program wrote, got {manifest}"
    );
}

/// RULE: the tree is the MACHINE's, so what a program left on it is there for the next
/// invocation sent to that node — the round trip the one script's own `cat` cannot establish.
#[tokio::test]
async fn a_file_a_program_wrote_is_there_for_a_later_invocation() {
    let case = "the storage round trip";
    let emulator = Emulator::new();
    let instance = node(&emulator, case, "program-round-trip-role").await;

    let wrote = ran(
        &emulator,
        case,
        &instance,
        &[
            "python3 - <<'PY'",
            "with open('/var/tmp/kept-by-the-program', 'w') as fh:",
            "    fh.write('kept\\n')",
            "PY",
        ],
    )
    .await;
    assert_eq!(
        (wrote["Status"].as_str(), wrote["ResponseCode"].as_i64()),
        (Some("Success"), Some(0)),
        "case {case:?}: the program's own write must succeed, got {wrote}"
    );

    // A LATER invocation, with the file named by the script's own utility and by a second
    // program: one machine holds it, whichever of the two reads it.
    let read = ran(
        &emulator,
        case,
        &instance,
        &[
            "cat /var/tmp/kept-by-the-program",
            "python3 - <<'PY'",
            "with open('/var/tmp/kept-by-the-program') as fh:",
            "    print('again:' + fh.read().strip())",
            "PY",
        ],
    )
    .await;
    assert_eq!(
        read["StandardOutputContent"].as_str(),
        Some("kept\nagain:kept\n"),
        "case {case:?}: the later invocation must read what the earlier program wrote, got {read}"
    );
}

/// RULE: it is the machine's own filesystem and nothing wider — a path the machine holds no
/// directory for takes no file, so the program's own write FAILS there, with the interpreter's
/// traceback on standard error and a non-zero `ResponseCode`, rather than being kept somewhere
/// the machine cannot be reached through.
#[tokio::test]
async fn a_write_the_machine_has_no_directory_for_is_refused() {
    let case = "a path with no directory";
    let emulator = Emulator::new();
    let instance = node(&emulator, case, "program-refusal-role").await;

    let answered = ran(
        &emulator,
        case,
        &instance,
        &[
            "python3 - <<'PY'",
            "with open('/no-such-directory/of-the-machine/file', 'w') as fh:",
            "    fh.write('nowhere\\n')",
            "PY",
            "test -e /no-such-directory/of-the-machine/file; echo $?",
        ],
    )
    .await;
    let errors = answered["StandardErrorContent"].as_str().unwrap_or_default();
    assert!(
        errors.contains("FileNotFoundError"),
        "case {case:?}: expected the interpreter's own refusal on standard error, got {errors:?}"
    );
    assert_eq!(
        answered["StandardOutputContent"].as_str(),
        Some("1\n"),
        "case {case:?}: expected the machine to hold nothing at that path, got {answered}"
    );
}
