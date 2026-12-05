// SPDX-License-Identifier: CC0-1.0

//! The AWS CLI in the guest of a managed node: the `aws s3` transfers, the `aws s3api` object
//! calls, the `aws ssm` parameter reads and the `aws sts` identity report a command's script asks
//! for, really performed against this emulator's own services as the role the instance runs as.
//!
//! # Why the guest has one
//!
//! "The AWS CLI is preinstalled on Amazon Linux 2023" (Amazon Linux 2023 User Guide), and the
//! universal shape of a Run Command script that moves data is a line that invokes it:
//!
//! ```text
//! printf '%s' "$PAYLOAD" > /tmp/payload
//! aws s3api put-object --bucket example --key under/it --body /tmp/payload --region us-east-1
//! ```
//!
//! A guest that provides no such program answers that line the way a shell answers a utility it
//! could not find, so a client that drives a machine by shipping it a script reads a failed
//! invocation instead of its script's output and its effects — and the WRITE the script was sent
//! to make never happens, which is the one observation point a control on the machine's network
//! can be seen through at all.
//!
//! The same holds of the line that READS what the machine is configured with:
//! `aws ssm get-parameter` "gets information about a single parameter" and `aws ssm
//! get-parameters` "gets information about one or more parameters", which is how a script takes
//! the settings a client put in Parameter Store — the universal shape of a bootstrap script that
//! is given its input through the control plane rather than through its own text. The read is the
//! read that service's own front door performs, signed as the node's role, so a parameter a
//! client wrote is the value the script computes with and a role that may not read it is refused
//! by the service rather than answered a value.
//!
//! The same holds of the line that asks WHICH IDENTITY the node is running as:
//! `aws sts get-caller-identity` "returns details about the IAM user or role whose credentials are
//! used to call the operation" (`GetCallerIdentity`), so a script is answered the session this
//! guest signs its calls with — the session of the role the instance profile carries — which is
//! what makes the role a node got observable from inside it, and what every bootstrap script that
//! branches on "did I get the role I expect" reads. "No permissions are required to perform this
//! operation", so no statement on the role decides that answer: a node holding no credential at
//! all locates none and makes no call.
//!
//! # What this module adds, and what it reuses
//!
//! What one command line ASKS for, and the calls that carry it, are the workspace's shared
//! reading of that program ([`::service_common::aws_s3_cli`]) — the same one every other service
//! that runs a caller-supplied command line uses, so two of them cannot carry a different file
//! or answer a different status. What this module adds is the GUEST's own half:
//!
//! * the FILES a local path names, which are the machine's own storage — the tree the script's
//!   own redirections wrote and its `cat` reads ([`ProgramFiles`]), carried as the BYTES a file
//!   of that storage holds, so an object that is no text at all is carried onto the machine and
//!   back exactly as it is;
//! * WHO the calls are made by: the session of the role the instance profile carries, minted for
//!   the machine by the service that owns instances, so Amazon S3 judges a write from this guest
//!   against the policies in force on that role exactly as it judges any other signed request.
//!   A machine holding no such credential makes no call and reports
//!   [`::service_common::aws_s3_cli::NO_CREDENTIAL_LOCATED`], which is what the CLI reports when
//!   it can locate none;
//! * WHAT the machine's own NETWORK carries. A call out of the guest travels through the VPC
//!   endpoints of the instance's VPC, and a call their policies do not allow is refused by the
//!   service however the role's policies read ([`::service_common::vpc_endpoint_calls`], where
//!   that decision lives) — the same control the guest's own interpreter is held to
//!   ([`super::guest_python`]), so a script reaches Amazon S3 on one set of terms whichever
//!   program it reaches it with. The CLI reports such a refusal exactly as it reports one the
//!   service worded itself, and exits with the status it gives a service error.
//!
//! Every call goes over the framework's in-process callback, through this workspace's one
//! construction of that client ([`::service_common::s3_client`]), so the object a script wrote is
//! the object a later `GetObject` of that bucket reads. Nothing here starts a process, opens a
//! socket or touches a host path, and the credential is held by host code: it is never put in the
//! session's variables, in its storage or in anything the script writes.

use ::std::sync::Arc;
use ::std::time::Duration;

use ::service_com_amazonaws_ec2_amazonec2::state as ec2_store;
use ::service_common::aws_cli_options as cli_options;
use ::service_common::aws_s3_cli::{
    self as cli, ApiOperation, Location, ObjectAddress, Requested, API_COMMAND_ERROR,
    API_SERVICE_ERROR, CLI_PROGRAM, NO_CREDENTIAL_LOCATED, TRANSFER_FAILED, TRANSFER_SUCCEEDED,
};
use ::service_common::aws_ssm_cli as ssm_cli;
use ::service_common::aws_sts_cli as sts_cli;
use ::service_common::posix_shell_session::{
    EnvironmentPrograms, ProgramFiles, ProgramInvocation, ProgramOutcome, ProgramStreams,
};
use ::service_common::vpc_endpoint_calls::CallEgress;

/// How many bytes ONE transfer of a guest's CLI carries.
///
/// NOT an AWS limit — a single `PutObject` carries five gibibytes and a `GetObject` the whole
/// object — but the bytes are held in this process while the transfer is performed, so it has a
/// ceiling. The ceiling is the MACHINE's own: the other end of every transfer this program makes
/// is a file of that machine's storage, so what one carries is what that storage holds
/// ([`ec2_store::MAX_GUEST_FILE_BYTES`]) and nothing smaller. An object the machine has room for
/// is therefore carried whole, which is what a client that ships a node a program to digest an
/// object depends on; one past that could not land on the machine at all, and is reported the way
/// the CLI reports a transfer it could not make.
pub const MAX_TRANSFERRED_BYTES: usize = ec2_store::MAX_GUEST_FILE_BYTES;

/// The wall clock ONE command's calls may spend.
///
/// CHOSEN: the call is in-process, so a command whose call cannot be answered reports that bound
/// rather than being left outstanding for the rest of the script's run.
pub const CALL_BUDGET: Duration = Duration::from_secs(5);

/// The provider name the credential a call is signed with carries: it names this emulator rather
/// than any AWS credential source, and never travels on the wire.
const GUEST_CREDENTIAL_SOURCE: &str = "aws-ec2-instance-profile";

/// The service token the calls of this program address, which is the namespace a control on the
/// machine's network decides them under.
const S3_SERVICE: &str = "s3";

/// The same for the token service, whose identity report this program also performs
/// ([`Self::performed_identity_report`]).
const STS_SERVICE: &str = "sts";

/// The same for Systems Manager, whose parameter reads this program also performs
/// ([`Self::performed_parameter_read`]).
const SSM_SERVICE: &str = "ssm";

/// What the identity report's call SAYS, as the decision on the machine's network reads a
/// request: the operation "models no input members", so the request addresses no member at all.
const NO_REQUEST_MEMBERS: &str = "{}";

/// The AWS CLI one managed node's guest provides.
///
/// Built once per delivery ([`super::guest_execution::delivery_in_guest`]) and shared with the
/// session performing the script, which is why it holds no mutable state of its own.
#[derive(Clone)]
pub struct GuestAwsCli {
    /// The in-process callback every call is dispatched through.
    callback: ::smithy_server_runtime::EmbeddedEmulator,
    /// The async runtime the dispatch is driven on. The script runs on a thread of its own, not
    /// on a worker of this runtime, so a call is driven by blocking that thread on this handle.
    runtime: ::tokio::runtime::Handle,
    /// The Region a command line naming none makes its calls in, which is the Region the command
    /// was sent to.
    region: String,
    /// What every call PRESENTS: the three values of the session the service that owns instances
    /// minted for this machine, which the client of each hop below is built to sign as. `None` for
    /// a machine this emulator minted none for, whose CLI then locates no credential. Held by host
    /// code: they reach the request's own signature and nothing the script can read.
    credentials: Option<(String, String, String)>,
    /// What decides whether a call of this program leaves the machine's network at all
    /// ([`::service_common::vpc_endpoint_calls`]). `None` for a machine with no such control in
    /// force on it.
    egress: Option<Arc<dyn CallEgress>>,
}

/// Prints the Region this CLI is addressed to and NOTHING of the credential it signs with, so no
/// part of that credential can reach a log through a debug form of this type or of anything
/// holding one.
impl ::std::fmt::Debug for GuestAwsCli {
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        formatter
            .debug_struct("GuestAwsCli")
            .field("region", &self.region)
            .finish_non_exhaustive()
    }
}

/// The AWS CLI for the guest of a managed node, as the programs its environment provides.
///
/// `access_key_id`, `secret_access_key` and `session_token` are the session the service that owns
/// the instance minted for it; `egress` is what its network carries. `None` where there is no
/// runtime to drive a call on, which is a guest whose session then provides no such program at
/// all rather than one whose calls go nowhere.
#[must_use]
pub fn aws_cli_programs(
    callback: ::smithy_server_runtime::EmbeddedEmulator,
    region: &str,
    credentials: Option<(String, String, String)>,
    egress: Option<Arc<dyn CallEgress>>,
) -> Option<Box<dyn EnvironmentPrograms>> {
    let runtime = ::tokio::runtime::Handle::try_current().ok()?;
    Some(Box::new(GuestAwsCli {
        callback,
        runtime,
        region: region.to_string(),
        credentials,
        egress,
    }))
}

impl EnvironmentPrograms for GuestAwsCli {
    /// The invocation performed for a caller that asks this form: reporting what the command
    /// wrote to standard output alone.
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
        // The Region the calls go to is the one the command line names, and the Region the
        // command was sent to for a line naming none — the CLI's own reading of that option.
        let region = cli::requested_region(invocation.arguments).unwrap_or_else(|| self.region.clone());
        // The IDENTITY this guest's calls are made as, which is the one command of the token
        // service's group this program performs.
        if let Some(call) = sts_cli::requested_get_caller_identity(invocation.arguments) {
            return Some(self.performed_identity_report(&call, &region));
        }
        // ... and the PARAMETERS the machine is configured with, which the same credential reads
        // out of this very service.
        if let Some(call) = ssm_cli::requested_get_parameter(invocation.arguments) {
            return Some(self.performed_parameter_read(&call, &region));
        }
        if let Some(call) = ssm_cli::requested_get_parameters(invocation.arguments) {
            return Some(self.performed_parameters_read(&call, &region));
        }
        if let Some(call) = cli::requested_api(invocation.arguments) {
            return Some(self.performed_api(&call.operation, &region, files));
        }
        // Every other invocation of this program — another command group, another command of
        // these groups, a form they do not take — is one this guest performs nothing of, which
        // the session reports as a command it could not run.
        let requested = cli::requested(invocation.arguments)?;
        Some(self.performed_transfer(&requested, &region, invocation.standard_input, files))
    }
}

impl GuestAwsCli {
    /// Perform one REPORT of the identity this guest's calls are made as
    /// (`aws sts get-caller-identity`) and answer what the CLI reports for it: the response
    /// document on standard output, in the format the line asked for, or the service's own
    /// refusal on standard error with the status a refusal gives the command.
    ///
    /// The call is signed as the session of the role the instance profile carries, exactly as
    /// this module's object calls are, so the identity reported is the one the emulator's own
    /// token service resolves for that credential — the assumed-role session named for the
    /// instance — rather than anything decided here. A machine holding no credential at all makes
    /// no call and reports that ([`NO_CREDENTIAL_LOCATED`]), which is the CLI's own failure.
    ///
    /// `default_region` is the Region the command was sent to, which a line naming none is
    /// addressed to.
    fn performed_identity_report(
        &self,
        call: &sts_cli::GetCallerIdentityCall,
        default_region: &str,
    ) -> ProgramStreams {
        let region = call.region.as_deref().unwrap_or(default_region);
        // What the machine's own network carries, decided before the call is made — the same
        // control this module's object calls are held to ([`Self::admits_call`]).
        if let Err(detail) = self.admits_call(
            STS_SERVICE,
            sts_cli::GET_CALLER_IDENTITY_OPERATION,
            region,
            NO_REQUEST_MEMBERS,
        ) {
            return failed(cli_options::COMMAND_SERVICE_ERROR, &detail);
        }
        let client = match self.identity_client(region) {
            Ok(client) => client,
            Err(detail) => return failed(cli_options::COMMAND_ERROR, &detail),
        };
        reported(self.made(sts_cli::read_caller_identity(&client, call)))
    }

    /// Perform one READ of a parameter (`aws ssm get-parameter …`) and answer what the CLI
    /// reports for it: the response document on standard output, in the format the line asked
    /// for, or the service's own refusal on standard error with the status a refusal gives the
    /// command.
    ///
    /// The read goes through that service's own front door, signed as the session of the role the
    /// instance profile carries — so a parameter a client wrote is what the script computes with,
    /// a `SecureString` is decrypted only where the line asked and the role may, and a role that
    /// may not read it is refused by the service rather than answered a value.
    fn performed_parameter_read(
        &self,
        call: &ssm_cli::GetParameterCall,
        default_region: &str,
    ) -> ProgramStreams {
        let region = call.region.as_deref().unwrap_or(default_region);
        let body = ::serde_json::json!({ "Name": call.name }).to_string();
        let client = match self.parameter_client_for(
            ssm_cli::GET_PARAMETER_OPERATION,
            region,
            &body,
        ) {
            Ok(client) => client,
            Err(answered) => return answered,
        };
        reported(self.made(ssm_cli::read_parameter(&client, call)))
    }

    /// Perform one BATCH read of parameters (`aws ssm get-parameters …`) and answer what the CLI
    /// reports for it — the same rule as the single read's, since it is the same group's command
    /// signed with the same credential.
    fn performed_parameters_read(
        &self,
        call: &ssm_cli::GetParametersCall,
        default_region: &str,
    ) -> ProgramStreams {
        let region = call.region.as_deref().unwrap_or(default_region);
        let body = ::serde_json::json!({ "Names": call.names }).to_string();
        let client = match self.parameter_client_for(
            ssm_cli::GET_PARAMETERS_OPERATION,
            region,
            &body,
        ) {
            Ok(client) => client,
            Err(answered) => return answered,
        };
        reported(self.made(ssm_cli::read_parameters(&client, call)))
    }

    /// The client ONE parameter read is made with — after the two questions every call of this
    /// module answers first: whether the machine's own network carries a call of `operation` as
    /// the request `body` states it ([`Self::admits_call`]), and whether this machine holds a
    /// credential to sign it with at all. `Err` is what the CLI reports instead of making it.
    fn parameter_client_for(
        &self,
        operation: &str,
        region: &str,
        body: &str,
    ) -> Result<::aws_sdk_ssm::Client, ProgramStreams> {
        if let Err(detail) = self.admits_call(SSM_SERVICE, operation, region, body) {
            return Err(failed(cli_options::COMMAND_SERVICE_ERROR, &detail));
        }
        self.parameter_client(region)
            .map_err(|detail| failed(cli_options::COMMAND_ERROR, &detail))
    }

    /// Perform one LOW-LEVEL call (`aws s3api …`) and answer what the CLI reports for it: the
    /// response document on standard output, or the refusal on standard error with the status a
    /// refusal gives the command ([`API_SERVICE_ERROR`]).
    fn performed_api(
        &self,
        operation: &ApiOperation,
        region: &str,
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
                self.carried_out(operation, target, region, |client| async move {
                    cli::put_object_api_bytes(
                        &client,
                        target,
                        &contents,
                        content_type.as_deref(),
                        MAX_TRANSFERRED_BYTES,
                    )
                    .await
                })
            }
            ApiOperation::GetObject { source, outfile } => {
                match self.carried_out(operation, source, region, |client| async move {
                    cli::get_object_api_bytes(&client, source, MAX_TRANSFERRED_BYTES).await
                }) {
                    // The bytes go to the local path the command named, and the document the CLI
                    // prints is what the service answered about the object.
                    Ok((contents, document)) => {
                        if files.write_bytes(outfile, &contents) {
                            Ok(document)
                        } else {
                            return failed(
                                API_COMMAND_ERROR,
                                &format!("The file {outfile} was not written."),
                            );
                        }
                    }
                    Err(detail) => Err(detail),
                }
            }
            ApiOperation::HeadObject { target } => {
                self.carried_out(operation, target, region, |client| async move {
                    cli::head_object_api(&client, target).await
                })
            }
            ApiOperation::DeleteObject { target } => self
                .carried_out(operation, target, region, |client| async move {
                    cli::delete_object(&client, target).await.map(|()| String::new())
                }),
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
        region: &str,
        standard_input: Option<&str>,
        files: &mut dyn ProgramFiles,
    ) -> ProgramStreams {
        let word = requested.reported_word();
        let shown = requested.shown();
        match self.transferred(requested, region, standard_input, files) {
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
        region: &str,
        standard_input: Option<&str>,
        files: &mut dyn ProgramFiles,
    ) -> Result<Option<String>, String> {
        let (from, to, taking_source_away) = match requested {
            Requested::Remove { target } => {
                self.carried_out(
                    &ApiOperation::DeleteObject {
                        target: target.clone(),
                    },
                    target,
                    region,
                    |client| async move { cli::delete_object(&client, target).await },
                )?;
                return Ok(None);
            }
            Requested::Carry {
                from,
                to,
                taking_source_away,
            } => (from, to, *taking_source_away),
        };
        let streamed = self.copied(from, to, region, standard_input, files)?;
        // `mv` takes the source away once the destination holds it, so a move that could not be
        // completed leaves the file where it was.
        if taking_source_away {
            match from {
                Location::Object(object) => {
                    self.carried_out(
                        &ApiOperation::DeleteObject {
                            target: object.clone(),
                        },
                        object,
                        region,
                        |client| async move {
                            cli::delete_object(&client, object).await
                        },
                    )?;
                }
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
        region: &str,
        standard_input: Option<&str>,
        files: &mut dyn ProgramFiles,
    ) -> Result<Option<String>, String> {
        match (from, to) {
            (Location::Object(source), Location::Object(destination)) => {
                // A copy READS the source and WRITES the destination, so both ends are decided:
                // the read of the source first, then the write.
                self.admits(
                    &ApiOperation::GetObject {
                        source: source.clone(),
                        outfile: String::new(),
                    },
                    source,
                    region,
                )?;
                self.carried_out(
                    &ApiOperation::PutObject {
                        target: destination.clone(),
                        body: None,
                        content_type: None,
                    },
                    destination,
                    region,
                    |client| async move { cli::copy_object(&client, source, destination).await },
                )?;
                Ok(None)
            }
            (Location::Local(path), Location::Object(destination)) => {
                let contents = files
                    .read_bytes(path)
                    .ok_or_else(|| format!("The user-provided path {path} does not exist."))?;
                self.put(destination, &contents, region)?;
                Ok(None)
            }
            (Location::Object(source), Location::Local(path)) => {
                let contents = self.get(source, region)?;
                if !files.write_bytes(path, &contents) {
                    return Err(format!("The file {path} was not written."));
                }
                Ok(None)
            }
            // An upload FROM the command's own standard input carries what the stage before it
            // wrote. A command given no standard input at all carries nothing, so nothing is
            // written: an empty object would be a write the command never made.
            (Location::Stream, Location::Object(destination)) => {
                let contents = standard_input
                    .ok_or_else(|| "The command was given no standard input to upload.".to_string())?;
                self.put(destination, contents.as_bytes(), region)?;
                Ok(None)
            }
            // A download TO it answers the object's own text, which the caller writes onto that
            // stream — an object that is not text is no stream of a shell's, and is reported as
            // the transfer it could not make.
            (Location::Object(source), Location::Stream) => self
                .get(source, region)
                .and_then(|contents| {
                    String::from_utf8(contents)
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

    /// The object's own bytes, bounded by [`MAX_TRANSFERRED_BYTES`].
    fn get(&self, address: &ObjectAddress, region: &str) -> Result<Vec<u8>, String> {
        self.carried_out(
            &ApiOperation::GetObject {
                source: address.clone(),
                outfile: String::new(),
            },
            address,
            region,
            |client| async move { cli::get_object_bytes(&client, address, MAX_TRANSFERRED_BYTES).await },
        )
    }

    /// Write `contents` as the object at `address`, up to the same bound.
    fn put(&self, address: &ObjectAddress, contents: &[u8], region: &str) -> Result<(), String> {
        self.carried_out(
            &ApiOperation::PutObject {
                target: address.clone(),
                body: None,
                content_type: None,
            },
            address,
            region,
            |client| async move {
                cli::put_object_write(&client, address, contents, MAX_TRANSFERRED_BYTES).await
            },
        )
    }

    /// Make ONE call of `operation` on `address`: whether the machine's own network carries it
    /// ([`Self::admits`]), then the call itself, inside [`CALL_BUDGET`].
    ///
    /// The call is DRIVEN on the async runtime by blocking this thread on it, which is the thread
    /// the script runs on and never a worker of that runtime.
    fn carried_out<T, F, C>(
        &self,
        operation: &ApiOperation,
        address: &ObjectAddress,
        region: &str,
        call: C,
    ) -> Result<T, String>
    where
        C: FnOnce(::aws_sdk_s3::Client) -> F,
        F: ::std::future::Future<Output = Result<T, String>>,
    {
        self.admits(operation, address, region)?;
        let client = self.client(region)?;
        self.made(call(client))
    }

    /// DRIVE one call of this program and answer what it came to, inside [`CALL_BUDGET`].
    ///
    /// The ONE place a call of this guest's command line is driven, whichever service it
    /// addresses: on the async runtime, by blocking this thread on it — which is the thread the
    /// script runs on and never a worker of that runtime.
    fn made<T, F>(&self, call: F) -> Result<T, String>
    where
        F: ::std::future::Future<Output = Result<T, String>>,
    {
        self.runtime.block_on(async move {
            match ::tokio::time::timeout(CALL_BUDGET, call).await {
                Ok(answered) => answered,
                Err(_elapsed) => Err(format!(
                    "The command was stopped because its calls ran past the {CALL_BUDGET:?} this \
                     emulator gives them."
                )),
            }
        })
    }

    /// Whether the machine's own network carries a call of `operation` on `address` at all — and
    /// the sentence the CLI reports where it does not, which is the refusal's own code and
    /// message in the words the CLI reports a service's refusal in
    /// ([`::service_common::aws_s3_cli::service_answered`]).
    fn admits(
        &self,
        operation: &ApiOperation,
        address: &ObjectAddress,
        region: &str,
    ) -> Result<(), String> {
        // What the request SAYS, as the decision reads a request: the members that name the
        // resource it addresses.
        let body = ::serde_json::json!({ "Bucket": address.bucket, "Key": address.key }).to_string();
        self.admits_call(S3_SERVICE, operation.api_name(), region, &body)
    }

    /// The SAME question for a call of any service this program addresses: whether the machine's
    /// own network carries a call of `operation` on `service`, as the request `body` states it —
    /// and the sentence the CLI reports where it does not, which is the refusal's own code and
    /// message in the words the CLI reports a service's refusal in
    /// ([`::service_common::aws_s3_cli::service_answered`]).
    ///
    /// The ONE reading of that control in this module, so a call of the token service is held to
    /// the terms a call of the object store is.
    fn admits_call(
        &self,
        service: &str,
        operation: &str,
        region: &str,
        body: &str,
    ) -> Result<(), String> {
        let Some(egress) = self.egress.as_ref() else {
            return Ok(());
        };
        let Some(refused) = egress.refusal(service, operation, region, body) else {
            return Ok(());
        };
        Err(cli::service_answered(
            operation,
            &refused.code,
            &refused.message,
        ))
    }

    /// The Amazon S3 client this command's calls are made with, addressed to `region`: the
    /// in-process transport, signed as the session of the role the instance runs as.
    ///
    /// `Err` where the machine holds no credential at all: the CLI makes no call it has none for
    /// and reports [`NO_CREDENTIAL_LOCATED`], which is the failure of the call.
    fn client(&self, region: &str) -> Result<::aws_sdk_s3::Client, String> {
        let (access_key_id, secret_access_key, session_token) = self.signing_as()?;
        Ok(::service_common::s3_client::s3_client_signed_as(
            &self.callback,
            region,
            ::aws_sdk_s3::config::Credentials::new(
                access_key_id,
                secret_access_key,
                Some(session_token),
                None,
                GUEST_CREDENTIAL_SOURCE,
            ),
        ))
    }

    /// The token-service client this command's report is made with, addressed to `region`: the
    /// same in-process transport and the same credential as this module's object calls
    /// ([`Self::client`]), through this workspace's one construction of that hop
    /// ([`::service_common::sts_client`]).
    fn identity_client(&self, region: &str) -> Result<::aws_sdk_sts::Client, String> {
        let (access_key_id, secret_access_key, session_token) = self.signing_as()?;
        Ok(::service_common::sts_client::sts_client_signed_as(
            &self.callback,
            region,
            ::aws_sdk_sts::config::Credentials::new(
                access_key_id,
                secret_access_key,
                Some(session_token),
                None,
                GUEST_CREDENTIAL_SOURCE,
            ),
        ))
    }

    /// The Systems Manager client this command's read is made with, addressed to `region`: the
    /// same in-process transport and the same credential as this module's object calls
    /// ([`Self::client`]), through this workspace's one construction of that hop
    /// ([`::service_common::ssm_client`]).
    fn parameter_client(&self, region: &str) -> Result<::aws_sdk_ssm::Client, String> {
        let (access_key_id, secret_access_key, session_token) = self.signing_as()?;
        Ok(::service_common::ssm_client::ssm_client_signed_as(
            &self.callback,
            region,
            ::aws_sdk_ssm::config::Credentials::new(
                access_key_id,
                secret_access_key,
                Some(session_token),
                None,
                GUEST_CREDENTIAL_SOURCE,
            ),
        ))
    }

    /// The three values every client above signs with, and `Err` where the machine holds no
    /// credential at all: the CLI makes no call it has none for and reports
    /// [`NO_CREDENTIAL_LOCATED`], which is the failure of the call.
    fn signing_as(&self) -> Result<(String, String, String), String> {
        self.credentials
            .clone()
            .ok_or_else(|| NO_CREDENTIAL_LOCATED.to_string())
    }
}

/// What the CLI reports for ONE call of the groups whose answer is a DOCUMENT (the identity report
/// and the parameter reads): the document the call answered on standard output and the status of a
/// call that was made, or what the service answered about a call it refused on standard error with
/// the status a service error gives the command.
///
/// The ONE place those groups' answers are turned into what the program wrote, so two of them
/// cannot report one call differently.
fn reported(answered: Result<String, String>) -> ProgramStreams {
    match answered {
        Ok(document) => ProgramStreams {
            status: cli_options::COMMAND_SUCCEEDED,
            output: lines(&document),
            errors: Vec::new(),
        },
        Err(detail) => failed(cli_options::COMMAND_SERVICE_ERROR, &detail),
    }
}

/// What the command reports for a call it could not make: the sentence on standard error and the
/// status the CLI exits with, and nothing on standard output — no output is written for work
/// nothing performed.
fn failed(status: i32, detail: &str) -> ProgramStreams {    ProgramStreams {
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
