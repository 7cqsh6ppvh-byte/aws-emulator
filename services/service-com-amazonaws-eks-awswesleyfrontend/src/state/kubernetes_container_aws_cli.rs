// SPDX-License-Identifier: CC0-1.0

//! What a pod's container has INSIDE it to reach Amazon Web Services with: the
//! projected service account token the node's kubelet writes into the container's file
//! system, and the AWS CLI its program invokes — whose calls are signed with the
//! credential the container's OWN variables resolve.
//!
//! # The rule this module implements
//!
//! A pod gets AWS credentials through the service account it runs as, and the
//! admission that mutates the pod writes only the HALF a client reads back: the
//! variables an AWS SDK resolves a credential source from, and the projected token
//! volume behind them ([`super::kubernetes_pod_identity`]). The other half is the
//! NODE's: the kubelet projects the service account token the volume asks for into
//! every container that mounts it, so a program in the container reads a real token
//! at the path the variable names and the exchange that token stands for is one the
//! account answers. Without that half the pod carries an environment pointing at
//! nothing, which is exactly what a workload cannot work with: "applications inside
//! the pods must pass [the session token] to any service API"
//! (`Credentials$sessionToken`, EKS Auth) presumes a pod that got one.
//!
//! So two things happen when a node starts a pod's containers:
//!
//! * every projected `serviceAccountToken` source of a volume the container mounts is
//!   MATERIALISED as a file of the container's own tree, at the mount path joined with
//!   the source's `path` ([`projected_token_files`]). The token is minted by the plane
//!   that answers for it afterwards ([`super::pod_identity_plane`]), for the identity
//!   the pod runs as, the audience the source asks for and the window it asks for —
//!   the same minting a `TokenRequest` against the API server performs, so a token a
//!   pod reads and a token a client asked for are issued by one issuer and resolved
//!   from one registry;
//! * the container's program is given the AWS CLI ([`PodContainerAwsCli`]), whose
//!   calls are signed as the credential the container's own variables resolve from
//!   those files — the pod identity exchange for the container-credential family, and
//!   the web identity exchange for the role a service account's annotation names.
//!
//! # Which credential, and who decides
//!
//! The SDKs' own resolution order, read off the container's environment and nothing
//! else ([`PodContainerAwsCli::signing_as`]):
//!
//! 1. the container-credential family — the whole URI a credential is fetched from
//!    and the file whose contents authorize that fetch — is the EKS Pod Identity
//!    delivery, so the file's token is presented to `AssumeRoleForPodIdentity` for the
//!    cluster the pod runs in, which answers "the Amazon Web Services Signature
//!    Version 4 type of temporary credentials" of the role the cluster's association
//!    binds that service account to;
//! 2. a role the container names beside a web identity token file is IAM roles for
//!    service accounts, so the file's token is presented to
//!    `sts:AssumeRoleWithWebIdentity`, which "validates the identity of the caller by
//!    using a token from the web identity provider" and vends a session of that role;
//! 3. a container carrying neither resolves no credential at all, which the CLI
//!    reports as its own failure
//!    ([`::service_common::aws_s3_cli::NO_CREDENTIAL_LOCATED`]) — it makes no call it
//!    has nothing to sign.
//!
//! Neither exchange is decided here: each is the owning service's own answer, so an
//! association that was never created, one that was deleted, a token past its window
//! and a role whose trust policy does not admit the identity are all refused THERE and
//! reported by the command as the refusal that service worded. That is what makes a
//! correctly scoped association distinguishable from a misconfigured one from inside
//! the pod.
//!
//! # What the CLI performs
//!
//! What ONE command line asks for is the workspace's shared reading of that program
//! ([`::service_common::aws_s3_cli`] for the object commands and the low-level object
//! operations, [`::service_common::aws_sts_cli`] for the identity report), the same
//! one every other service that runs a caller-supplied command line uses — so two of
//! them cannot carry a different object or answer a different status. What this module
//! adds is the pod's own half: the FILES a local path names (the container's own tree,
//! [`ProgramFiles`]) and the credential above.
//!
//! Every call goes over the framework's in-process callback, through this workspace's
//! one construction of each client ([`::service_common::s3_client`],
//! [`::service_common::sts_client`]): a `send()` is dispatched inside this process to
//! the emulated service and reaches nothing off it, so the object a pod read is the
//! object a `PutObject` of that bucket wrote, and a bucket the role's policies do not
//! allow is refused by Amazon S3 exactly as it refuses any other signed request.
//! Nothing here starts a process, opens a socket, resolves a name or touches a host
//! path, and no credential reaches the session's variables, its tree or anything the
//! program writes — only the token the kubelet projected, which is what a projected
//! volume IS.

use ::std::collections::BTreeMap;
use ::std::time::{Duration, SystemTime};

use ::service_common::aws_cli_options as cli_options;
use ::service_common::aws_s3_cli::{
    self as cli, ApiOperation, Location, ObjectAddress, Requested, API_COMMAND_ERROR,
    API_SERVICE_ERROR, CLI_PROGRAM, NO_CREDENTIAL_LOCATED, TRANSFER_FAILED, TRANSFER_SUCCEEDED,
};
use ::service_common::aws_sts_cli as sts_cli;
use ::service_common::posix_shell_session::{
    EnvironmentPrograms, ProgramFiles, ProgramInvocation, ProgramOutcome, ProgramStreams,
    SessionConfig,
};

use super::kubernetes_objects::TokenPlan;
use super::kubernetes_pod_identity::{
    agent_credential_uri, authorization_token_file_variable, credential_uri_variable,
    ROLE_ARN_VARIABLE, WEB_IDENTITY_TOKEN_FILE_VARIABLE,
};
use super::pod_identity_plane::{AuthPlane, WebIdentityRedeemers};

/// The wall clock ONE command's calls may spend — the credential exchange it needs
/// beside the call it was written for.
///
/// CHOSEN: the calls are in-process, so a command whose call cannot be answered reports
/// that bound rather than being left outstanding for the rest of the container's run.
pub const CALL_BUDGET: Duration = Duration::from_secs(5);

/// The provider name the credential a call is signed with carries: it names the feature
/// the container resolved it through rather than any AWS credential source, and never
/// travels on the wire.
const POD_IDENTITY_CREDENTIAL_SOURCE: &str = "eks-pod-identity";
/// See [`POD_IDENTITY_CREDENTIAL_SOURCE`].
const WEB_IDENTITY_CREDENTIAL_SOURCE: &str = "eks-web-identity";

/// The API operations the two exchanges are, as the CLI names an operation in its
/// account of a refusal.
const ASSUME_ROLE_FOR_POD_IDENTITY_OPERATION: &str = "AssumeRoleForPodIdentity";
/// See [`ASSUME_ROLE_FOR_POD_IDENTITY_OPERATION`].
const ASSUME_ROLE_WITH_WEB_IDENTITY_OPERATION: &str = "AssumeRoleWithWebIdentity";

/// How many bytes ONE transfer of a pod's CLI carries.
///
/// NOT an AWS limit — a single `PutObject` carries five gibibytes — but the bytes are
/// held in this process while the transfer is performed, so it has a ceiling. The
/// ceiling is the CONTAINER's own: the other end of every transfer this program makes
/// is a file of the container's own tree, so what one carries is what that tree holds
/// for one file, and nothing smaller.
#[must_use]
pub fn max_transferred_bytes() -> usize {
    SessionConfig::default().bounds.file_bytes
}

/// How many projected service account tokens the kubelet writes into ONE container.
///
/// EMULATOR ceiling: a pod's spec is a caller's document and every projected source of it
/// buys a MINTED token — a signature and one hop onto the plane that issues it — so how
/// many one container can ask for is bounded here, in the way the rest of this service
/// bounds a list a manifest states ([`super::kubernetes_pod_spec::MAX_CONTAINERS_PER_POD`]
/// and its siblings). A source past it is one nothing was projected for, so the file is
/// not there and a program reading that path finds none.
pub const MAX_PROJECTED_TOKENS_PER_CONTAINER: usize = 8;

/// ONE projected service account token the kubelet is to write into a container: where
/// it is readable and what it is issued for.
///
/// Read off the pod's own spec while the store is held
/// ([`projected_token_files`]) and minted with no store of this service held
/// ([`minted_projected_tokens`]), because minting takes the EKS Auth plane's lock.
#[derive(Debug, Clone)]
pub struct ProjectedTokenFile {
    /// The path the token is readable at inside the container: the mount path of the
    /// volume holding it, joined with the source's own `path`.
    pub path: String,
    /// The audience the source asks the token to be projected for, which is what the
    /// consumer of the token checks.
    pub audience: String,
    /// The window the source asks it to be issued for, held to the window this API server
    /// issues a service account token for ([`projected_token_files`]).
    pub lifetime: Duration,
}

/// The projected service account tokens a container of `spec` mounts: every
/// `serviceAccountToken` source of a volume the container carries a mount for, at the
/// path that mount makes it readable at — at most
/// [`MAX_PROJECTED_TOKENS_PER_CONTAINER`] of them.
///
/// `Volume.projected.sources[].serviceAccountToken` is the request to the kubelet
/// ("projects a service account token into the pod's file system"), and
/// `VolumeMount.mountPath` is where the volume lands in THAT container — so a container
/// that mounts no such volume reads no token, which is what a webhook that wrote the
/// variables but no mount would leave a pod with.
///
/// The window a source asks for is held to the one this API server issues such a token
/// for ([`super::kubernetes_objects::MIN_TOKEN_LIFETIME`] and `MAX_TOKEN_LIFETIME`),
/// which is the same bound a `TokenRequest` for the same identity is served under: the
/// kubelet asks the API server for the token, so it cannot be issued for longer — or
/// shorter — than that server issues one for.
///
/// Reading only: it answers what the kubelet is to write and writes nothing.
#[must_use]
pub fn projected_token_files(
    spec: &::serde_json::Value,
    container: &::serde_json::Value,
    default_lifetime: Duration,
) -> Vec<ProjectedTokenFile> {
    let mounts = container
        .get("volumeMounts")
        .and_then(::serde_json::Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default();
    // The pod's volumes BY NAME, resolved once: a mount names the volume it carries, so
    // the walk is one pass over each list rather than one pass over the volumes per mount.
    let volumes: BTreeMap<&str, &::serde_json::Value> = spec
        .get("volumes")
        .and_then(::serde_json::Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|volume| {
            let name = volume.get("name").and_then(::serde_json::Value::as_str)?;
            Some((name, volume))
        })
        .collect();
    let mut files = Vec::new();
    for mount in mounts {
        if files.len() >= MAX_PROJECTED_TOKENS_PER_CONTAINER {
            return files;
        }
        let Some(name) = mount.get("name").and_then(::serde_json::Value::as_str) else {
            continue;
        };
        let Some(directory) = mount
            .get("mountPath")
            .and_then(::serde_json::Value::as_str)
            .filter(|path| !path.is_empty())
        else {
            continue;
        };
        let sources = volumes
            .get(name)
            .and_then(|volume| volume.get("projected"))
            .and_then(|projected| projected.get("sources"))
            .and_then(::serde_json::Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default();
        for source in sources {
            if files.len() >= MAX_PROJECTED_TOKENS_PER_CONTAINER {
                return files;
            }
            let Some(asked) = source.get("serviceAccountToken") else {
                continue;
            };
            // "path: path is the path relative to the mount point of the file to
            // project the token into", so the file is that path under the directory the
            // volume is mounted at. A source naming none projects nothing readable.
            let Some(leaf) = asked
                .get("path")
                .and_then(::serde_json::Value::as_str)
                .filter(|leaf| !leaf.is_empty())
            else {
                continue;
            };
            // The window the source asks for, held to the one this API server issues a
            // service account token for: the kubelet asks that server for the token, so a
            // source asking for less than its floor or more than its ceiling is projected
            // for the window the server would have issued
            // ([`super::kubernetes_objects::MIN_TOKEN_LIFETIME`], `MAX_TOKEN_LIFETIME`).
            let lifetime = asked
                .get("expirationSeconds")
                .and_then(::serde_json::Value::as_u64)
                .map_or(default_lifetime, Duration::from_secs)
                .clamp(
                    super::kubernetes_objects::MIN_TOKEN_LIFETIME,
                    super::kubernetes_objects::MAX_TOKEN_LIFETIME,
                );
            files.push(ProjectedTokenFile {
                path: format!("{}/{leaf}", directory.trim_end_matches('/')),
                audience: asked
                    .get("audience")
                    .and_then(::serde_json::Value::as_str)
                    .unwrap_or_default()
                    .to_string(),
                lifetime,
            });
        }
    }
    files
}

/// What one pod's projected token files are MINTED for: the identity the pod runs as,
/// as the objects of the cluster resolved it.
#[derive(Debug, Clone)]
pub struct ProjectedIdentity {
    pub namespace: String,
    pub service_account: String,
    /// The `metadata.uid` this API server stored for that account, which the token's
    /// `serviceaccount` claim carries beside its name.
    pub service_account_uid: String,
    pub pod_name: String,
    pub pod_uid: String,
}

/// Mint the token each of `files` asks for, through the plane that answers for it
/// afterwards, and answer the `(path, token)` pairs the kubelet writes into the
/// container.
///
/// A file whose token could not be issued — an emulator carrying no such plane, a
/// cluster that plane does not hold, a window it would not issue for — is left OUT
/// rather than written empty: a projected volume whose token was not issued holds no
/// file, and a program reading that path finds none.
///
/// Call it with NO store of this service held: minting takes the EKS Auth plane's lock.
#[must_use]
pub fn minted_projected_tokens(
    plane: Option<&AuthPlane>,
    cluster_name: &str,
    redeemers: Option<&WebIdentityRedeemers>,
    identity: &ProjectedIdentity,
    files: &[ProjectedTokenFile],
    now: SystemTime,
) -> Vec<(String, String)> {
    let mut written = Vec::new();
    for file in files.iter().take(MAX_PROJECTED_TOKENS_PER_CONTAINER) {
        // The instant the token expires, which is the issuance plus the window the source
        // asked for. A window the clock cannot hold is one no instant follows, so nothing
        // is projected for it — the same answer a token this plane would not issue gets.
        let Some(expires_at) = now.checked_add(file.lifetime) else {
            continue;
        };
        let plan = TokenPlan {
            namespace: identity.namespace.clone(),
            service_account: identity.service_account.clone(),
            service_account_uid: identity.service_account_uid.clone(),
            // A projected token of a pod's volume IS bound to that pod — the kubelet
            // asks for it on the pod's behalf — so it carries the pod's name and uid,
            // which is what the session tags of the exchange then report.
            pod_name: Some(identity.pod_name.clone()),
            pod_uid: Some(identity.pod_uid.clone()),
            audiences: vec![file.audience.clone()],
            issued_at: now,
            expires_at,
        };
        if let Some(token) =
            super::pod_identity_plane::issue_service_account_token(plane, cluster_name, &plan, redeemers)
        {
            written.push((file.path.clone(), token));
        }
    }
    written
}

/// The AWS CLI one pod's containers run, and the seam its calls travel over.
///
/// Built once per pod whose containers are owed their start
/// ([`super::kubernetes_container_run`]) and shared with the session performing each
/// container's program, which is why it holds no mutable state of its own.
#[derive(Clone)]
pub struct PodContainerAwsCli {
    /// The in-process callback every call — the credential exchange and the call it was
    /// made for — is dispatched through.
    callback: ::smithy_server_runtime::EmbeddedEmulator,
    /// The async runtime that dispatch is driven on. A container's program runs on a
    /// blocking thread, not on a worker of this runtime, so a call is driven by blocking
    /// that thread on this handle.
    runtime: ::tokio::runtime::Handle,
    /// The Region a command line naming none makes its calls in, which is the Region the
    /// cluster runs in.
    region: String,
    /// The cluster the pod runs in, which is the cluster the pod identity exchange is
    /// addressed to.
    cluster_name: String,
    /// The name the web identity exchange's session is asked for, which is the pod's own
    /// name: a role session is named for the workload that assumed the role.
    session_name: String,
}

/// Prints the Region and the cluster this CLI is addressed to and NOTHING of what its
/// calls present, so no credential can reach a log through a debug form of this type or
/// of anything holding one.
impl ::std::fmt::Debug for PodContainerAwsCli {
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        formatter
            .debug_struct("PodContainerAwsCli")
            .field("region", &self.region)
            .field("cluster_name", &self.cluster_name)
            .finish_non_exhaustive()
    }
}

impl PodContainerAwsCli {
    /// The CLI the containers of the pod `pod_name` in the cluster `cluster_name` of
    /// `region` get, reaching the account's services over `callback`.
    ///
    /// `None` where there is no runtime to drive a call on, which is a container whose
    /// session then provides no such program at all rather than one whose calls go
    /// nowhere.
    #[must_use]
    pub fn new(
        callback: ::smithy_server_runtime::EmbeddedEmulator,
        region: &str,
        cluster_name: &str,
        pod_name: &str,
    ) -> Option<Self> {
        let runtime = ::tokio::runtime::Handle::try_current().ok()?;
        Some(Self {
            callback,
            runtime,
            region: region.to_string(),
            cluster_name: cluster_name.to_string(),
            session_name: pod_name.to_string(),
        })
    }

    /// This CLI as the programs a container's environment provides.
    #[must_use]
    pub fn programs(&self) -> Box<dyn EnvironmentPrograms> {
        Box::new(self.clone())
    }
}

/// Whether the command `name` is the AWS CLI, which is what makes it a program a
/// container of this emulator runs
/// ([`super::kubernetes_container_run::performable_program`]).
#[must_use]
pub fn is_the_aws_cli(name: &str) -> bool {
    name == CLI_PROGRAM
}

/// What the node's kubelet put in ONE container for its program to reach AWS with: the
/// projected service account tokens it wrote into that container's file system, and the
/// AWS CLI the program's calls are made with.
///
/// One value rather than two parameters, because they are one thing — what the container
/// has to resolve a credential at all — and the container run is handed it whole.
#[derive(Debug, Clone, Copy)]
pub struct ContainerAwsDelivery<'a> {
    /// The `(path, token)` pairs the kubelet wrote, as
    /// [`minted_projected_tokens`] answered them; empty for a container that mounts no
    /// projected token.
    pub tokens: &'a [(String, String)],
    /// The CLI the container's program invokes, and `None` for a container whose session
    /// provides no such program at all ([`PodContainerAwsCli::new`]).
    pub cli: Option<&'a PodContainerAwsCli>,
}

/// The value the container's environment holds for `name`, and `None` for a variable it
/// does not carry — or carries with no value, which names nothing.
fn stated<'a>(environment: &'a BTreeMap<String, String>, name: &str) -> Option<&'a str> {
    environment
        .get(name)
        .map(String::as_str)
        .filter(|value| !value.is_empty())
}

impl EnvironmentPrograms for PodContainerAwsCli {
    /// The invocation performed for a caller that asks this form: reporting what the
    /// command wrote to standard output alone.
    fn run(
        &self,
        name: &str,
        arguments: &[String],
        files: &mut dyn ProgramFiles,
    ) -> Option<ProgramOutcome> {
        let environment = BTreeMap::new();
        let invocation = ProgramInvocation {
            name,
            arguments,
            standard_input: None,
            working_directory: "",
            environment: &environment,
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
        // A program named by its absolute path is the same program, as a shell resolving
        // a name on `PATH` finds.
        let name = invocation
            .name
            .rsplit('/')
            .next()
            .unwrap_or(invocation.name);
        if !is_the_aws_cli(name) {
            return None;
        }
        // The Region the calls go to is the one the command line names, and the cluster's
        // own for a line naming none — the CLI's own reading of that option.
        let region = cli::requested_region(invocation.arguments)
            .unwrap_or_else(|| self.region.clone());
        // The IDENTITY the container's calls are made as, which is the one command of the
        // token service's group this program performs.
        if let Some(call) = sts_cli::requested_get_caller_identity(invocation.arguments) {
            return Some(self.performed_identity_report(&call, &region, invocation, files));
        }
        if let Some(call) = cli::requested_api(invocation.arguments) {
            return Some(self.performed_api(&call.operation, &region, invocation, files));
        }
        // Every other invocation of this program — another command group, another command
        // of these groups, a form they do not take — is one this container performs
        // nothing of, which the session reports as a command it could not run.
        let requested = cli::requested(invocation.arguments)?;
        Some(self.performed_transfer(&requested, &region, invocation, files))
    }

    /// A transfer whose destination is the command's own standard output writes the
    /// object's BYTES there, so nothing is added after the last of them
    /// ([`EnvironmentPrograms::writes_trailing_newline`]) — which is what makes the bytes a
    /// pod read the object's own rather than the object's with a line terminator after it.
    /// Every other invocation of this program writes LINES.
    fn writes_trailing_newline(&self, name: &str, arguments: &[String]) -> bool {
        let name = name.rsplit('/').next().unwrap_or(name);
        !is_the_aws_cli(name) || !streams_the_payload(arguments)
    }
}

/// Whether the command line `arguments` names a transfer whose DESTINATION is the
/// command's own standard output, which is the one form of this program that writes bytes
/// rather than lines.
fn streams_the_payload(arguments: &[String]) -> bool {
    matches!(
        cli::requested(arguments),
        Some(Requested::Carry {
            to: Location::Stream,
            ..
        })
    )
}

/// The payload of such a transfer as the PIECES the session writes it in: what it splits
/// into on a line terminator, so the bytes the session writes — the pieces joined by that
/// terminator, with nothing after the last — are the payload itself, whether or not it ends
/// with one.
fn payload_pieces(payload: &str) -> Vec<String> {
    payload.split('\n').map(str::to_string).collect()
}

impl PodContainerAwsCli {
    /// Perform one REPORT of the identity this container's calls are made as
    /// (`aws sts get-caller-identity`) and answer what the CLI reports for it.
    ///
    /// The call is signed as the credential the container's own variables resolve,
    /// exactly as this module's object calls are, so the identity reported is the one the
    /// emulator's own token service resolves for that credential — the session of the
    /// role the pod's identity binds — rather than anything decided here. A container
    /// resolving no credential at all makes no call and reports that
    /// ([`NO_CREDENTIAL_LOCATED`]), which is the CLI's own failure.
    fn performed_identity_report(
        &self,
        call: &sts_cli::GetCallerIdentityCall,
        default_region: &str,
        invocation: &ProgramInvocation<'_>,
        files: &mut dyn ProgramFiles,
    ) -> ProgramStreams {
        let region = call.region.as_deref().unwrap_or(default_region);
        let credential = match self.signing_as(invocation, files, region) {
            Ok(credential) => credential,
            Err(detail) => return failed(cli_options::COMMAND_ERROR, &detail),
        };
        let client = ::service_common::sts_client::sts_client_signed_as(
            &self.callback,
            region,
            credential.for_token_service(),
        );
        reported(self.made(sts_cli::read_caller_identity(&client, call)))
    }

    /// Perform one LOW-LEVEL call (`aws s3api …`) and answer what the CLI reports for
    /// it: the response document on standard output, or the refusal on standard error
    /// with the status a refusal gives the command ([`API_SERVICE_ERROR`]).
    fn performed_api(
        &self,
        operation: &ApiOperation,
        region: &str,
        invocation: &ProgramInvocation<'_>,
        files: &mut dyn ProgramFiles,
    ) -> ProgramStreams {
        let client = match self.object_client(invocation, files, region) {
            Ok(client) => client,
            Err(detail) => return failed(API_COMMAND_ERROR, &detail),
        };
        let answered = match operation {
            ApiOperation::PutObject {
                target,
                body,
                content_type,
            } => {
                // The bytes the write carries are the file the command names — the file
                // itself, whatever is in it; an invocation naming none writes an empty
                // object, which is what that form does.
                let contents = match body {
                    Some(path) => match files.read_bytes(path) {
                        Some(held) => held,
                        None => {
                            return failed(
                                API_COMMAND_ERROR,
                                &format!("The user-provided path {path} does not exist."),
                            )
                        }
                    },
                    None => Vec::new(),
                };
                self.made(cli::put_object_api_bytes(
                    &client,
                    target,
                    &contents,
                    content_type.as_deref(),
                    max_transferred_bytes(),
                ))
            }
            ApiOperation::GetObject { source, outfile } => {
                match self.made(cli::get_object_api_bytes(
                    &client,
                    source,
                    max_transferred_bytes(),
                )) {
                    // The bytes go to the local path the command named, and the document
                    // the CLI prints is what the service answered about the object.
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
                self.made(cli::head_object_api(&client, target))
            }
            ApiOperation::DeleteObject { target } => self
                .made(cli::delete_object(&client, target))
                .map(|()| String::new()),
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

    /// Perform one asked-for TRANSFER (`aws s3 cp|mv|rm …`) and answer what the CLI
    /// reports for it.
    fn performed_transfer(
        &self,
        requested: &Requested,
        region: &str,
        invocation: &ProgramInvocation<'_>,
        files: &mut dyn ProgramFiles,
    ) -> ProgramStreams {
        let word = requested.reported_word();
        let shown = requested.shown();
        let client = match self.object_client(invocation, files, region) {
            Ok(client) => client,
            Err(detail) => {
                return failed(TRANSFER_FAILED, &format!("{word} failed: {shown} {detail}"))
            }
        };
        match self.transferred(&client, requested, invocation.standard_input, files) {
            // A download to the command's own standard OUTPUT writes the object's bytes
            // there and NOTHING ELSE — no line terminator after the last of them, which is
            // why the pieces of the payload are stated as they are
            // ([`Self::writes_trailing_newline`]): they are the bytes the stage after it
            // reads.
            Ok(Some(text)) => ProgramStreams {
                status: TRANSFER_SUCCEEDED,
                output: payload_pieces(&text),
                errors: Vec::new(),
            },
            Ok(None) => ProgramStreams {
                status: TRANSFER_SUCCEEDED,
                output: vec![format!("{word}: {shown}")],
                errors: Vec::new(),
            },
            // The CLI reports a transfer it could not make on its standard error, naming
            // what it was doing, the two ends and what stopped it.
            Err(detail) => failed(TRANSFER_FAILED, &format!("{word} failed: {shown} {detail}")),
        }
    }

    /// The transfer itself; `Ok(Some(text))` is one whose destination is the command's
    /// own standard output.
    fn transferred(
        &self,
        client: &::aws_sdk_s3::Client,
        requested: &Requested,
        standard_input: Option<&str>,
        files: &mut dyn ProgramFiles,
    ) -> Result<Option<String>, String> {
        let (from, to, taking_source_away) = match requested {
            Requested::Remove { target } => {
                self.made(cli::delete_object(client, target))?;
                return Ok(None);
            }
            Requested::Carry {
                from,
                to,
                taking_source_away,
            } => (from, to, *taking_source_away),
        };
        let streamed = self.copied(client, from, to, standard_input, files)?;
        // `mv` takes the source away once the destination holds it, so a move that could
        // not be completed leaves the file where it was.
        if taking_source_away {
            match from {
                Location::Object(object) => {
                    self.made(cli::delete_object(client, object))?;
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

    /// Carry the object or file at `from` to `to`, or answer why it was not carried.
    fn copied(
        &self,
        client: &::aws_sdk_s3::Client,
        from: &Location,
        to: &Location,
        standard_input: Option<&str>,
        files: &mut dyn ProgramFiles,
    ) -> Result<Option<String>, String> {
        match (from, to) {
            (Location::Object(source), Location::Object(destination)) => {
                self.made(cli::copy_object(client, source, destination))?;
                Ok(None)
            }
            (Location::Local(path), Location::Object(destination)) => {
                let contents = files
                    .read_bytes(path)
                    .ok_or_else(|| format!("The user-provided path {path} does not exist."))?;
                self.put(client, destination, &contents)?;
                Ok(None)
            }
            (Location::Object(source), Location::Local(path)) => {
                let contents = self.get(client, source)?;
                if !files.write_bytes(path, &contents) {
                    return Err(format!("The file {path} was not written."));
                }
                Ok(None)
            }
            // An upload FROM the command's own standard input carries what the stage
            // before it wrote. A command given no standard input at all carries nothing,
            // so nothing is written: an empty object would be a write it never made.
            (Location::Stream, Location::Object(destination)) => {
                let contents = standard_input.ok_or_else(|| {
                    "The command was given no standard input to upload.".to_string()
                })?;
                self.put(client, destination, contents.as_bytes())?;
                Ok(None)
            }
            // A download TO it answers the object's own text, which the caller writes onto
            // that stream — an object that is no text is no stream of a shell's, and is
            // reported as the transfer it could not make.
            (Location::Object(source), Location::Stream) => self
                .get(client, source)
                .and_then(|contents| {
                    String::from_utf8(contents)
                        .map_err(|_| "The object is not text, so nothing was written.".to_string())
                })
                .map(Some),
            // Filtered out by the shared parse: a transfer with no end in the object store
            // is not one this program performs.
            (Location::Local(_) | Location::Stream, Location::Local(_) | Location::Stream) => {
                Err("This command performs no transfer that does not reach Amazon S3.".to_string())
            }
        }
    }

    /// The object's own bytes, bounded by [`max_transferred_bytes`].
    fn get(
        &self,
        client: &::aws_sdk_s3::Client,
        address: &ObjectAddress,
    ) -> Result<Vec<u8>, String> {
        self.made(cli::get_object_bytes(
            client,
            address,
            max_transferred_bytes(),
        ))
    }

    /// Write `contents` as the object at `address`, up to the same bound.
    fn put(
        &self,
        client: &::aws_sdk_s3::Client,
        address: &ObjectAddress,
        contents: &[u8],
    ) -> Result<(), String> {
        self.made(cli::put_object_write(
            client,
            address,
            contents,
            max_transferred_bytes(),
        ))
    }

    /// The Amazon S3 client this command's calls are made with, addressed to `region`:
    /// the in-process transport, signed as the credential the container's own variables
    /// resolve.
    fn object_client(
        &self,
        invocation: &ProgramInvocation<'_>,
        files: &mut dyn ProgramFiles,
        region: &str,
    ) -> Result<::aws_sdk_s3::Client, String> {
        let credential = self.signing_as(invocation, files, region)?;
        Ok(::service_common::s3_client::s3_client_signed_as(
            &self.callback,
            region,
            credential.for_object_store(),
        ))
    }

    /// DRIVE one call of this program and answer what it came to, inside [`CALL_BUDGET`].
    ///
    /// The ONE place a call of a container's command line is driven, whichever service it
    /// addresses: on the async runtime, by blocking this thread on it — which is the
    /// blocking thread the container's program runs on and never a worker of that
    /// runtime.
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

    /// The credential every client above signs with: the one the CONTAINER's own
    /// variables resolve, through the exchange each family stands for (see the module
    /// docs).
    ///
    /// `Err` is what the CLI reports instead of making the call: the words it reports
    /// when it can locate no credential at all, and the refusal the owning service worded
    /// for an exchange it would not make.
    fn signing_as(
        &self,
        invocation: &ProgramInvocation<'_>,
        files: &mut dyn ProgramFiles,
        region: &str,
    ) -> Result<VendedCredential, String> {
        let environment = invocation.environment;
        // The container-credential family: the whole URI a credential is fetched from and
        // the file whose contents authorize the fetch. The URI has to be the one the agent
        // of this cluster answers at, since nothing else serves that exchange.
        let fetched_from = stated(environment, &credential_uri_variable());
        let authorized_with = stated(environment, &authorization_token_file_variable());
        if let (Some(uri), Some(path)) = (fetched_from, authorized_with) {
            if uri == agent_credential_uri() {
                let token = files
                    .read(path)
                    .ok_or_else(|| NO_CREDENTIAL_LOCATED.to_string())?;
                return self.pod_identity_credential(&token, region);
            }
        }
        // ... and the web identity family: the role to assume and the file the identity
        // token is read from.
        let role_arn = stated(environment, ROLE_ARN_VARIABLE);
        let token_file = stated(environment, WEB_IDENTITY_TOKEN_FILE_VARIABLE);
        if let (Some(role_arn), Some(path)) = (role_arn, token_file) {
            let token = files
                .read(path)
                .ok_or_else(|| NO_CREDENTIAL_LOCATED.to_string())?;
            return self.web_identity_credential(role_arn, &token, region);
        }
        Err(NO_CREDENTIAL_LOCATED.to_string())
    }

    /// Present `token` to `AssumeRoleForPodIdentity` for this cluster and answer the
    /// credentials it vends — the session of the role the cluster's pod identity
    /// association binds the pod's service account to.
    ///
    /// Nothing of the decision is taken here: the exchange is answered by the service
    /// that holds the cluster's associations and the record of what its API server
    /// issued, so a refusal is reported in the CLI's words for one the service worded.
    fn pod_identity_credential(
        &self,
        token: &str,
        region: &str,
    ) -> Result<VendedCredential, String> {
        let client = ::service_common::eks_auth_client::eks_auth_client(&self.callback, region);
        let cluster_name = self.cluster_name.clone();
        let token = token.trim().to_string();
        let vended = self.made(async move {
            client
                .assume_role_for_pod_identity()
                .cluster_name(cluster_name)
                .token(token)
                .send()
                .await
                .map_err(|error| {
                    cli::store_answered(ASSUME_ROLE_FOR_POD_IDENTITY_OPERATION, &error)
                })
        })?;
        let credentials = vended
            .credentials
            .ok_or_else(|| NO_CREDENTIAL_LOCATED.to_string())?;
        Ok(VendedCredential {
            access_key_id: credentials.access_key_id,
            secret_access_key: credentials.secret_access_key,
            session_token: Some(credentials.session_token),
            source: POD_IDENTITY_CREDENTIAL_SOURCE,
        })
    }

    /// Present `token` to `sts:AssumeRoleWithWebIdentity` for the role `role_arn` and
    /// answer the credentials it vends — a session of that role, which is what IAM roles
    /// for service accounts hands a pod.
    fn web_identity_credential(
        &self,
        role_arn: &str,
        token: &str,
        region: &str,
    ) -> Result<VendedCredential, String> {
        let client = ::service_common::sts_client::sts_client(&self.callback, region);
        let role_arn = role_arn.to_string();
        let session_name = self.session_name.clone();
        let token = token.trim().to_string();
        let vended = self.made(async move {
            client
                .assume_role_with_web_identity()
                .role_arn(role_arn)
                .role_session_name(session_name)
                .web_identity_token(token)
                .send()
                .await
                .map_err(|error| {
                    cli::store_answered(ASSUME_ROLE_WITH_WEB_IDENTITY_OPERATION, &error)
                })
        })?;
        let credentials = vended
            .credentials
            .ok_or_else(|| NO_CREDENTIAL_LOCATED.to_string())?;
        Ok(VendedCredential {
            access_key_id: credentials.access_key_id,
            secret_access_key: credentials.secret_access_key,
            session_token: Some(credentials.session_token),
            source: WEB_IDENTITY_CREDENTIAL_SOURCE,
        })
    }
}

/// ONE credential a container's command line signs its calls with, as the exchange
/// vended it.
///
/// Held by host code for the length of one command: it is in no variable of the session,
/// in no file of its tree and in nothing the program writes.
struct VendedCredential {
    access_key_id: String,
    secret_access_key: String,
    /// The session token of a temporary credential, which every session an exchange
    /// vends carries.
    session_token: Option<String>,
    /// What the credential names as its source, which never travels on the wire.
    source: &'static str,
}

/// Prints NOTHING of the credential, whichever way this value is reached.
impl ::std::fmt::Debug for VendedCredential {
    fn fmt(&self, formatter: &mut ::std::fmt::Formatter<'_>) -> ::std::fmt::Result {
        formatter
            .debug_struct("VendedCredential")
            .field("source", &self.source)
            .finish_non_exhaustive()
    }
}

impl VendedCredential {
    /// The same credential as the object store's client takes it.
    fn for_object_store(&self) -> ::aws_sdk_s3::config::Credentials {
        ::aws_sdk_s3::config::Credentials::new(
            self.access_key_id.clone(),
            self.secret_access_key.clone(),
            self.session_token.clone(),
            None,
            self.source,
        )
    }

    /// The same credential as the token service's client takes it.
    fn for_token_service(&self) -> ::aws_sdk_sts::config::Credentials {
        ::aws_sdk_sts::config::Credentials::new(
            self.access_key_id.clone(),
            self.secret_access_key.clone(),
            self.session_token.clone(),
            None,
            self.source,
        )
    }
}

/// What the CLI reports for ONE call whose answer is a DOCUMENT: the document on standard
/// output and the status of a call that was made, or what the service answered about a
/// call it refused on standard error with the status a service error gives the command.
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

/// What the command reports for a call it could not make: the sentence on standard error
/// and the status the CLI exits with, and nothing on standard output — no output is
/// written for work nothing performed.
fn failed(status: i32, detail: &str) -> ProgramStreams {
    ProgramStreams {
        status,
        output: Vec::new(),
        errors: lines(detail),
    }
}

/// `written` as the LINES the session takes it in, with nothing reported for an empty
/// answer.
fn lines(written: &str) -> Vec<String> {
    written
        .trim_end_matches('\n')
        .split('\n')
        .filter(|line| !line.is_empty())
        .map(str::to_string)
        .collect()
}
