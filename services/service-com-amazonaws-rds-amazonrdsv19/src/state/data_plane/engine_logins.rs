// SPDX-License-Identifier: CC0-1.0

//! The CREDENTIALS of the database users a session created, which is what admits their
//! logins.
//!
//! Both engines let a session create database users of its own with a password of their own —
//! `CREATE USER '<user>'@'<host>' IDENTIFIED BY '<password>'` on MySQL,
//! `CREATE ROLE <role> LOGIN PASSWORD '<password>'` on PostgreSQL — and that is the normal way
//! an application reaches an Amazon RDS database: the master account is "the owner of the
//! database" from which the application's own, least-privileged users are created (Amazon RDS
//! User Guide, "Master user account privileges"). A login as such a user has to be ADMITTED,
//! which is what this holds the credential for.
//!
//! What is stored is what a server needs to RECOGNISE the password again and nothing else: the
//! same digests the master user's password is kept as ([`super::wire_session::
//! MasterPasswordHash`]) — a password-salted SHA-256 for the cleartext the PostgreSQL wire
//! carries, and `SHA1(SHA1(password))` for the MySQL challenge-response handshake, which is the
//! only form that handshake can be checked against. The password itself is never stored and
//! never reported, and the digests are reachable only from the login path: no statement of
//! either wire reads them, which is why they live here and not in a catalog table a session
//! can select.
//!
//! The credentials belong to the ENGINE rather than to one of its databases, which is what both
//! families do: a MySQL account is the server's ("a MySQL account is defined in terms of a user
//! name and … host"), and a PostgreSQL role is "valid for all databases in the cluster".

use std::collections::BTreeMap;
use std::sync::{Mutex, PoisonError};

use super::sql_engine::{EngineError, EngineErrorKind};
use super::wire_session::{MasterPasswordHash, PasswordProof};

/// How many database users one engine holds a credential for.
///
/// The emulator's own bound, and the same order as the account catalog's own ceiling: a client
/// chooses the users, so what is held is bounded rather than growing with whatever a session
/// creates.
const MAX_LOGINS: usize = 256;

/// The credentials the database users of one engine authenticate with, by user name.
#[derive(Debug, Default)]
pub struct LoginStore {
    held: Mutex<BTreeMap<String, MasterPasswordHash>>,
}

impl LoginStore {
    /// Record that `user` authenticates with `password` from now on, which is what a
    /// `CREATE USER` / `CREATE ROLE` that names one does — and what a statement that changes
    /// it does too, since a user has one password at a time.
    pub fn set(&self, user: &str, password: &str) -> Result<(), EngineError> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let key = user.to_string();
        if !held.contains_key(&key) && held.len() >= MAX_LOGINS {
            return Err(EngineError::new(
                EngineErrorKind::LimitExceeded,
                format!("this endpoint holds a password for at most {MAX_LOGINS} database users"),
            ));
        }
        held.insert(key, MasterPasswordHash::new(user, password));
        Ok(())
    }

    /// Forget `user`'s credential, which is what dropping that user does: nothing authenticates
    /// as it afterwards.
    pub fn forget(&self, user: &str) {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(user);
    }

    /// Whether this engine holds a credential for `user` at all, which is what makes a login as
    /// that user one a password can admit.
    #[must_use]
    pub fn holds(&self, user: &str) -> bool {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(user)
    }

    /// Whether `proof` is `user`'s own password, as the wire the login arrived on proves one.
    ///
    /// A READ, and nothing else: a login that is not admitted leaves nothing behind.
    #[must_use]
    pub fn admits(&self, user: &str, proof: &PasswordProof<'_>) -> bool {
        let held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(stored) = held.get(user) else {
            return false;
        };
        match proof {
            PasswordProof::Cleartext(password) => stored.accepts_cleartext(user, password),
            PasswordProof::MysqlNative { nonce, response } => {
                stored.accepts_mysql_native(nonce, response)
            }
            // A login that presented nothing authenticates as nothing.
            PasswordProof::None => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a user's own password admits a login as that user and nothing else does — not
    /// another user's password, not another password of that user, and not a login as a user
    /// the engine holds no credential for.
    #[test]
    fn a_users_own_password_is_what_admits_a_login_as_that_user() {
        let logins = LoginStore::default();
        logins
            .set("app", "app-Secret-1")
            .expect("the credential is recorded");
        logins
            .set("other", "other-Secret-2")
            .expect("the credential is recorded");
        // (case, user, password, admitted)
        let rows: &[(&str, &str, &str, bool)] = &[
            ("the user's own password", "app", "app-Secret-1", true),
            ("the other user's own password", "other", "other-Secret-2", true),
            ("another user's password", "app", "other-Secret-2", false),
            ("a password nobody has", "app", "guessed", false),
            ("the empty password", "app", "", false),
            ("a user with no credential", "nobody", "app-Secret-1", false),
        ];
        for (case, user, password, expected) in rows {
            let actual = logins.admits(user, &PasswordProof::Cleartext(password));
            assert_eq!(
                actual, *expected,
                "case {case:?}: expected admitted={expected}, got {actual}"
            );
        }
        // A login that presented nothing is admitted for nobody.
        assert!(
            !logins.admits("app", &PasswordProof::None),
            "a login with no password at all is admitted for nobody"
        );
        // ... and a user whose credential was forgotten authenticates no longer.
        logins.forget("app");
        assert!(
            !logins.holds("app") && !logins.admits("app", &PasswordProof::Cleartext("app-Secret-1")),
            "a forgotten credential admits nothing"
        );
        assert!(
            logins.holds("other"),
            "and the other user's credential is left exactly as it was"
        );
    }

    /// RULE: changing a user's password replaces it — the old one admits nothing afterwards.
    #[test]
    fn changing_a_password_replaces_it() {
        let logins = LoginStore::default();
        logins.set("app", "first-Secret-1").expect("recorded");
        logins.set("app", "second-Secret-2").expect("recorded");
        assert!(
            logins.admits("app", &PasswordProof::Cleartext("second-Secret-2")),
            "the password set last admits the login"
        );
        assert!(
            !logins.admits("app", &PasswordProof::Cleartext("first-Secret-1")),
            "the password it replaced admits nothing"
        );
    }

    /// RULE: what is held is bounded, so a session that keeps creating users is refused past
    /// the bound rather than growing the store without limit — and a user already held may
    /// still have its password changed.
    #[test]
    fn what_is_held_is_bounded() {
        let logins = LoginStore::default();
        for index in 0..MAX_LOGINS {
            logins
                .set(&format!("app{index}"), "a-Secret-1")
                .unwrap_or_else(|error| panic!("user {index} must be recorded: {error:?}"));
        }
        let refusal = logins
            .set("one-too-many", "a-Secret-1")
            .expect_err("the store is full");
        assert_eq!(
            refusal.kind,
            EngineErrorKind::LimitExceeded,
            "expected the endpoint's own limit, got {refusal:?}"
        );
        logins
            .set("app0", "another-Secret-2")
            .expect("a user already held may still change its password");
    }
}
