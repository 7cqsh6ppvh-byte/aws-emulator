// SPDX-License-Identifier: CC0-1.0

//! The SCRATCH FILES an in-guest probe collects into, end to end: the one shape every client
//! that uses a managed node as an observation point ships — a metadata read collected into a
//! file by one command of the script, parsed by the program on the next, whose own output is
//! sourced back into the shell, and a summary line computed from the same file — with Systems
//! Manager, Amazon EC2, IAM and AWS STS on one engine ([`super::ec2_instance_managed_nodes`]).
//!
//! RULE under test: the resolved `commands` of an `aws:runShellScript` step are ONE script, and
//! a program that script hands an interpreter runs ON the machine — so the file a command
//! redirects into is the file the program opens, and the file the program writes is there for
//! the lines after it. The per-path and per-side rows of that rule are tabled in
//! [`super::guest_program_machine_files`]; what this suite owns is the whole shape at once,
//! because no single row carries a probe that collects, parses, sources and summarises.
//!
//! The values the probe reports are read back from the document the machine's own metadata
//! service served it, never written here: what the suite asserts is that the probe observed the
//! machine, not that a particular credential was minted.

use serde_json::Value;

use super::ec2_instance_managed_nodes::Emulator;
use super::guest_instance_profile_identity::read_in_guest;
use super::guest_program_machine_files::{last_line, node};

/// The metadata service's own address, read from the service that publishes it to its guest
/// rather than written here, with the scheme a documented read names it under.
fn metadata() -> String {
    format!(
        "http://{}",
        service_com_amazonaws_ec2_amazonec2::state::metadata_address()
    )
}

/// RULE, end to end: a probe that collects a metadata read into a file, parses it with the
/// program on the next line and sources what that program wrote runs to completion and reports
/// what the machine's metadata service served it.
#[tokio::test]
async fn a_probe_that_collects_a_metadata_read_into_a_file_reports_what_it_served() {
    let case = "an IMDS credential probe";
    let emulator = Emulator::new();
    let role = "guest-probe-scratch-role";
    let instance = node(&emulator, case, role).await;
    let imds = metadata();

    let read = read_in_guest(
        &emulator,
        case,
        &instance,
        &[
            format!("IMDS={imds}"),
            "T=$(curl -sS -X PUT \"$IMDS/latest/api/token\" \
             -H \"X-aws-ec2-metadata-token-ttl-seconds: 300\")"
                .to_string(),
            "H=\"X-aws-ec2-metadata-token: $T\"".to_string(),
            "ROLE=$(curl -sS -H \"$H\" \"$IMDS/latest/meta-data/iam/security-credentials/\" \
             | head -n1)"
                .to_string(),
            "curl -sS -H \"$H\" \"$IMDS/latest/meta-data/iam/security-credentials/$ROLE\" \
             > /tmp/doc.json"
                .to_string(),
            // The program the probe ships: it reads the document the curl before it collected
            // and writes the assignments the shell sources on the line after it.
            "python3 - > /tmp/exports.sh <<'PYEXP'".to_string(),
            "import json".to_string(),
            "doc = json.load(open(\"/tmp/doc.json\"))".to_string(),
            "print(\"export PROBE_CODE=%s\" % doc[\"Code\"])".to_string(),
            "print(\"export PROBE_KEY_ID=%s\" % doc[\"AccessKeyId\"])".to_string(),
            "PYEXP".to_string(),
            ". /tmp/exports.sh".to_string(),
            // ... and the summary line a client parses, computed from the same document and the
            // variables the sourced file left.
            "python3 - <<'PYSUM'".to_string(),
            "import json, os".to_string(),
            "doc = json.load(open(\"/tmp/doc.json\"))".to_string(),
            "print(json.dumps({".to_string(),
            "    \"listed_role\": os.environ.get(\"ROLE\", \"\"),".to_string(),
            "    \"code\": doc[\"Code\"],".to_string(),
            "    \"sourced_code\": os.environ.get(\"PROBE_CODE\", \"\"),".to_string(),
            "    \"sourced_key_id\": os.environ.get(\"PROBE_KEY_ID\", \"\"),".to_string(),
            "    \"document_key_id\": doc[\"AccessKeyId\"],".to_string(),
            "    \"has_secret\": bool(doc.get(\"SecretAccessKey\")),".to_string(),
            "    \"has_token\": bool(doc.get(\"Token\")),".to_string(),
            "}))".to_string(),
            "PYSUM".to_string(),
        ],
    )
    .await;

    let summary: Value = serde_json::from_str(last_line(&read)).unwrap_or_else(|error| {
        panic!("case {case:?}: the probe must print one JSON line ({error}): {read:?}")
    });
    assert_eq!(
        summary["listed_role"].as_str(),
        Some(role),
        "case {case:?}: expected the probe to report the role the listing named, got {summary}"
    );
    assert_eq!(
        summary["code"].as_str(),
        Some("Success"),
        "case {case:?}: expected the collected document's own code, got {summary}"
    );
    assert_eq!(
        summary["sourced_code"], summary["code"],
        "case {case:?}: expected the shell to have sourced what the program wrote, got {summary}"
    );
    assert_eq!(
        summary["sourced_key_id"], summary["document_key_id"],
        "case {case:?}: expected the sourced assignments to carry the key id the metadata \
         service served, got {summary}"
    );
    assert!(
        !summary["document_key_id"]
            .as_str()
            .unwrap_or_default()
            .is_empty(),
        "case {case:?}: expected the document to carry a key id, got {summary}"
    );
    for member in ["has_secret", "has_token"] {
        assert_eq!(
            summary[member].as_bool(),
            Some(true),
            "case {case:?}: expected the document to carry {member}, got {summary}"
        );
    }
}
