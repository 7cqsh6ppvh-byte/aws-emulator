// SPDX-License-Identifier: CC0-1.0

//! HIBERNATING one instance, and what the start that follows does with the memory image it
//! left behind.
//!
//! # The two kinds of stop
//!
//! "When you hibernate an instance, we signal the operating system to perform hibernation
//! (suspend-to-disk), which saves the contents from the instance memory (RAM) to your Amazon
//! EBS root volume… When you start your instance… the Amazon EBS root volume is restored to
//! its previous state, the RAM contents are reloaded [and] the processes that were previously
//! running on the instance are resumed" (the Amazon EC2 User Guide's "Hibernate your Amazon
//! EC2 instance", which is what `StopInstancesRequest$Hibernate` asks for). A PLAIN stop
//! signals a shutdown instead: the memory is gone, and the start that follows brings a fresh
//! operating system up, so only what the machine had on its STORAGE is still there.
//!
//! So the two stops differ in exactly one thing — whether the instance's RAM survives it — and
//! that is what this module holds: the hibernating stop RECORDS that the image is on the root
//! volume ([`ComAmazonawsEc2Amazonec2State::hibernate_instance_memory`]) and the start SPENDS
//! that record ([`ComAmazonawsEc2Amazonec2State::resume_instance_from_memory_image`]), which is
//! what tells the start whether the guest's operating system comes up again or picks up where
//! it left off.
//!
//! # What the memory IS here
//!
//! An instance's RAM is [`super::InstanceRecord::guest_runtime`]: the servers its guest is
//! listening with and the units it is running, which the programs of that guest start
//! ([`super::guest_services`]). A BOOT replaces it with what the init system brings up again
//! ([`super::guest_services::GuestRuntime::restarted`]) — the enabled units, and nothing a
//! caller started by hand — so a start that boots loses a process exactly as a real plain
//! stop/start does. A resume owes no boot at all: the record is left as the stop found it, so
//! the process the guest was running is running still, the instance's own program does not run
//! a second time, and the guest's uptime goes on being counted from the boot it came up in.
//!
//! Both seams are reached from the two handlers that own those calls (`StopInstances` with
//! `Hibernate`, and `StartInstances`), the way every other pair of writes over one instance is;
//! what the CLOCK owes a stop and a start is unchanged by either — a hibernating stop reaches
//! `stopped` and a resume reaches `running` over the same span as any other
//! ([`ComAmazonawsEc2Amazonec2State::materialize_due_transitions`]), so a caller still observes
//! `stopping` and `pending` on the way.

use super::ComAmazonawsEc2Amazonec2State;

impl ComAmazonawsEc2Amazonec2State {
    /// Record that the instance `instance_id` wrote its memory image to its root volume, which
    /// is what a stop asked to hibernate does.
    ///
    /// Called by `StopInstances` for a stop it is performing with `Hibernate` (that handler
    /// holds the instance to the hibernation prerequisites first, so only an instance enabled
    /// for hibernation ever reaches this), and by nothing else: a plain shutdown discards the
    /// memory, so it records nothing here and the instance's next start boots.
    ///
    /// An id this store holds no instance for records nothing.
    pub fn hibernate_instance_memory(&mut self, instance_id: &str) {
        if let Some(instance) = self.instances.get_mut(instance_id) {
            instance.hibernated = true;
        }
    }

    /// Reload the memory image of the instance `instance_id`, answering whether there was one.
    ///
    /// `true` is "this start RESUMES": the image the hibernating stop wrote is reloaded, so the
    /// instance's guest picks up where it left off and the start owes it no boot. The record is
    /// SPENT here — an image is reloaded once, and the next plain stop of the instance discards
    /// the memory again — so a second start of the same instance boots like any other.
    ///
    /// `false` is "this start BOOTS": the instance's last stop was a plain shutdown, which left
    /// no image on the root volume, or this store holds no such instance at all.
    pub fn resume_instance_from_memory_image(&mut self, instance_id: &str) -> bool {
        let Some(instance) = self.instances.get_mut(instance_id) else {
            return false;
        };
        ::std::mem::take(&mut instance.hibernated)
    }
}
