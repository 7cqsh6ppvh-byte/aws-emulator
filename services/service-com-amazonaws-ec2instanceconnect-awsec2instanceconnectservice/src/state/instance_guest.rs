// SPDX-License-Identifier: CC0-1.0

//! Putting a pushed key ON the machine it was pushed at.
//!
//! A push "pushes an SSH public key TO the specified EC2 instance for use by the specified
//! user" (`SendSSHPublicKey`): the key is not only accepted, it lands on the machine, where a
//! program inside the guest reads it — the authorized-keys command the SSH daemon runs asks
//! the instance's own metadata service for the keys its user currently has. The machine, its
//! guest and that metadata service are Amazon EC2's, and this service holds none of them: no
//! operation it models launches an instance, boots a guest or serves a metadata category. So
//! the key is written into the instance's OWN record, through the accessor Amazon EC2
//! publishes for its store, and the one thing a program of the guest reads is that record —
//! exactly as the agent that reaches into a guest to run a command writes the files it leaves
//! there.
//!
//! Nothing here decides a push: whether the instance exists, what state it is in and whether
//! the caller may push at it are already settled before this is reached ([`super::ec2`],
//! [`super::authorization`]). An emulator with no Amazon EC2 mounted holds no machine for the
//! id at all, so there is nothing to put the key on and nothing is written — the same reading
//! every other hop into another service takes when that service cannot be reached.

use ::service_com_amazonaws_ec2_amazonec2::state as ec2_store;

/// Put `public_key` on the machine the instance `instance_id` names, for the OS user
/// `os_user`, and answer whether it landed there.
///
/// `false` is "no machine of this emulator holds that id": an emulator with no Amazon EC2
/// mounted, and an id its store holds no instance under. The push itself is still served —
/// what it was served against was decided by the owner of the instance before this is
/// reached — so this answer is reported to nobody and only says whether a program of the
/// guest can now read the key.
///
/// How long the key stays is THIS service's rule ([`super::PUSHED_KEY_TTL`], "the key remains
/// for 60 seconds"), so the instant it runs out is supplied here rather than read a second
/// time by the store that publishes it.
pub fn put_on_instance<Eng: ::std::marker::Send + ::std::marker::Sync + 'static>(
    engine: &Eng,
    instance_id: &str,
    os_user: &str,
    public_key: &str,
) -> bool {
    let Some(state) = ec2_store::service_state(engine) else {
        ::tracing::debug!(
            %instance_id,
            "no Amazon EC2 is mounted, so a pushed key has no machine to be published on"
        );
        return false;
    };
    let now = ::std::time::SystemTime::now();
    let mut store = state.lock();
    store.push_managed_ssh_key(
        instance_id,
        os_user,
        public_key,
        now,
        now + super::PUSHED_KEY_TTL,
    )
}
