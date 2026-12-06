// SPDX-License-Identifier: CC0-1.0

//! The SERVER a pod's container starts, and what it answers at the pod's own address.
//!
//! # The rule this module implements
//!
//! A workload a client deploys to a cluster is usually there to SERVE: the container's program
//! is a web server run in the FOREGROUND (`httpd -f -p 8080 -h /www`, `nginx -g 'daemon off;'`,
//! an interpreter's own HTTP server module), and such a program does not return. Two things
//! follow, and both are what a client observes:
//!
//! * the container RUNS for as long as the pod does. `Pod$status.phase` is `Running` while "at
//!   least one container is still running", and a container the node started and whose program
//!   has not ended reports `running` with no exit status at all — so the pod reaches `Running`
//!   with `ContainersReady` and `Ready` true, which is what every client that deploys a
//!   workload waits for ([`super::kubernetes_container_run::ContainerRun::Serving`]);
//! * the server ANSWERS at the pod's address on the port it listens on. A pod's address is "an
//!   IP address allocated to the pod. Routable at least within the cluster" and on Amazon EKS
//!   it is a secondary private address of its node's own elastic network interface
//!   ([`super::kubernetes_pod_addressing`]) — the very address a load balancer registers as an
//!   `ip` target of a Kubernetes workload — so the server is published at that address and port
//!   in the register the workloads of this emulator are reached through
//!   ([`::service_common::served_http_addresses`]), which is where whatever sends that address
//!   traffic resolves it.
//!
//! # What is real here, and what is not claimed
//!
//! Nothing here opens a socket, starts a process or reaches a host path. WHICH server an
//! invocation names, where it listens and which directory it serves is the ONE reading this
//! workspace has ([`::service_common::static_web_servers`]), shared with the Amazon EC2 guest
//! that installs those servers as packages and the Amazon ECS container that runs them out of
//! the same images; what the server ANSWERS for a request is that same workspace's one reading
//! of a static server
//! ([`::service_com_amazonaws_ec2_amazonec2::state::guest_services::served_by`]), over the
//! DOCUMENTS the container's own program wrote — the file the request's path names under the
//! directory the server serves, or the status a static server answers when the directory holds
//! no such file. A path nothing wrote is a path nothing answers for, and a port no server of
//! the pod listens on is a port nothing answers at.
//!
//! The documents are read as the directory stood when the server STARTED, which is when the
//! program that started it stopped writing: the server IS that program. It is PUBLISHED where
//! the pod's run is RECORDED ([`StartedServer::listen`]), so the server listening at a pod's
//! address is the one of the run that pod carries — and what keeps it there is held on that
//! record, so a pod that is given up leaves nothing listening behind it. A pod the cluster's
//! networking plugin has not addressed yet is reached by nothing, so its server is published
//! nowhere — the program runs all the same, exactly as a program inside a pod nothing can
//! address does.
//!
//! # Bounds
//!
//! How many documents one server reads, how many directories it walks into and how deep it goes
//! are this emulator's own figures ([`MAX_SERVED_FILES`], [`MAX_SERVED_DIRECTORIES`],
//! [`MAX_SERVED_DEPTH`]): the tree is this process's memory and the program that wrote it is a
//! caller's, so the walk's cost cannot be made to follow what a manifest asked for. What the
//! documents themselves weigh is bounded before they are read at all: they are files of the
//! session the container's program ran in, which holds each file and its whole tree to that
//! session's own ceilings (`::service_common::posix_shell_session::Bounds`).

use ::std::collections::BTreeMap;
use ::std::sync::{Arc, Mutex};
use ::std::time::SystemTime;

use ::service_com_amazonaws_ec2_amazonec2::state::guest_services::{served_by, GuestServer};
use ::service_common::posix_shell_session::{
    EnvironmentPrograms, ProgramFiles, ProgramInvocation, ProgramOutcome, ProgramStreams,
};
use ::service_common::served_http_addresses::{
    AddressAnswer, ServedAddressHandle, ServesHttp,
};
use ::service_common::static_web_servers::{self, StartingServer};

/// The register a pod's server is published in, re-exported: there is ONE register of the
/// `address:port` pairs every workload of this emulator answers an HTTP request at
/// ([`::service_common::served_http_addresses`]), so reaching it through this module is reaching
/// that same one — which is how a caller holding this cluster reads back what is listening at
/// one of its pods' addresses.
pub use ::service_common::served_http_addresses::ServedAddresses;

/// How many documents of the container's tree ONE server reads.
///
/// EMULATOR ceiling: the tree is this process's memory and the program that wrote it is a
/// caller's, so what one server holds is bounded here rather than by what that program wrote.
pub const MAX_SERVED_FILES: usize = 256;

/// How deep under the document root one server reads, for the same reason: a path deeper than
/// this is not read, so no tree a program writes makes this walk unbounded.
pub const MAX_SERVED_DEPTH: usize = 32;

/// How many DIRECTORIES under the document root one server walks into, for the same reason: a
/// tree whose every entry is a directory holds no file to stop the walk at [`MAX_SERVED_FILES`].
pub const MAX_SERVED_DIRECTORIES: usize = 256;

/// The directory a container's program runs in, which is what an invocation naming no directory
/// of its own serves ([`::service_common::static_web_servers::served_module`]).
///
/// The root of the container's own tree: a pod's container declares no working directory of its
/// own in the specs this emulator admits, so the one a container runtime starts a program in is
/// the one the image states, and the root is what this emulator holds for it.
const CONTAINER_WORKING_DIRECTORY: &str = "/";

/// The status a server that STARTED answers its invocation with.
///
/// The program is still running, so it has exited with nothing: this is the status the command
/// carrying it reports while it runs, which is the status a shell reports for a command that is
/// doing what it was asked.
const SERVER_STARTED: i32 = 0;

/// The server one container of a pod STARTED: what it serves, where it listens, and what keeps
/// it reachable.
#[derive(Debug, Clone)]
pub struct StartedServer {
    /// Which server it is, where it listens and the directory it serves, as the pod's own
    /// address answers for it.
    server: GuestServer,
    /// The documents of that directory, as they stood when the server started — which is when
    /// the program that started it stopped writing, because the server IS that program.
    documents: BTreeMap<String, String>,
    /// What keeps it in the register of the addresses this emulator's workloads are reached at:
    /// dropping it is the server stopping, so a pod whose record is gone leaves nothing
    /// listening behind it. `None` until the pod's record is the one that STANDS
    /// ([`Self::listen`]), and for a pod the cluster's networking plugin has not addressed.
    ///
    /// Held behind a counted reference because the pod's run record is cloned the way every
    /// other record of this store is, and a clone of a record must not un-listen the server the
    /// record it was copied from still reports.
    listening: Option<Arc<ServedAddressHandle>>,
}

impl StartedServer {
    /// The server's own name, as the catalog names it.
    #[must_use]
    pub fn program(&self) -> &str {
        &self.server.program
    }

    /// The port it listens on, which is the port of the pod's address it answers at.
    #[must_use]
    pub fn port(&self) -> i32 {
        self.server.port
    }

    /// The directory it serves.
    #[must_use]
    pub fn document_root(&self) -> &str {
        &self.server.document_root
    }

    /// Publish this server at `address` in `addresses`, so a request there is answered by it.
    ///
    /// Done where the pod's run is RECORDED rather than where the program was performed: a pod
    /// whose containers two requests performed at once keeps the outcome one of them recorded
    /// ([`super::kubernetes_container_run`]), and it is that record's server that is listening —
    /// the other one was never the pod's.
    ///
    /// A pod this emulator holds no address for, and an engine that vends no register, leave it
    /// published nowhere: such a server is reached by nothing rather than announced at an
    /// address nothing routes to. Publishing it again replaces nothing: the handle is taken
    /// first, so the record holds exactly one.
    pub fn listen(&mut self, address: Option<&str>, addresses: Option<&ServedAddresses>) {
        self.listening = None;
        let (Some(address), Some(addresses)) = (address, addresses) else {
            return;
        };
        self.listening = Some(Arc::new(addresses.publish(
            address,
            self.server.port,
            Arc::new(PodStaticServer {
                server: self.server.clone(),
                documents: self.documents.clone(),
            }),
        )));
    }
}

/// Where a server one pod's containers start is REACHED: the address the cluster's networking
/// plugin gave that pod.
///
/// A SNAPSHOT, read off the pod while the store is held and then carried to where the
/// container's program is performed, which happens with no store of this service held
/// ([`super::kubernetes_container_run`]).
#[derive(Debug, Clone, Default)]
pub struct PodServing {
    /// The pod's own address, and `None` for a pod the plugin has not addressed yet.
    address: Option<String>,
}

impl PodServing {
    /// The serving of a pod addressed `address`.
    #[must_use]
    pub fn new(address: Option<String>) -> Self {
        Self { address }
    }

    /// The PROGRAMS a container of this pod runs beside the shell's own catalog: the static web
    /// servers of this workspace's catalog, which such a container's command starts.
    ///
    /// `started` is where what the container started is recorded, so the kubelet that performed
    /// the program reads back which server it is now running
    /// ([`super::kubernetes_container_run`]).
    #[must_use]
    pub fn programs(
        &self,
        started: Arc<Mutex<Vec<StartedServer>>>,
    ) -> Box<dyn EnvironmentPrograms> {
        Box::new(ContainerServers {
            serving: self.clone(),
            started,
        })
    }
}

/// Whether the argument vector `program` names a SERVER of this workspace's catalog, which is
/// what makes it a program a container of this emulator runs
/// ([`super::kubernetes_container_run::performable_program`]).
#[must_use]
pub fn starts_a_server(program: &[String]) -> bool {
    server_started_by(program).is_some()
}

/// The server the argument vector `program` starts, and `None` for a vector that starts none.
fn server_started_by(program: &[String]) -> Option<StartingServer> {
    let (name, arguments) = program.split_first()?;
    static_web_servers::server_started_by(name, arguments, CONTAINER_WORKING_DIRECTORY)
}

/// The static web servers a container of a pod runs, as the programs its environment provides.
#[derive(Debug)]
struct ContainerServers {
    /// Where a server one of them starts is reached.
    serving: PodServing,
    /// What this container has STARTED, which is what the kubelet reads back.
    started: Arc<Mutex<Vec<StartedServer>>>,
}

impl EnvironmentPrograms for ContainerServers {
    fn run(
        &self,
        name: &str,
        arguments: &[String],
        files: &mut dyn ProgramFiles,
    ) -> Option<ProgramOutcome> {
        let (status, written) = self.start(name, arguments, files)?;
        Some(ProgramOutcome {
            status,
            // What the server writes on its own standard output; what it writes as a
            // diagnostic is the other stream's ([`Self::run_invocation`], which is the form the
            // session asks).
            output: written
                .into_iter()
                .filter(|line| !line.to_error)
                .map(|line| line.text)
                .collect(),
        })
    }

    fn run_invocation(
        &self,
        invocation: &ProgramInvocation<'_>,
        files: &mut dyn ProgramFiles,
    ) -> Option<ProgramStreams> {
        let (status, written) = self.start(invocation.name, invocation.arguments, files)?;
        let mut streams = ProgramStreams {
            status,
            ..ProgramStreams::default()
        };
        for line in written {
            // Each server writes its own startup lines to its own stream, which is where the
            // shared reading of that output puts them.
            if line.to_error {
                streams.errors.push(line.text);
            } else {
                streams.output.push(line.text);
            }
        }
        Some(streams)
    }

    /// A server run in the FOREGROUND does not return, so it holds the program that started
    /// it: nothing written after it is performed.
    fn runs_on(&self, name: &str, arguments: &[String]) -> bool {
        static_web_servers::server_started_by(name, arguments, CONTAINER_WORKING_DIRECTORY)
            .is_some()
    }
}

impl ContainerServers {
    /// START the server `name` with `arguments` names: the status it answers while it runs and
    /// the lines it writes as it starts — and `None` for a command that starts no server of
    /// this catalog, which is a program this environment provides none of.
    fn start(
        &self,
        name: &str,
        arguments: &[String],
        files: &mut dyn ProgramFiles,
    ) -> Option<(i32, Vec<static_web_servers::StartupLine>)> {
        let starting =
            static_web_servers::server_started_by(name, arguments, CONTAINER_WORKING_DIRECTORY)?;
        let document_root = served_directory(&starting, files);
        let documents = documents_under(files, &document_root);
        let written = static_web_servers::startup_output(
            &starting,
            SystemTime::now(),
            self.serving.address.as_deref().unwrap_or_default(),
        );
        if let Ok(mut started) = self.started.lock() {
            started.push(StartedServer {
                server: GuestServer {
                    program: starting.program.clone(),
                    port: starting.port,
                    document_root,
                    lists_directories: starting.lists_directories,
                },
                documents,
                // It is PUBLISHED where the pod's run is recorded, which is where the outcome
                // that stands is decided ([`StartedServer::listen`]).
                listening: None,
            });
        }
        Some((SERVER_STARTED, written))
    }
}

/// The directory `starting` serves in this container: the first of its candidates the
/// container's own tree HOLDS as a directory, and the first candidate otherwise — which then
/// holds nothing, so the server answers nothing for every path.
fn served_directory(starting: &StartingServer, files: &dyn ProgramFiles) -> String {
    starting
        .document_roots
        .iter()
        .find(|root| !files.entries_in(root).is_empty())
        .or_else(|| starting.document_roots.first())
        .cloned()
        .unwrap_or_default()
}

/// The documents under `root`, by their absolute path — what a server serving that directory
/// can answer with.
///
/// Read off the container's own tree, so every entry is one the container's program really
/// wrote, and bounded by [`MAX_SERVED_FILES`], [`MAX_SERVED_DIRECTORIES`] and
/// [`MAX_SERVED_DEPTH`]. A path the tree answers a READ for is a file; one it holds entries
/// under is a directory, which is how a tree whose paths are keys reports the two.
///
/// The walk is over the tree as the ENVIRONMENT's programs reach it
/// ([`ProgramFiles`]) — the seam a program the session runs is handed — which is why it is not
/// the walk the Amazon ECS container runtime makes over the seam its own file utilities use
/// (`::service_common::posix_shell_files::ShellFiles`): the same tree, reached through a
/// different trait, and neither seam offers the other's methods.
fn documents_under(files: &dyn ProgramFiles, root: &str) -> BTreeMap<String, String> {
    let mut held: BTreeMap<String, String> = BTreeMap::new();
    let mut directories: Vec<(String, usize)> = vec![(root.trim_end_matches('/').to_string(), 0)];
    let mut walked: usize = 0;
    while let Some((directory, depth)) = directories.pop() {
        walked = walked.saturating_add(1);
        if walked > MAX_SERVED_DIRECTORIES {
            return held;
        }
        for name in files.entries_in(&directory) {
            if held.len() >= MAX_SERVED_FILES {
                return held;
            }
            let path = format!("{directory}/{name}");
            match files.read(&path) {
                Some(contents) => {
                    held.insert(path, contents);
                }
                None => {
                    if depth < MAX_SERVED_DEPTH && directories.len() < MAX_SERVED_DIRECTORIES {
                        directories.push((path, depth.saturating_add(1)));
                    }
                }
            }
        }
    }
    held
}

/// One server a container of a pod is listening with, and the documents it answers out of.
#[derive(Debug)]
struct PodStaticServer {
    /// Which server it is, where it listens and the directory it serves.
    server: GuestServer,
    /// The documents of that directory, as they stood when the server started.
    documents: BTreeMap<String, String>,
}

impl ServesHttp for PodStaticServer {
    /// What this server answers, through the ONE reading of what a static server answers for a
    /// request this workspace has.
    fn serve(&self, method: &str, path: &str) -> Option<AddressAnswer> {
        let answered = served_by(&self.server, &self.documents, method, path);
        Some(AddressAnswer {
            status: answered.status,
            content_type: answered.content_type,
            body: answered.body,
        })
    }

    /// Whether the documents this server answers out of are ones this emulator HOLDS: the files
    /// the container's own program wrote into the directory the server serves.
    ///
    /// A server over a directory holding NONE of them serves whatever the IMAGE shipped there,
    /// which this emulator holds nothing of — so what it answers says nothing about the pod,
    /// and a reader that judges the workload by a status reads no verdict into it.
    fn holds_what_it_serves(&self) -> bool {
        !self.documents.is_empty()
    }
}
