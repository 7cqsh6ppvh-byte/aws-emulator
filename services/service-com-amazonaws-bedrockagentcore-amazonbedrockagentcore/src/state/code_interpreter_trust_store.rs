// SPDX-License-Identifier: CC0-1.0

//! The TRUST STORE of a code interpreter session: the certificate authorities the session was
//! started with, as the environment its code runs in holds them.
//!
//! `StartCodeInterpreterSession`'s `certificates` are "a list of certificates to install in the
//! code interpreter session", so a session started with them TRUSTS them: code running in the
//! session verifies a TLS peer against the authorities the caller provisioned, exactly as it
//! would against the ones the environment ships. The material itself is read out of the
//! secrets that hold it before the session is created
//! ([`super::session_secret_material`]); this module is where the authorities that reading
//! yielded LIVE in the session.
//!
//! A trust store is a CA STORE of the environment, so it is laid out the way one is: every
//! installed authority is appended to one bundle, published at the paths an environment's TLS
//! library reads a bundle at ([`CA_BUNDLE_PATH`], [`CA_BUNDLE_ALTERNATE_PATH`]), and each
//! authority is kept as its own file beside them, in the directory an environment takes
//! locally installed authorities from ([`INSTALLED_AUTHORITY_DIRECTORY`]). Those files are
//! part of the filesystem a run sees ([`super::SandboxFilesystem`]) and not of the session's
//! WORKSPACE: a caller's file tools neither wrote them nor are charged for them, and nothing a
//! run does to them is stored back.
//!
//! The session's own TLS layer reads the same store: the bundle travels with a run and the
//! kernel installs it as the certificates the environment trusts by default
//! ([`super::code_interpreter_python`]), so a program's `ssl` default context carries exactly
//! the authorities this store holds.

use std::collections::BTreeMap;

/// Where an environment's TLS library reads its CA bundle. Each path is one the layout of a
/// Linux environment publishes the bundle at — the Debian family's, the Red Hat family's, and
/// the two plain `cert.pem` spellings beside them — so a program that reads "the" bundle finds
/// it whichever layout it was written for, exactly as it would on a host that ships several.
///
/// The first is the one [`CA_BUNDLE_PATH`] names, which is the path the environment reports as
/// its default.
pub const CA_BUNDLE_PATHS: &[&str] = &[
    CA_BUNDLE_PATH,
    CA_BUNDLE_ALTERNATE_PATH,
    "/etc/ssl/cert.pem",
    "/etc/pki/tls/cert.pem",
    "/etc/ssl/certs/ca-bundle.crt",
    "/etc/pki/ca-trust/extracted/pem/tls-ca-bundle.pem",
    "/usr/lib/ssl/certs/ca-certificates.crt",
];

/// The path an environment reports as the default CA bundle, and the one the session's TLS
/// layer names: the SAME constant that layer reports it at
/// ([`::service_com_amazonaws_lambda_awsgirapiservice::state::execution::guest_tls`]), so the
/// store this module lays out is the store a `cafile` or a default context resolves.
pub const CA_BUNDLE_PATH: &str =
    ::service_com_amazonaws_lambda_awsgirapiservice::state::execution::guest_tls::ENVIRONMENT_CA_BUNDLE_PATH;

/// See [`CA_BUNDLE_PATHS`].
pub const CA_BUNDLE_ALTERNATE_PATH: &str = "/etc/pki/tls/certs/ca-bundle.crt";

/// Where an environment keeps a LOCALLY installed authority, one file per authority, which is
/// what the session's `certificates` are — and the directory its bundle is published beside,
/// which is the `capath` of the same store.
pub const INSTALLED_AUTHORITY_DIRECTORY: &str = "/usr/local/share/ca-certificates";

/// See [`INSTALLED_AUTHORITY_DIRECTORY`]; the same constant the TLS layer reports as the
/// store's `capath`.
pub const CA_DIRECTORY: &str =
    ::service_com_amazonaws_lambda_awsgirapiservice::state::execution::guest_tls::ENVIRONMENT_CA_DIRECTORY_PATH;

/// The most certificate authorities one session's trust store holds, and the most bytes of
/// material they carry together.
///
/// EMULATOR ceilings, not AWS quotas: `certificates` is published at 1..200 entries, but the
/// material each referenced secret holds is the CALLER's and may frame a whole chain, so what
/// one session's store can make this process hold is stated here — of the same order as the
/// other per-session ceilings of this plane, and far above any store a caller provisions.
/// Material past either one is not installed.
pub const MAX_INSTALLED_AUTHORITIES: usize = 256;

/// See [`MAX_INSTALLED_AUTHORITIES`].
pub const MAX_INSTALLED_AUTHORITY_BYTES: usize = 256 * 1024;

/// `authorities` held to the ceilings above, in the order they were read: the authorities up to
/// the point either ceiling is reached.
#[must_use]
pub fn within_store_ceilings(authorities: Vec<String>) -> Vec<String> {
    let mut held: Vec<String> = Vec::new();
    let mut bytes = 0usize;
    for authority in authorities {
        if held.len() >= MAX_INSTALLED_AUTHORITIES {
            break;
        }
        bytes = bytes.saturating_add(authority.len());
        if bytes > MAX_INSTALLED_AUTHORITY_BYTES {
            break;
        }
        held.push(authority);
    }
    held
}

/// The PEM bundle a session's trust store IS: every installed authority, in the order the
/// session's `certificates` referenced them, each message separated from the next by a line
/// break as a bundle separates them.
#[must_use]
pub fn ca_bundle(authorities: &[String]) -> String {
    let mut bundle = String::new();
    for authority in authorities {
        bundle.push_str(authority.trim_end_matches('\n'));
        bundle.push('\n');
    }
    bundle
}

/// The FILES the trust store is, keyed the way the filesystem a run sees keys a file (the
/// absolute path without its leading separator, which is how a path addressing the root of
/// that filesystem is spelled).
///
/// A session that installed no authority has no store: the bundle of nothing is no file, so a
/// program finds no CA store rather than an empty one.
#[must_use]
pub fn trust_store_files(authorities: &[String]) -> BTreeMap<String, Vec<u8>> {
    let mut held = BTreeMap::new();
    if authorities.is_empty() {
        return held;
    }
    let bundle = ca_bundle(authorities);
    for path in CA_BUNDLE_PATHS {
        held.insert(file_key(path), bundle.clone().into_bytes());
    }
    for (position, authority) in authorities.iter().enumerate() {
        let message = ca_bundle(::std::slice::from_ref(authority)).into_bytes();
        // One file per authority, in the directory an environment takes locally installed
        // ones from, and one in the directory its bundle is published beside — which is
        // where a reader of the store's `capath` looks.
        held.insert(
            file_key(&format!(
                "{INSTALLED_AUTHORITY_DIRECTORY}/session-ca-{}.crt",
                position + 1
            )),
            message.clone(),
        );
        held.insert(
            file_key(&format!("{CA_DIRECTORY}/session-ca-{}.pem", position + 1)),
            message,
        );
    }
    held
}

/// The key the filesystem a run sees holds the file at `path` under.
///
/// Also what the kernel resolves the bundle by, so the store this module lays out and the
/// store a run reads cannot be at two different paths.
#[must_use]
pub fn file_key(path: &str) -> String {
    path.trim_start_matches('/').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: the store is the bundle of every installed authority, published at each path an
    /// environment reads one at, with one file per authority beside them — and a session that
    /// installed none has no store at all.
    #[test]
    fn the_store_holds_every_installed_authority() {
        let first = "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----";
        let second = "-----BEGIN CERTIFICATE-----\nBBBB\n-----END CERTIFICATE-----\n";

        for (case, authorities, expected_files) in [
            ("no authority installed", Vec::new(), 0),
            (
                "one authority",
                vec![first.to_string()],
                CA_BUNDLE_PATHS.len() + 2,
            ),
            (
                "two authorities",
                vec![first.to_string(), second.to_string()],
                CA_BUNDLE_PATHS.len() + 4,
            ),
        ] {
            let files = trust_store_files(&authorities);
            assert_eq!(
                files.len(),
                expected_files,
                "case {case:?}: expected {expected_files} files, got {:?}",
                files.keys().collect::<Vec<_>>()
            );
            if authorities.is_empty() {
                continue;
            }
            let bundle = files
                .get(&file_key(CA_BUNDLE_PATH))
                .map(|bytes| String::from_utf8_lossy(bytes).to_string())
                .unwrap_or_default();
            for authority in &authorities {
                assert!(
                    bundle.contains(authority.trim_end_matches('\n')),
                    "case {case:?}: the bundle must carry every authority, got {bundle:?}"
                );
            }
            assert_eq!(
                files.get(&file_key(CA_BUNDLE_PATH)),
                files.get(&file_key(CA_BUNDLE_ALTERNATE_PATH)),
                "case {case:?}: both published paths name the same bundle"
            );
            assert_eq!(
                bundle.matches("-----BEGIN CERTIFICATE-----").count(),
                authorities.len(),
                "case {case:?}: the bundle frames one message per authority, got {bundle:?}"
            );
        }
    }

    /// RULE: a file of the store is keyed by its absolute path without the leading separator,
    /// which is how the filesystem a run sees spells a path addressing its root.
    #[test]
    fn a_store_file_is_keyed_by_its_path_under_the_root() {
        for (case, path, expected) in [
            (
                "the bundle",
                CA_BUNDLE_PATH,
                "etc/ssl/certs/ca-certificates.crt",
            ),
            (
                "the other published bundle",
                CA_BUNDLE_ALTERNATE_PATH,
                "etc/pki/tls/certs/ca-bundle.crt",
            ),
            (
                "the directory of locally installed authorities",
                INSTALLED_AUTHORITY_DIRECTORY,
                "usr/local/share/ca-certificates",
            ),
            ("a path already under the root", "etc/hosts", "etc/hosts"),
        ] {
            let key = file_key(path);
            assert_eq!(
                key, expected,
                "case {case:?}: expected {expected:?}, got {key:?}"
            );
        }
    }

    /// RULE: a session's store holds what it was given up to the ceilings this emulator states
    /// for one store, and nothing past them.
    #[test]
    fn the_store_holds_no_more_than_one_session_may() {
        let small = "-----BEGIN CERTIFICATE-----\nAAAA\n-----END CERTIFICATE-----\n".to_string();
        let large = "x".repeat(MAX_INSTALLED_AUTHORITY_BYTES / 2 + 1);

        for (case, given, expected) in [
            ("nothing given", Vec::new(), 0),
            ("one authority", vec![small.clone()], 1),
            (
                "more authorities than one store holds",
                vec![small.clone(); MAX_INSTALLED_AUTHORITIES + 10],
                MAX_INSTALLED_AUTHORITIES,
            ),
            (
                "material larger than one store holds",
                vec![large.clone(), large.clone(), large],
                1,
            ),
        ] {
            let held = within_store_ceilings(given);
            assert_eq!(
                held.len(),
                expected,
                "case {case:?}: expected {expected} installed, got {}",
                held.len()
            );
            assert!(
                held.iter().map(String::len).sum::<usize>() <= MAX_INSTALLED_AUTHORITY_BYTES,
                "case {case:?}: a store holds no more bytes than one session may"
            );
        }
    }
}
