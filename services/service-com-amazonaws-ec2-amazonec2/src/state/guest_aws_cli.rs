// SPDX-License-Identifier: CC0-1.0

//! The AWS CLI as an instance's guest provides it: the `aws ec2 create-tags` a boot program
//! records what it computed with, performed against this service's own resources as the
//! instance's role.
//!
//! # The rule this module implements
//!
//! An instance's user data is a program, and the universal way such a program reports what it
//! found out about its own machine is to TAG that machine: `aws ec2 create-tags` "adds or
//! overwrites only the specified tags for the specified Amazon EC2 resource or resources"
//! (`CreateTags`), and a client then reads the result through `DescribeInstances` or
//! `DescribeTags`. That is how a boot program's own findings — which ports of another host it
//! could reach, what it installed, whether it finished — become observable to a client at all:
//! the console carries its output, and a tag carries its result in a member a client can filter
//! on.
//!
//! So a guest of this emulator has the CLI, and the tags its program writes land on the
//! resources of this account: the write is the same write `CreateTags` performs, through the
//! one accessor that operation resolves a resource's tags with, under the same per-resource
//! ceiling and charged to the same stored-bytes budget. Nothing is invented: a resource id no
//! resource of the account has takes no tag, and a program of a machine that holds no
//! credential at all makes no call.
//!
//! WHO the call is made as is the instance's role: "an IAM role attached to an instance"
//! (`IamInstanceProfile`) is what a program inside the guest signs with, so a machine with no
//! instance profile associated locates no credential and the command reports exactly that
//! ([`::service_common::aws_s3_cli::NO_CREDENTIAL_LOCATED`]) instead of making a call.
//!
//! # What is real here
//!
//! The line is read by the workspace's ONE reading of that command group
//! ([`::service_common::aws_ec2_cli`]), so no form of it is read differently here than where
//! another service performs it, and a line the CLI would refuse is a command this guest
//! performs nothing of rather than a call with a member of this emulator's choosing.
//!
//! The program is performed inside the bounded, in-process session the guest's own program runs
//! in ([`super::guest_console`]), which is held WHILE this store's guard is held — so the
//! command cannot take that guard to write. It records what it was asked for
//! ([`GuestTagWrites`], the same arrangement the guest's services are recorded through) and the
//! BOOT applies it when the program is over
//! ([`ComAmazonawsEc2Amazonec2State::apply_guest_tag_writes`]), which is also what keeps one
//! program's writes bounded: at most [`MAX_GUEST_TAG_WRITES`] calls of one boot are kept.

/// The OBJECT commands of that same CLI — the `aws s3` transfers and the `aws s3api` object
/// calls a boot program asks for, performed against the account's own object store as the role
/// the instance runs as. A submodule because it is a command GROUP of its own, with its own
/// stores and its own authorization, beside the tag command above; `pub use` keeps every name
/// reachable as `crate::state::<name>`.
pub mod objects;
pub use objects::*;

use ::std::sync::{Arc, Mutex, PoisonError};

use ::service_common::aws_ec2_cli::{requested_tags, RequestedTags};
use ::service_common::aws_s3_cli::{CLI_PROGRAM, NO_CREDENTIAL_LOCATED};
use ::service_common::posix_shell_session::{
    EnvironmentPrograms, ProgramFiles, ProgramInvocation, ProgramOutcome, ProgramStreams,
};

use super::{ComAmazonawsEc2Amazonec2State, MAX_TAGS_PER_RESOURCE};

/// How many `create-tags` calls ONE boot's program may have applied.
///
/// THE EMULATOR's number: the program is caller-supplied text, so what one boot can make this
/// store retain is bounded here, far above the one or two calls a self-reporting program makes.
/// Each call is bounded again by the resources and tags it may name — the CLI's own list
/// parameters — and by the per-resource tag ceiling the write itself applies.
pub const MAX_GUEST_TAG_WRITES: usize = 16;

/// The status the CLI exits with when the call it made succeeded: "0 -- Command was successful"
/// (AWS CLI return codes).
const CALL_SUCCEEDED: i32 = 0;

/// The status it exits with where no credential could be located: "253 -- The system
/// environment or configuration was invalid" (the same return codes), which is what the CLI
/// answers when it has nothing to sign with.
const NO_CREDENTIAL: i32 = 253;

/// What the guest's own programs asked to TAG while one boot ran, in the order they asked.
///
/// Shared with the session performing the program (an `Arc` inside), so the boot reads back what
/// the program asked for once it is over — the same arrangement the services a program started
/// are recorded through ([`super::guest_services::GuestServices`]).
#[derive(Debug, Clone, Default)]
pub struct GuestTagWrites(Arc<Mutex<Vec<RequestedTags>>>);

impl GuestTagWrites {
    /// A fresh record for one boot.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Record one call, up to [`MAX_GUEST_TAG_WRITES`], and answer whether it was recorded.
    fn record(&self, requested: RequestedTags) -> bool {
        let mut held = self.held();
        if held.len() >= MAX_GUEST_TAG_WRITES {
            return false;
        }
        held.push(requested);
        true
    }

    /// The calls the program made, in the order it made them.
    #[must_use]
    pub fn taken(&self) -> Vec<RequestedTags> {
        self.held().clone()
    }

    /// The record under its own guard. A poisoned guard still holds the calls recorded before
    /// the panic, which is what every other shared record of a guest's own run does.
    fn held(&self) -> ::std::sync::MutexGuard<'_, Vec<RequestedTags>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The AWS CLI as one guest provides it, over the credential that machine holds.
#[derive(Debug)]
struct GuestAwsCli {
    /// Whether the machine holds a credential to sign a call with at all: an instance with an
    /// IAM instance profile associated does, and one without locates none.
    holds_credential: bool,
    /// Where the calls it performs are recorded ([`GuestTagWrites`]).
    writes: GuestTagWrites,
}

impl GuestAwsCli {
    /// What one invocation of the CLI answers, or `None` for a line this guest performs nothing
    /// of — another command group, another command, or a line the CLI itself would refuse.
    fn performed(&self, arguments: &[String]) -> Option<ProgramStreams> {
        let requested = requested_tags(arguments)?;
        if !self.holds_credential {
            return Some(ProgramStreams {
                status: NO_CREDENTIAL,
                output: Vec::new(),
                errors: vec![NO_CREDENTIAL_LOCATED.to_string()],
            });
        }
        if !self.writes.record(requested) {
            // Past what one boot may apply: the call was not made, so the command reports it
            // could not be rather than claiming a write that never lands.
            return Some(ProgramStreams {
                status: NO_CREDENTIAL,
                output: Vec::new(),
                errors: vec![format!(
                    "this boot has already made {MAX_GUEST_TAG_WRITES} calls"
                )],
            });
        }
        // `CreateTags` answers an empty response, so the CLI prints nothing at all.
        Some(ProgramStreams {
            status: CALL_SUCCEEDED,
            output: Vec::new(),
            errors: Vec::new(),
        })
    }
}

impl EnvironmentPrograms for GuestAwsCli {
    fn run(
        &self,
        name: &str,
        arguments: &[String],
        _files: &mut dyn ProgramFiles,
    ) -> Option<ProgramOutcome> {
        if name != CLI_PROGRAM {
            return None;
        }
        self.performed(arguments).map(|streams| ProgramOutcome {
            status: streams.status,
            output: streams.output,
        })
    }

    fn run_invocation(
        &self,
        invocation: &ProgramInvocation<'_>,
        _files: &mut dyn ProgramFiles,
    ) -> Option<ProgramStreams> {
        if invocation.name != CLI_PROGRAM {
            return None;
        }
        self.performed(invocation.arguments)
    }
}

/// The AWS CLI a guest holding `holds_credential` provides, recording its calls in `writes`.
#[must_use]
pub fn cli_programs(
    holds_credential: bool,
    writes: &GuestTagWrites,
) -> Box<dyn EnvironmentPrograms> {
    Box::new(GuestAwsCli {
        holds_credential,
        writes: writes.clone(),
    })
}

impl ComAmazonawsEc2Amazonec2State {
    /// Apply the tag calls a boot's own program made ([`GuestTagWrites::taken`]).
    ///
    /// The write is the one `CreateTags` performs, through the same accessor that operation
    /// resolves a resource's tags with: "when you specify an existing tag key, the value is
    /// overwritten with the new value", and a resource that would carry more than
    /// [`MAX_TAGS_PER_RESOURCE`] tags takes none of them — the ceiling that operation applies.
    /// A resource id no resource of this account has takes nothing, exactly as a call naming one
    /// writes nothing to it.
    pub fn apply_guest_tag_writes(&mut self, made: &[RequestedTags]) {
        for call in made {
            let updates = call.tags.clone();
            if updates.is_empty() {
                continue;
            }
            for resource_id in &call.resources {
                let Some(tags) = self.resource_tags_mut(resource_id) else {
                    continue;
                };
                let mut merged = tags.pairs();
                for (key, value) in &updates {
                    merged.insert(key.clone(), value.clone());
                }
                if merged.len() > MAX_TAGS_PER_RESOURCE {
                    continue;
                }
                if let Some(mut tags) = self.resource_tags_mut(resource_id) {
                    tags.set(&updates);
                }
            }
        }
    }

    /// Whether the instance `instance_id` names holds a credential a program inside its guest
    /// can sign a call with: one with an IAM instance profile associated does.
    #[must_use]
    pub fn instance_guest_holds_credential(&self, instance_id: &str) -> bool {
        self.iam_instance_profile_association_by_instance
            .contains_key(instance_id)
    }
}
