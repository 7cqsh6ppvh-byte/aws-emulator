// SPDX-License-Identifier: CC0-1.0

//! The SSH public keys PUSHED AT one instance for its own guest to serve.
//!
//! # Why they live here
//!
//! A key pushed at an instance becomes a fact OF THAT INSTANCE: it is published to the
//! machine, and the way a program inside the guest learns of it is the instance's own
//! metadata service ([`super::guest_metadata`]), which answers off this store. The service
//! that MODELS the push holds no machine — it has no guest, no metadata service and no
//! storage — so a key it only recorded for itself would be a key no program of the instance
//! could ever read. The push therefore writes it HERE, the way an agent that reaches into a
//! guest writes the files it puts there ([`super::guest_commands`]), and the one thing the
//! guest reads is this record.
//!
//! # What is real here
//!
//! The key material is the pushed bytes, kept verbatim, under the OS user it was pushed for
//! and with the instant it stops being usable — both supplied by the service that MODELS the
//! push, which is where the 60-second lifetime it stays for is stated, so there is one reading
//! of that lifetime rather than a second copy here. Nothing is invented for an instance
//! nothing was pushed at: such a machine publishes no key at all, which is what its metadata
//! service answers for a category it has no value for. A key is dropped once its lifetime has
//! run out, so what the guest can read is only what is still active — the same reading the
//! service that accepted the push answers its own callers with.

use ::std::time::SystemTime;

use super::ComAmazonawsEc2Amazonec2State;

/// How many active keys one instance keeps.
///
/// The bound on what caller-supplied pushes can make an instance's record hold. Several keys
/// can be active at once — a push names the OS user it is for, and one user may be pushed a
/// key while another user's is still good — so this is a count rather than one key per
/// machine; a push past it drops the one that was pushed longest ago, which has the least of
/// its lifetime left. The EMULATOR's own number, well above any client's use of a 60-second
/// credential and far below what would cost this process anything noticeable.
pub const MAX_MANAGED_SSH_KEYS: usize = 16;

/// One key pushed at an instance, for the guest's own metadata service to publish.
#[derive(Debug, Clone)]
pub struct ManagedSshKey {
    /// The OS user the key authenticates, as the push named it.
    pub os_user: String,
    /// The public key material exactly as the push carried it.
    pub public_key: String,
    /// When the push was served.
    pub pushed_at: SystemTime,
    /// `pushed_at` plus the lifetime the pushing service applies; from this instant the key is
    /// gone.
    pub expires_at: SystemTime,
}

impl ManagedSshKey {
    /// Whether the key is still usable at `now`, which is the only form in which one is
    /// published to the guest.
    #[must_use]
    pub fn active_at(&self, now: SystemTime) -> bool {
        now < self.expires_at
    }
}

impl ComAmazonawsEc2Amazonec2State {
    /// Push `public_key` at the instance `instance_id` names, for the OS user `os_user`, as
    /// pushed at `pushed_at` and usable until `expires_at` — and answer whether this store
    /// holds that instance at all.
    ///
    /// Both instants come from the service that models the push, which is where how long a
    /// pushed key stays is stated; this store keeps what it was told rather than a second
    /// reading of that rule.
    ///
    /// Replaces whatever key that user had on the machine — a push "for the specified user"
    /// is the key that user authenticates with, not one more of them — so the machine
    /// publishes the key that was pushed last. Keys whose lifetime has run out are dropped at
    /// the same time, so nothing accumulates on a machine that is pushed keys over and over;
    /// they are dropped as of `pushed_at`, which a push states as the instant it was served
    /// at (a suite that dates a push into the past therefore prunes against that past
    /// instant, which is the instant its own row is about).
    pub fn push_managed_ssh_key(
        &mut self,
        instance_id: &str,
        os_user: &str,
        public_key: &str,
        pushed_at: SystemTime,
        expires_at: SystemTime,
    ) -> bool {
        let Some(instance) = self.instances.get_mut(instance_id) else {
            return false;
        };
        let keys = &mut instance.managed_ssh_keys;
        keys.retain(|held| held.os_user != os_user && held.active_at(pushed_at));
        keys.push(ManagedSshKey {
            os_user: os_user.to_string(),
            public_key: public_key.to_string(),
            pushed_at,
            expires_at,
        });
        // The oldest push has the least of its lifetime left, so that is the one a machine at
        // its ceiling gives up.
        while keys.len() > MAX_MANAGED_SSH_KEYS {
            keys.remove(0);
        }
        true
    }
}

/// The key material those keys publish for `os_user`, most recently pushed first.
///
/// The ONE reading of "which keys does this user have on this machine", so the metadata
/// service's listing of the users and its answer for one user cannot disagree.
#[must_use]
pub fn keys_of_user(keys: &[ManagedSshKey], os_user: &str, now: SystemTime) -> Vec<String> {
    keys.iter()
        .rev()
        .filter(|key| key.os_user == os_user && key.active_at(now))
        .map(|key| key.public_key.clone())
        .collect()
}

/// The OS users those keys are active for at `now`, in the order their keys were pushed,
/// each named once.
#[must_use]
pub fn users_with_keys(keys: &[ManagedSshKey], now: SystemTime) -> Vec<String> {
    let mut users: Vec<String> = Vec::new();
    for key in keys.iter().filter(|key| key.active_at(now)) {
        if !users.contains(&key.os_user) {
            users.push(key.os_user.clone());
        }
    }
    users
}

#[cfg(test)]
mod tests {
    use ::std::time::Duration;

    use super::*;

    /// The span the service that models the push keeps a pushed key usable for ("the key
    /// remains for 60 seconds", `SendSSHPublicKey`), which that service supplies with every
    /// push — stated here so the rows below can read either side of it.
    const LIFETIME: Duration = Duration::from_secs(60);

    /// One key pushed `ago` before `now`, for `os_user`.
    fn pushed(os_user: &str, public_key: &str, now: SystemTime, ago: Duration) -> ManagedSshKey {
        let pushed_at = now - ago;
        ManagedSshKey {
            os_user: os_user.to_string(),
            public_key: public_key.to_string(),
            pushed_at,
            expires_at: pushed_at + LIFETIME,
        }
    }

    /// An instant well inside the representable range, so a row may read either side of it.
    fn an_instant() -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000)
    }

    /// A key is published to the guest while its lifetime holds and not after it: the bound is
    /// the pushed key's own lifetime, read on each side of it.
    #[test]
    fn a_key_is_published_until_its_lifetime_has_run_out() {
        let now = an_instant();
        let rows = [
            ("just pushed", Duration::ZERO, true),
            ("half its lifetime ago", LIFETIME / 2, true),
            (
                "a millisecond before it runs out",
                LIFETIME - Duration::from_millis(1),
                true,
            ),
            ("exactly when it runs out", LIFETIME, false),
            (
                "a second after it ran out",
                LIFETIME + Duration::from_secs(1),
                false,
            ),
        ];
        for (case, ago, expected) in rows {
            let key = pushed("ec2-user", "ssh-ed25519 AAAA", now, ago);
            let active = key.active_at(now);
            assert_eq!(
                active, expected,
                "case {case:?}: expected active_at {expected}, got {active}"
            );
        }
    }

    /// The published readings walk the same set: one user's keys are its own, newest first,
    /// and a user whose key has run out is named by neither.
    #[test]
    fn the_published_readings_name_only_the_active_keys_of_each_user() {
        let now = an_instant();
        let keys = vec![
            pushed(
                "expired-user",
                "ssh-rsa EXPIRED",
                now,
                LIFETIME + Duration::from_secs(5),
            ),
            pushed("ec2-user", "ssh-ed25519 FIRST", now, Duration::from_secs(20)),
            pushed("ec2-user", "ssh-ed25519 SECOND", now, Duration::from_secs(5)),
            pushed("other-user", "ssh-ed25519 OTHER", now, Duration::from_secs(1)),
        ];
        let users = users_with_keys(&keys, now);
        let expected_users = vec!["ec2-user".to_string(), "other-user".to_string()];
        assert_eq!(
            users, expected_users,
            "case {case:?}: expected {expected_users:?}, got {users:?}",
            case = "the users with an active key"
        );
        let rows = [
            (
                "both of one user's keys, newest first",
                "ec2-user",
                vec!["ssh-ed25519 SECOND", "ssh-ed25519 FIRST"],
            ),
            (
                "another user's own key",
                "other-user",
                vec!["ssh-ed25519 OTHER"],
            ),
            ("a user whose key ran out", "expired-user", vec![]),
            ("a user nothing was pushed for", "nobody", vec![]),
        ];
        for (case, os_user, expected) in rows {
            let published = keys_of_user(&keys, os_user, now);
            let expected: Vec<String> = expected.into_iter().map(str::to_string).collect();
            assert_eq!(
                published, expected,
                "case {case:?}: expected {expected:?}, got {published:?}"
            );
        }
    }
}
