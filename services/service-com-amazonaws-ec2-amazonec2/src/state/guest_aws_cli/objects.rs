// SPDX-License-Identifier: CC0-1.0

//! The OBJECT commands of the AWS CLI an instance's guest provides: the `aws s3` transfers and
//! the `aws s3api` object calls a boot program asks for, really performed against the account's
//! own object store as the role the instance runs as.
//!
//! # The rule this module implements
//!
//! An instance's user data is a PROGRAM, and the universal shape of a boot program that reports
//! what the machine is, or ships what it produced, is a line that invokes the command line the
//! image ships ("the AWS CLI is preinstalled on Amazon Linux 2023", Amazon Linux 2023 User
//! Guide):
//!
//! ```text
//! #!/bin/bash
//! curl -s http://169.254.169.254/latest/meta-data/instance-id > /tmp/id
//! aws s3 cp /tmp/id s3://example/boot/id
//! ```
//!
//! A guest that provides no such program answers that line the way a shell answers a utility it
//! could not find: the WRITE the instance was launched to make never happens, and a client that
//! waits for the object the machine was supposed to leave behind waits for ever while every API
//! call it made reports success. So a guest of this emulator has those commands, and what they
//! ask for really happens: the object a boot program writes is the object a later `GetObject` of
//! that bucket reads, and a call the permissions in force do not allow is refused rather than
//! reported as a write that landed.
//!
//! WHO the call is made by is the instance's own role: "applications on the instance retrieve the
//! security credentials provided by the role from the instance metadata" (Amazon EC2 User Guide,
//! *Use an IAM role to grant permissions to applications running on Amazon EC2 instances*), so a
//! call out of the guest is made by the role the instance profile carries, and a machine that
//! runs as no profile locates no credential at all and says exactly that
//! ([`NO_CREDENTIAL_LOCATED`], which is what the CLI reports when it can locate none).
//!
//! # What is real here, and what it reuses
//!
//! * WHAT one command line asks for is the workspace's one reading of that program
//!   ([`::service_common::aws_s3_cli`]) — the same reading every other service that runs a
//!   caller-supplied command line takes — so no form of it is read differently here, and a line
//!   the CLI itself would refuse is a command this guest performs nothing of rather than a call
//!   with a member of this emulator's choosing.
//! * WHERE the object goes is the account's own object store, reached through the register the
//!   service that OWNS objects records itself in
//!   ([`::service_common::guest_object_store`]): that service performs the call over its own
//!   bucket map, so the object carries the bucket's own default encryption, counts against that
//!   store's own budgets and is read back by Amazon S3's own operations, and a call it will not
//!   perform is reported in ITS words. Nothing is minted here and no second copy of an object is
//!   kept.
//! * WHETHER the call is allowed is decided by exactly the documents Amazon S3 would decide it
//!   by, through the workspace's ONE reading of that question
//!   ([`::service_common::s3_object_authorization`], which every service that acts on an object
//!   store under a role decides by): the identity-based policies in force on the role, as the
//!   service that HOLDS them records them
//!   ([`iam::ComAmazonawsIamAwsidentitymanagementv20100508State::principal_policies`]), weighed
//!   with the destination bucket's own policy the way IAM weighs the two within one account —
//!   an explicit `Deny` from either side refuses, an `Allow` from either grants, and a question
//!   nothing was established about leaves the bucket's own policy as the only thing in force.
//!   What this module adds is where the role's documents are READ: off the store that holds
//!   them, because the boot that makes the call is performed under this service's own guard and
//!   has no request of its own to ask over.
//!
//! # Where it runs, and what it locks
//!
//! The boot's program is performed with this service's own store guard held
//! ([`super::super::guest_console`]), so these commands are performed SYNCHRONOUSLY: the
//! instance store's guard is held throughout, and the object store's and IAM's are each taken by
//! the component that owns them, for one read or one write, and released before the next. Nothing
//! of either reaches this service at all, so the one order is the only order.
//!
//! Nothing here starts a process, opens a socket or touches a host path, and nothing of a
//! credential reaches the session: the role is resolved by host code and the guest's program is
//! handed the OUTCOME of the call and nothing else.

use ::service_com_amazonaws_iam_awsidentitymanagementv20100508::state as iam;
use ::service_common::aws_s3_cli::{
    self as cli, ApiOperation, Location, ObjectAddress, Requested, API_COMMAND_ERROR,
    API_SERVICE_ERROR, CLI_PROGRAM, NO_CREDENTIAL_LOCATED, TRANSFER_FAILED, TRANSFER_SUCCEEDED,
};
use ::service_common::guest_object_store::{
    object_arn, GuestObjectStores, HeldObject, ObjectCallRefused, ReadObject,
};
use ::service_common::iam_authorization::{iam_action, identity_decision, Request};
use ::service_common::posix_shell_session::{
    EnvironmentPrograms, ProgramFiles, ProgramInvocation, ProgramOutcome, ProgramStreams,
};
use ::service_common::s3_object_authorization as authorization;

use super::super::ComAmazonawsEc2Amazonec2State;

/// How many bytes ONE object command of a guest carries.
///
/// NOT an AWS limit — a single `PutObject` carries five gibibytes — but the bytes are held in
/// this process while the command is performed, so it has a ceiling. The ceiling is the
/// MACHINE's own: the other end of every transfer such a command makes is a file of that
/// machine's storage, so what one carries is what that storage holds
/// ([`super::super::MAX_GUEST_FILE_BYTES`]) and nothing smaller.
pub const MAX_GUEST_OBJECT_BYTES: usize = super::super::MAX_GUEST_FILE_BYTES;

/// The namespace the actions these commands are judged under live in: Amazon S3's own
/// (`s3:PutObject`), built into an action name through the shared derivation of one
/// ([`iam_action`]) rather than spelled out here.
const OBJECT_ACTION_NAMESPACE: &str = "s3";

/// The IAM action the object WRITE of a `put-object` or an upload is judged under.
const PUT_OBJECT_OPERATION: &str = "PutObject";

/// The action an object READ is judged under. A `head-object` is judged under it too: "you need
/// the relevant read object (or version) permission for this operation" (`HeadObject`).
const GET_OBJECT_OPERATION: &str = "GetObject";

/// The action an object DELETE is judged under.
const DELETE_OBJECT_OPERATION: &str = "DeleteObject";

/// WHO one guest's object calls are made by: the role the instance profile carries.
#[derive(Debug, Clone)]
pub struct GuestObjectCaller {
    /// The role's own ARN, as IAM holds the role the instance's profile carries.
    pub role_arn: String,
    /// The SESSION of that role the calls are really made under, named for the instance — the
    /// identity the mint of the machine's own credentials names
    /// ([`::service_common::iam_role::assumed_role_session_arn`]), so a bucket policy written
    /// about either spelling names this caller.
    pub session_arn: String,
}

/// The components a guest's own object commands reach, as the engine holds them.
///
/// Held BESIDE the instance store rather than resolved when the call is made, because the boot
/// that runs an instance's user-data program is owed to the CLOCK: it is materialised under this
/// service's own guard, by a pass that holds no engine of its own, so what its program can reach
/// is attached by the paths that make a boot owed
/// ([`ComAmazonawsEc2Amazonec2State::attach_guest_object_stores`]).
#[derive(Clone)]
pub struct GuestObjectEnvironment {
    /// The account's own object store, as the service that owns objects registered it.
    objects: GuestObjectStores,
    /// The account's IAM records, which say what the instance's role may do — `None` on an
    /// engine carrying none, where nothing is established about any role.
    iam: Option<
        ::engine::ServiceState<
            ::service_com_amazonaws_iam_awsidentitymanagementv20100508::ComAmazonawsIamAwsidentitymanagementv20100508State,
        >,
    >,
}

/// Names what it holds and nothing of their contents, so no object and no policy document can
/// reach a log through a debug form of this type or of anything holding one.
impl ::std::fmt::Debug for GuestObjectEnvironment {
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        formatter
            .debug_struct("GuestObjectEnvironment")
            .field("objects", &self.objects)
            .field("iam", &self.iam.is_some())
            .finish()
    }
}

impl GuestObjectEnvironment {
    /// What `engine` holds, or `None` on an engine that vends no object-store register at all —
    /// a guest whose object commands then reach nothing, rather than reporting a write with
    /// nowhere to land.
    #[must_use]
    pub fn of<Eng: Send + Sync + 'static>(engine: &Eng) -> Option<Self> {
        Some(Self {
            objects: GuestObjectStores::of(engine)?,
            iam: iam::service_state(engine),
        })
    }
}

/// Everything ONE boot's programs need to make an object call: what they reach, and who the
/// calls are made by — the caller being `None` for a machine that runs as no role, whose
/// commands then locate no credential.
#[derive(Debug, Clone)]
pub struct GuestObjectAccess {
    environment: GuestObjectEnvironment,
    caller: Option<GuestObjectCaller>,
}

/// The object commands a guest holding `access` provides, as the programs its environment
/// provides.
#[must_use]
pub fn object_programs(access: &GuestObjectAccess) -> Box<dyn EnvironmentPrograms> {
    Box::new(GuestObjectCli {
        access: access.clone(),
    })
}

impl ComAmazonawsEc2Amazonec2State {
    /// Attach what a guest's own object commands reach ([`GuestObjectEnvironment`]), unless this
    /// store already holds it.
    ///
    /// Called by the paths that make a boot owed, which hold the engine
    /// ([`super::super::drive_guest_boots`]): the boot itself is materialised later, by a pass
    /// that holds none, so what its program can reach has to be here before it runs.
    pub fn attach_guest_object_stores<Eng: Send + Sync + 'static>(&mut self, engine: &Eng) {
        if self.guest_object_stores.is_some() {
            return;
        }
        self.guest_object_stores = GuestObjectEnvironment::of(engine);
    }

    /// What the guest of the instance `instance_id` names reaches of the account's object store,
    /// and who its calls are made by — `None` until that environment is attached.
    #[must_use]
    pub fn guest_object_access(&self, instance_id: &str) -> Option<GuestObjectAccess> {
        let environment = self.guest_object_stores.clone()?;
        let caller = self.guest_object_caller(&environment, instance_id);
        Some(GuestObjectAccess {
            environment,
            caller,
        })
    }

    /// The role the instance `instance_id` RUNS AS, as the guest's own calls present it —
    /// `None` for an instance that runs as no instance profile, one whose profile the account's
    /// IAM records hold nothing for, and one whose profile carries no role.
    ///
    /// The profile is the association this store holds over the instance
    /// ([`Self::iam_instance_profile_of_instance`]) and the ROLE it carries is IAM's own record,
    /// read the way every other consumer of that fact reads it
    /// ([`super::super::instance_profile_role`]) — so the role a program inside the guest signs
    /// with is the role the machine's own metadata publishes.
    fn guest_object_caller(
        &self,
        environment: &GuestObjectEnvironment,
        instance_id: &str,
    ) -> Option<GuestObjectCaller> {
        let profile_arn = self
            .iam_instance_profile_of_instance(instance_id)
            .and_then(|profile| profile.arn)?;
        let name = ::service_common::iam_role::instance_profile_name(&profile_arn)?.to_string();
        let role_arn = environment
            .iam
            .as_ref()?
            .lock()
            .instance_profile_report(&iam::name_key(&name))?
            .roles
            .first()?
            .arn
            .clone();
        Some(GuestObjectCaller {
            session_arn: ::service_common::iam_role::assumed_role_session_arn(
                &role_arn,
                instance_id,
            ),
            role_arn,
        })
    }
}

/// The object commands one guest provides, over what that machine reaches and the role it runs
/// as.
#[derive(Debug)]
struct GuestObjectCli {
    access: GuestObjectAccess,
}

impl EnvironmentPrograms for GuestObjectCli {
    fn run(
        &self,
        name: &str,
        arguments: &[String],
        files: &mut dyn ProgramFiles,
    ) -> Option<ProgramOutcome> {
        let invocation = ProgramInvocation {
            name,
            arguments,
            standard_input: None,
            working_directory: "",
            environment: &::std::collections::BTreeMap::new(),
        };
        self.run_invocation(&invocation, files)
            .map(|streams| ProgramOutcome {
                status: streams.status,
                output: streams.output,
            })
    }

    fn run_invocation(
        &self,
        invocation: &ProgramInvocation<'_>,
        files: &mut dyn ProgramFiles,
    ) -> Option<ProgramStreams> {
        // A program named by its absolute path is the same program, as a shell resolving a name
        // on `PATH` finds.
        let name = invocation
            .name
            .rsplit('/')
            .next()
            .unwrap_or(invocation.name);
        if name != CLI_PROGRAM {
            return None;
        }
        if let Some(call) = cli::requested_api(invocation.arguments) {
            return Some(self.performed_api(&call.operation, files));
        }
        // Every other invocation of this program — another command group, another command of
        // these groups, a form they do not take — is one this guest performs nothing of, which
        // the session reports as a command it could not run.
        let requested = cli::requested(invocation.arguments)?;
        Some(self.performed_transfer(&requested, invocation.standard_input, files))
    }
}

impl GuestObjectCli {
    /// Perform one LOW-LEVEL call (`aws s3api …`) and answer what the CLI reports for it: the
    /// response document on standard output, or the refusal on standard error with the status a
    /// refusal gives the command ([`API_SERVICE_ERROR`]).
    fn performed_api(
        &self,
        operation: &ApiOperation,
        files: &mut dyn ProgramFiles,
    ) -> ProgramStreams {
        let answered = match operation {
            ApiOperation::PutObject {
                target,
                body,
                content_type,
            } => {
                // The bytes the write carries are the file the command names — the file itself,
                // whatever is in it, because a file of a machine's storage is BYTES; an
                // invocation naming none writes an empty object, which is what that form does.
                let contents = match body {
                    Some(path) => match files.read_bytes(path) {
                        Some(held) => held,
                        // A local path that is not there is the CLI's own failure, in the words
                        // it words a path it was pointed at and could not read.
                        None => {
                            return failed(
                                API_COMMAND_ERROR,
                                &format!("The user-provided path {path} does not exist."),
                            )
                        }
                    },
                    None => Vec::new(),
                };
                self.put(target, &contents, content_type.as_deref())
                    .map(|held| cli::printed_document(&[("ETag", Some(held.etag))]))
            }
            ApiOperation::GetObject { source, outfile } => match self.get(source) {
                Ok(read) => {
                    // The bytes go to the local path the command named, and the document the CLI
                    // prints is what the service answered about the object.
                    if files.write_bytes(outfile, &read.contents) {
                        Ok(printed_members(&read.held))
                    } else {
                        return failed(
                            API_COMMAND_ERROR,
                            &format!("The file {outfile} was not written."),
                        );
                    }
                }
                Err(detail) => Err(detail),
            },
            ApiOperation::HeadObject { target } => {
                self.head(target).map(|held| printed_members(&held))
            }
            ApiOperation::DeleteObject { target } => self.delete(target).map(|()| String::new()),
        };
        match answered {
            Ok(document) => ProgramStreams {
                status: TRANSFER_SUCCEEDED,
                output: lines(&document),
                errors: Vec::new(),
            },
            Err(detail) => failed(API_SERVICE_ERROR, &detail),
        }
    }

    /// Perform one asked-for TRANSFER (`aws s3 cp|mv|rm …`) and answer what the CLI reports for
    /// it.
    fn performed_transfer(
        &self,
        requested: &Requested,
        standard_input: Option<&str>,
        files: &mut dyn ProgramFiles,
    ) -> ProgramStreams {
        let word = requested.reported_word();
        let shown = requested.shown();
        match self.transferred(requested, standard_input, files) {
            // A download to the command's own standard OUTPUT writes the object's bytes there and
            // nothing else: they are what the stage after it reads.
            Ok(Some(text)) => ProgramStreams {
                status: TRANSFER_SUCCEEDED,
                output: lines(&text),
                errors: Vec::new(),
            },
            Ok(None) => ProgramStreams {
                status: TRANSFER_SUCCEEDED,
                output: vec![format!("{word}: {shown}")],
                errors: Vec::new(),
            },
            // The CLI reports a transfer it could not make on its standard error, naming what it
            // was doing, the two ends and what stopped it.
            Err(detail) => failed(TRANSFER_FAILED, &format!("{word} failed: {shown} {detail}")),
        }
    }

    /// The transfer itself; `Ok(Some(text))` is one whose destination is the command's own
    /// standard output.
    fn transferred(
        &self,
        requested: &Requested,
        standard_input: Option<&str>,
        files: &mut dyn ProgramFiles,
    ) -> Result<Option<String>, String> {
        let (from, to, taking_source_away) = match requested {
            Requested::Remove { target } => {
                self.delete(target)?;
                return Ok(None);
            }
            Requested::Carry {
                from,
                to,
                taking_source_away,
            } => (from, to, *taking_source_away),
        };
        let streamed = self.copied(from, to, standard_input, files)?;
        // `mv` takes the source away once the destination holds it, so a move that could not be
        // completed leaves the file where it was.
        if taking_source_away {
            match from {
                Location::Object(object) => self.delete(object)?,
                Location::Local(path) => {
                    files.remove(path);
                }
                // Filtered out by the shared parse: `mv` takes no stream operand.
                Location::Stream => {}
            }
        }
        Ok(streamed)
    }

    /// Carry the file at `from` to `to`, or answer why it was not carried.
    fn copied(
        &self,
        from: &Location,
        to: &Location,
        standard_input: Option<&str>,
        files: &mut dyn ProgramFiles,
    ) -> Result<Option<String>, String> {
        match (from, to) {
            (Location::Object(source), Location::Object(destination)) => {
                // A copy READS the source and WRITES the destination, so both ends are decided:
                // the read of the source first, then the write.
                let read = self.get(source)?;
                self.put(destination, &read.contents, read.held.content_type.as_deref())?;
                Ok(None)
            }
            (Location::Local(path), Location::Object(destination)) => {
                let contents = files
                    .read_bytes(path)
                    .ok_or_else(|| format!("The user-provided path {path} does not exist."))?;
                self.put(destination, &contents, None)?;
                Ok(None)
            }
            (Location::Object(source), Location::Local(path)) => {
                let read = self.get(source)?;
                if !files.write_bytes(path, &read.contents) {
                    return Err(format!("The file {path} was not written."));
                }
                Ok(None)
            }
            // An upload FROM the command's own standard input carries what the stage before it
            // wrote. A command given no standard input at all carries nothing, so nothing is
            // written: an empty object would be a write the command never made.
            (Location::Stream, Location::Object(destination)) => {
                let contents = standard_input.ok_or_else(|| {
                    "The command was given no standard input to upload.".to_string()
                })?;
                self.put(destination, contents.as_bytes(), None)?;
                Ok(None)
            }
            // A download TO it answers the object's own text, which the caller writes onto that
            // stream — an object that is not text is no stream of a shell's, and is reported as
            // the transfer it could not make.
            (Location::Object(source), Location::Stream) => self
                .get(source)
                .and_then(|read| {
                    String::from_utf8(read.contents)
                        .map_err(|_| "The object is not text, so nothing was written.".to_string())
                })
                .map(Some),
            // Filtered out by the shared parse: a transfer with no end in the object store is not
            // one this program performs.
            (Location::Local(_) | Location::Stream, Location::Local(_) | Location::Stream) => {
                Err("This command performs no transfer that does not reach Amazon S3.".to_string())
            }
        }
    }

    /// Write `contents` as the object at `address`, answering what the store then holds about it.
    fn put(
        &self,
        address: &ObjectAddress,
        contents: &[u8],
        content_type: Option<&str>,
    ) -> Result<HeldObject, String> {
        if contents.len() > MAX_GUEST_OBJECT_BYTES {
            return Err(format!(
                "The file is past the {MAX_GUEST_OBJECT_BYTES} bytes one transfer carries."
            ));
        }
        self.admits(PUT_OBJECT_OPERATION, address)?;
        self.answered(
            PUT_OBJECT_OPERATION,
            self.access
                .environment
                .objects
                .put(address, contents, content_type),
        )
    }

    /// Read the object at `address`: its bytes and what the store holds about it.
    fn get(&self, address: &ObjectAddress) -> Result<ReadObject, String> {
        self.admits(GET_OBJECT_OPERATION, address)?;
        let read = self.answered(
            GET_OBJECT_OPERATION,
            self.access.environment.objects.get(address),
        )?;
        if read.contents.len() > MAX_GUEST_OBJECT_BYTES {
            return Err(format!(
                "The object is past the {MAX_GUEST_OBJECT_BYTES} bytes one transfer carries."
            ));
        }
        Ok(read)
    }

    /// Ask about the object at `address` without reading its bytes.
    fn head(&self, address: &ObjectAddress) -> Result<HeldObject, String> {
        self.admits(GET_OBJECT_OPERATION, address)?;
        self.answered(
            "HeadObject",
            self.access.environment.objects.head(address),
        )
    }

    /// Delete the object at `address`.
    fn delete(&self, address: &ObjectAddress) -> Result<(), String> {
        self.admits(DELETE_OBJECT_OPERATION, address)?;
        self.answered(
            DELETE_OBJECT_OPERATION,
            self.access.environment.objects.delete(address),
        )
    }

    /// What the CLI reports for one call the object store answered: what it answered, or its own
    /// refusal in the words the CLI reports a service's refusal in
    /// ([`::service_common::aws_s3_cli::service_answered`]).
    ///
    /// An engine with no object store registered at all answered NOTHING, which is reported as
    /// the call this guest could not make rather than as a refusal nobody worded.
    fn answered<T>(
        &self,
        operation: &str,
        answered: Option<Result<T, ObjectCallRefused>>,
    ) -> Result<T, String> {
        match answered {
            Some(Ok(answered)) => Ok(answered),
            Some(Err(refused)) => Err(cli::service_answered(
                operation,
                &refused.code,
                &refused.message,
            )),
            None => Err("This emulator serves no object store.".to_string()),
        }
    }

    /// Whether the permissions in force allow `operation` on the object `address` names at all —
    /// and the sentence the CLI reports where they do not, which is the refusal's own code and
    /// message in the words the CLI reports a service's refusal in.
    ///
    /// Both sides are weighed through the workspace's ONE reading of that question
    /// ([`authorization::bucket_policy_decision`] for the destination bucket's own policy and
    /// [`authorization::withholds`] for the two together), so a guest's object call is decided by
    /// exactly the rule every other service of this workspace decides an object call under a role
    /// by. What this adds is where the ROLE's documents come from: the store that HOLDS them,
    /// read here rather than over the in-process hop, because the boot that makes this call is
    /// materialised under this service's own guard ([`Self::role_documents`]).
    ///
    /// A machine that runs as no role at all makes no call and reports that the CLI could locate
    /// no credential, which is what it reports when it has nothing to sign with.
    fn admits(&self, operation: &str, address: &ObjectAddress) -> Result<(), String> {
        let Some(caller) = self.access.caller.as_ref() else {
            return Err(NO_CREDENTIAL_LOCATED.to_string());
        };
        let action = iam_action(OBJECT_ACTION_NAMESPACE, operation);
        let resource = object_arn(address);
        // The session the call is really made under, beside the role's own ARN the shared reading
        // adds: a bucket policy written about either spelling names this caller.
        let principals = [caller.session_arn.clone()];
        let from_bucket = authorization::bucket_policy_decision(
            self.access
                .environment
                .objects
                .bucket_policy(&address.bucket)
                .as_deref(),
            &caller.role_arn,
            &principals,
            &action,
            &resource,
        );
        let from_role = self.role_documents(&caller.role_arn).map(|documents| {
            identity_decision(&documents, &Request::new(&action, &resource, &principals))
        });
        if authorization::withholds(from_role, from_bucket) {
            return Err(cli::service_answered(
                operation,
                ACCESS_DENIED_CODE,
                ACCESS_DENIED_MESSAGE,
            ));
        }
        Ok(())
    }

    /// The identity-based policies in force on the role `role_arn`, as the service that HOLDS
    /// them records them — `None` when nothing was established about the role at all: no IAM
    /// store, no such role, or a role carrying an attachment whose document this emulator does
    /// not hold, which is a grant it cannot read.
    fn role_documents(&self, role_arn: &str) -> Option<Vec<String>> {
        let policies = self
            .access
            .environment
            .iam
            .as_ref()?
            .lock()
            .principal_policies(role_arn)?;
        policies.uncarried.is_empty().then_some(policies.documents)
    }
}

/// The code Amazon S3 answers a call its authorization refuses with, and the sentence that code
/// carries (Amazon S3 "Error responses", list of error codes: "AccessDenied — Access Denied").
const ACCESS_DENIED_CODE: &str = "AccessDenied";
/// See [`ACCESS_DENIED_CODE`].
const ACCESS_DENIED_MESSAGE: &str = "Access Denied";

/// What the CLI prints for one call: the members the service answered, as the document that
/// group's member list builds ([`cli::printed_document`]).
fn printed_members(held: &HeldObject) -> String {
    cli::printed_document(&[
        ("ContentLength", Some(held.length.to_string())),
        ("ContentType", held.content_type.clone()),
        ("ETag", Some(held.etag.clone())),
    ])
}

/// What the command reports for a call it could not make: the sentence on standard error and the
/// status the CLI exits with, and nothing on standard output — no output is written for work
/// nothing performed.
fn failed(status: i32, detail: &str) -> ProgramStreams {
    ProgramStreams {
        status,
        output: Vec::new(),
        errors: lines(detail),
    }
}

/// `written` as the LINES the session takes it in, with nothing reported for an empty answer.
fn lines(written: &str) -> Vec<String> {
    written
        .trim_end_matches('\n')
        .split('\n')
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}
