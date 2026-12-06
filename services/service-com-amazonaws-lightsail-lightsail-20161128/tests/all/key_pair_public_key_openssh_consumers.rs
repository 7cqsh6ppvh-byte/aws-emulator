// SPDX-License-Identifier: CC0-1.0

//! What an OpenSSH consumer can do with the public half a Lightsail response
//! reports — the `publicKeyBase64` of `CreateKeyPair` and of
//! `DownloadDefaultKeyPair` — driven over the wire.
//!
//! Every case here goes through the same front door a client uses: `POST /` with
//! `X-Amz-Target: Lightsail_20161128.<Operation>` and an `awsJson1_1` body,
//! dispatched by the multi-service router, so the modelled-constraint walk and
//! the handlers are exercised rather than bypassed.
//!
//! The rule under test: a modelled member documented as a base64-encoded public
//! key of a stated type carries the base64 of the key's own blob alone, so what
//! a consumer of the OpenSSH text formats needs is that documented algorithm
//! name, one space and the value verbatim — the value supplies the whole of the
//! key material, and nothing of it has to be stripped first.
//!
//! The consumers each row's value is put through, all of them taking the value
//! VERBATIM as the body of the key's line:
//!
//! * a `.pub` file's contents, which is the algorithm name, the value and the
//!   line ending a file carries;
//! * an `authorized_keys` entry, which is that same line with the options an
//!   entry may carry before it;
//! * the key's own encoder: the line built from the documented algorithm and the
//!   value is the text that key's encoder writes for it, so the value is the
//!   body of this key's line rather than an unrelated blob;
//! * a `known_hosts`-style field, where the algorithm travels in a column of its
//!   own: the value needs no label removed to be used that way, which is how
//!   this service reports an instance's SSH host key.
//!
//! The rows differ along what the rule generalises over: which call reports the
//! key, the Region the call is made in — including the one a request carrying no
//! credential scope is served in — the name the pair is held under, and how many
//! pairs of one account are reported, since every pair is fresh key material of
//! its own and so a different base64 body.

use serde_json::json;
use service_com_amazonaws_lightsail_lightsail_20161128::state::{
    DEFAULT_REGION, DEFAULT_SSH_KEY_NAME,
};

use crate::instance_lifecycle::Emulator;
// The rendering rule and the algorithm name it fixes are the encoding suite's,
// so this suite states what a consumer does with the value rather than a second
// copy of the rule.
use crate::key_pair_public_key_encoding::{assert_reported_ssh_public_key, SSH_RSA};

/// Which call reports the public key of a row.
#[derive(Clone, Copy, Debug)]
enum Reported {
    /// A create of the key pair the request names.
    Created,
    /// A download of the account's default key pair, which the first download
    /// mints.
    DefaultDownloaded,
}

/// One account's worth of calls that report an SSH public key.
#[derive(Debug)]
struct Row {
    case: &'static str,
    reported: Reported,
    /// The names the reported pairs are held under — one create per name, and a
    /// single entry naming [`DEFAULT_SSH_KEY_NAME`] for the account's default
    /// pair, which there is exactly one of.
    key_pair_names: &'static [&'static str],
    /// The Region of the call's credential scope, or `None` for a request that
    /// carries none, which is served in [`DEFAULT_REGION`].
    region: Option<&'static str>,
}

const ROWS: &[Row] = &[
    Row {
        case: "one create, a hyphenated name, no credential scope",
        reported: Reported::Created,
        key_pair_names: &["kp-openssh-consumer"],
        region: None,
    },
    Row {
        case: "four creates of one account, mixed names, us-west-2",
        reported: Reported::Created,
        key_pair_names: &["kp_2026_a", "KP-B", "c7", "sim-LS-kp-consumer-4"],
        region: Some("us-west-2"),
    },
    Row {
        case: "a download of the default pair, eu-central-1",
        reported: Reported::DefaultDownloaded,
        key_pair_names: &[DEFAULT_SSH_KEY_NAME],
        region: Some("eu-central-1"),
    },
    Row {
        case: "a download of the default pair, no credential scope",
        reported: Reported::DefaultDownloaded,
        key_pair_names: &[DEFAULT_SSH_KEY_NAME],
        region: None,
    },
];

impl Row {
    /// The Region this row's calls are served in — its credential scope's, or the
    /// Region a request carrying none is served in.
    fn region(&self) -> &str {
        self.region.unwrap_or(DEFAULT_REGION)
    }

    /// Make this row's calls, answering every reported `publicKeyBase64`.
    async fn report(&self, emulator: &Emulator) -> Vec<String> {
        let mut reported = Vec::new();
        for name in self.key_pair_names {
            let (operation, body) = match self.reported {
                Reported::Created => ("CreateKeyPair", json!({"keyPairName": name})),
                Reported::DefaultDownloaded => ("DownloadDefaultKeyPair", json!({})),
            };
            let (status, parsed) = emulator.call_in(self.region, operation, body).await;
            assert_eq!(
                status, 200,
                "case {}: expected {operation} for {name} to be served, got {parsed:?}",
                self.case
            );
            reported.push(
                parsed["publicKeyBase64"]
                    .as_str()
                    .unwrap_or_else(|| {
                        panic!(
                            "case {}: expected publicKeyBase64 for {name}, got {parsed:?}",
                            self.case
                        )
                    })
                    .to_string(),
            );
        }
        reported
    }
}

/// RULE: a reported public half is the body of the key's OpenSSH line, so every
/// consumer of those text formats takes the value verbatim after the documented
/// algorithm name — as a `.pub` file's contents, as an `authorized_keys` entry,
/// as the text the key's own encoder writes, and as a field whose algorithm
/// travels in a column of its own.
#[tokio::test]
async fn a_reported_public_key_is_read_verbatim_by_an_openssh_consumer() {
    for row in ROWS {
        let case = row.case;
        // One emulator per row: a row's calls are the first of their kind on a
        // fresh account, which is what mints the pairs they report.
        let emulator = Emulator::new();

        for (index, reported) in row.report(&emulator).await.iter().enumerate() {
            let name = row.key_pair_names[index];
            let case = &format!("{case}, pair {name} in {}", row.region());
            // The rendering, checked where that rule lives, which also answers
            // the key the value carries.
            let key = assert_reported_ssh_public_key(case, reported);

            // The OpenSSH public key line for the reported key: the algorithm
            // the member's documented type fixes, one space and the value, with
            // nothing of the value changed.
            let line = format!("{SSH_RSA} {reported}");

            // A `.pub` file: that line and the line ending a file carries. The
            // key read out of the file is the one the response reported.
            let file = format!("{line}\n");
            let from_file = ::ssh_key::PublicKey::from_openssh(&file).unwrap_or_else(|error| {
                panic!("case {case}: expected {file:?} to be a .pub file: {error}")
            });
            assert_eq!(
                from_file.key_data(),
                key.key_data(),
                "case {case}: expected the .pub file to carry the reported key, got {file:?}"
            );

            // An `authorized_keys` entry, which may carry login options before
            // the key: what follows them is the line built above, whose body is
            // the reported value unchanged.
            let entry = format!("no-agent-forwarding {line}");
            let key_fields: Vec<&str> = entry.split_whitespace().skip(1).collect();
            assert_eq!(
                key_fields.as_slice(),
                [SSH_RSA, reported.as_str()],
                "case {case}: expected the entry's key to be the reported value, got {entry:?}"
            );

            // The algorithm the line is built with is the one the KEY reports,
            // read off the key rather than assumed, so the label a consumer
            // writes and the blob the value carries agree.
            assert_eq!(
                key.algorithm().as_str(),
                SSH_RSA,
                "case {case}: expected the type the modelled member documents, got {reported:?}"
            );

            // And that line is what the key's own encoder writes for it: the
            // reported value is exactly the body of this key's OpenSSH line.
            let written = key
                .to_openssh()
                .unwrap_or_else(|error| panic!("case {case}: expected the key to encode: {error}"));
            assert_eq!(
                written.trim_end(),
                line,
                "case {case}: expected the key's own OpenSSH text, got {written:?}"
            );

            // A field whose algorithm travels in a column of its own — the way
            // this service reports an instance's SSH host key, and the way a
            // `known_hosts` entry carries the two apart — takes the value with
            // nothing stripped off it.
            assert_eq!(
                written.split_whitespace().nth(1),
                Some(reported.as_str()),
                "case {case}: expected the reported value to be the key's blob column, got \
                 {written:?}"
            );
        }
    }
}

/// RULE: the rendering holds for every pair an account reports, however many it
/// mints — each is fresh key material, so each value is a different base64 body,
/// and no two pairs of one account share a key.
#[tokio::test]
async fn every_pair_an_account_reports_is_its_own_openssh_public_key() {
    use std::collections::BTreeSet;

    let emulator = Emulator::new();
    let case = "one account, four creates and the default download";
    let mut bodies: BTreeSet<String> = BTreeSet::new();

    for name in ["kp-many-1", "kp-many-2", "kp-many-3", "kp-many-4"] {
        let (status, body) = emulator
            .call_in(Some("us-east-1"), "CreateKeyPair", json!({"keyPairName": name}))
            .await;
        assert_eq!(
            status, 200,
            "case {case}: expected the create of {name} to be served, got {body:?}"
        );
        let reported = body["publicKeyBase64"]
            .as_str()
            .unwrap_or_else(|| panic!("case {case}: expected publicKeyBase64, got {body:?}"));
        assert_reported_ssh_public_key(case, reported);
        bodies.insert(reported.to_string());
    }

    let (status, downloaded) = emulator
        .call_in(Some("us-east-1"), "DownloadDefaultKeyPair", json!({}))
        .await;
    assert_eq!(
        status, 200,
        "case {case}: expected the default download to be served, got {downloaded:?}"
    );
    let reported = downloaded["publicKeyBase64"]
        .as_str()
        .unwrap_or_else(|| panic!("case {case}: expected publicKeyBase64, got {downloaded:?}"));
    assert_reported_ssh_public_key(case, reported);
    bodies.insert(reported.to_string());

    assert_eq!(
        bodies.len(),
        5,
        "case {case}: expected five distinct keys, got {} distinct bodies",
        bodies.len()
    );
}
