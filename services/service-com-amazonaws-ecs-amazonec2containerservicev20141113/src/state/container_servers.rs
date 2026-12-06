// SPDX-License-Identifier: CC0-1.0

//! The SERVER a container's program starts, and what that server answers for a request made to
//! the task's own address on the port it listens on.
//!
//! # The rule this module implements
//!
//! A container's whole purpose is usually to SERVE something. `LoadBalancer$containerPort` is
//! "the port on the container to associate with the load balancer", and `LoadBalancer`'s own
//! documentation says what that binding is for: "the load balancer ... distributes traffic
//! across the tasks that are associated with the service" — so a task of a load-balanced
//! service has to ANSWER on that port, and what answers is the server the container's own
//! program started. The program is the container's `entryPoint`/`command`, "the command that's
//! passed to the container" ([`super::container_shell`]) — and, where the revision overrides
//! neither, the command the IMAGE itself declares, which `ContainerOverride$command` names as
//! "the default command from the Docker image" ([`image_declared_command`]). A web server
//! image's documented command is exactly an invocation of its server in the foreground, so a
//! container of such an image serves whether its revision wrote that invocation out or left the
//! image's own.
//!
//! So: a command of this catalog ([`IMAGE_WEB_SERVERS`], or the interpreter's own HTTP server
//! module through [`::service_common::static_web_servers`]) starts a server
//! that LISTENS on the port that server listens on, serving the directory it serves; the task's
//! own address is where it is reached ("tasks that use the `awsvpc` network mode are associated
//! with an elastic network interface", `LoadBalancer$targetGroupArn`), so the server is recorded
//! at that address and port ([`::service_common::served_http_addresses`]) for whatever sends the
//! task traffic — an Elastic Load Balancing v2 `forward` to the `ip` target the task occupies
//! ([`super::load_balancer_targets`]). And the server RUNS: a foreground server does not return,
//! so the command holds the container's program until the container is stopped, which is exactly
//! what keeps such a task `RUNNING` rather than ending the moment its command returned.
//!
//! # What it answers, and why that is real
//!
//! The document it serves is the container's OWN FILESYSTEM ([`super::container_filesystem`]):
//! the file the request's path names under the directory the server serves — the bytes the
//! container's own program wrote there — or the status a static server answers when that
//! directory holds no such file. A path nothing wrote and the image ships nothing at is a path
//! nothing answers for, and a port no server of the container listens on is a port nothing
//! answers at.
//!
//! A container's filesystem is the one its IMAGE provides: the files that image's own layers
//! carry, which is what a build that copied a document into the image put there
//! (`super::image_pull`'s `image_provided_files`, read off the registry holding it), and — for a
//! web server image of this emulator's own catalog — the directory its shipped configuration
//! serves WITH a page inside it
//! (`::service_common::static_web_servers::WebServerPackage::default_document`), so a container
//! that runs that image's own server and writes nothing of its own still answers its root with
//! that page — which is why a target group health-checking `/` finds such a container serving
//! and one health-checking a path the image ships nothing at does not
//! ([`StartingServer::served_documents`]). A program that writes its own document at that path
//! REPLACES the shipped one, and so does a file the image itself carries there.
//!
//! Not every path such a server answers is READ, though: the directory it serves SCRIPTS out of
//! is EXECUTED. A request naming a script under that directory runs it in the container the
//! server belongs to and is answered with what the run produced ([`super::container_cgi`]) — so
//! what a client reaches is the container's own program rather than only the documents it left
//! behind, and what the script writes to the container's filesystem stays written, which is what
//! a probe of that container reads afterwards.
//!
//! WHICH directory is read off the container's filesystem too: a server ships with one document
//! root in one image and another in the next (the Apache HTTP Server image serves
//! `/usr/local/apache2/htdocs` and the distribution's package `/var/www/html`), so the root is
//! the first of that server's documented candidates the container actually HOLDS — the one its
//! program wrote its page into — and the first candidate for a container that holds none of
//! them, which then serves nothing.
//!
//! WHICH server an invocation names, what its shipped configuration serves, and what an
//! interpreter's own HTTP server module was invoked for are the ONE reading this workspace has
//! ([`::service_common::static_web_servers`]), shared with the Amazon EC2 guest that installs
//! the same servers as packages; and the ONE reading of what a static server ANSWERS for a
//! request is [`::service_com_amazonaws_ec2_amazonec2::state::guest_services::served_by`], which
//! is also what that guest answers a request to a load balancer's target with. This module holds
//! a second copy of neither. What is its own is WHERE the server came from and where it is
//! reached: an instance's own program installs it as a package and the init system starts it,
//! while a container's image ships it, the container's command runs it, and the task's address is
//! what it answers at.
//!
//! # What a server writes when it starts
//!
//! A server that starts says so: it logs that it is up, and the container's log driver delivers
//! those lines like any other output the container's program writes ([`startup_output`]) — so a
//! task running a web server has events in its log stream before any request is made to it.
//! What is delivered is each server's OWN output, and a server whose startup output this
//! emulator does not hold writes nothing: no line is invented for it.
//!
//! # Bounds
//!
//! A server is read as the document root stood when it STARTED, which is when the program that
//! started it stopped writing: the server IS that program, so nothing of the container writes
//! to that root afterwards. How many files and how deep a tree one server reads is bounded
//! ([`MAX_SERVED_FILES`], [`MAX_SERVED_DEPTH`]), under the bound the container's layer already
//! carries ([`super::container_filesystem::CONTAINER_LAYER_LIMITS`]), and how far a command may
//! name the multi-call binary before the applet it runs is bounded too
//! ([`MAX_APPLET_INDIRECTIONS`]). Nothing here opens a socket, starts a process or reaches a
//! host path.

use std::collections::BTreeMap;

use ::service_com_amazonaws_ec2_amazonec2::state::guest_services::{served_by, GuestServer};
use ::service_common::posix_shell_files::ShellFiles;
use ::service_common::served_http_addresses::{
    AddressAnswer, ServedAddressHandle, ServedAddresses, ServesHttp,
};

/// The other kind of server a container's command starts: the one a JavaScript PROGRAM of the
/// container registers, whose answers are what that program's own handler computes rather than
/// documents read off a directory.
mod node_program;
pub use node_program::*;

/// The ENGINE such a program runs on, and the bounds one run of it is held to.
mod node_runtime;

/// How many files of the container's filesystem ONE server reads. THIS NUMBER IS THE
/// EMULATOR'S: the tree is this process's memory, and the container's own layer holds no more
/// than this anyway ([`super::container_filesystem::CONTAINER_LAYER_LIMITS`]), so a server
/// cannot be made to hold more by the program that started it.
pub const MAX_SERVED_FILES: usize = 256;

/// How deep under the document root one server reads, for the same reason as
/// [`MAX_SERVED_FILES`]: a path deeper than this is not read, so no tree a program writes can
/// make this walk unbounded.
pub const MAX_SERVED_DEPTH: usize = 32;

/// How many DIRECTORIES under the document root one server walks into, for the same reason: a
/// tree whose every entry is a directory holds no file to stop the walk at
/// [`MAX_SERVED_FILES`], and the container's own layer holds no more directories than this
/// anyway ([`super::container_filesystem::CONTAINER_LAYER_LIMITS`]).
pub const MAX_SERVED_DIRECTORIES: usize = 256;

/// WHICH server an invocation names, what its shipped configuration serves, the catalog of the
/// servers an IMAGE ships and what one WRITES as it starts are the ONE reading this workspace
/// has ([`::service_common::static_web_servers`]), shared with the Amazon EC2 guest that
/// installs the same servers as packages and with the Amazon EKS pod whose container runs them.
/// They are re-exported here because what is this crate's own is built on top of them: the
/// command an image DECLARES ([`image_declared_command`]), the files it SHIPS
/// ([`image_shipped_files`]) and where the server is published ([`ContainerServing`]).
pub use ::service_common::static_web_servers::{
    server_started_by, startup_output, ImageWebServer, StartingServer, StartupLine,
    IMAGE_WEB_SERVERS, NGINX_WORKERS_STARTED,
};

/// The command the IMAGE `image` declares, for a container whose task definition overrides
/// neither its entry point nor its command — `None` for every reference this emulator holds no
/// image of, whose own program it therefore does not invent.
///
/// `ContainerDefinition$command` is "the command that's passed to the container" and
/// `ContainerOverride$command` "the command to send to the container that overrides the DEFAULT
/// COMMAND FROM THE DOCKER IMAGE or the task definition" — so an image HAS a command of its
/// own, and a revision that names none runs it. For the official image of a server of this
/// catalog that command is documented: it is the foreground invocation the image's own
/// documentation tells a user to keep ([`IMAGE_WEB_SERVERS`]), which is why it is the same text
/// a revision writes by hand.
#[must_use]
pub fn image_declared_command(image: &str) -> Option<Vec<String>> {
    let repository = image_repository_path(image);
    IMAGE_WEB_SERVERS
        .iter()
        .find(|server| server.repositories.contains(&repository))
        .map(|server| server.image_command.iter().map(|&word| word.to_string()).collect())
}

/// The REPOSITORY one image reference names: what is left of it once the registry host the
/// reference resolves to ([`super::image_pull::registry_host`]) and the tag or digest selecting
/// which image of that repository to fetch are taken off.
///
/// The one reading of that spelling in this crate: the catalog of entry points an image
/// declares keys on it too ([`super::container_image_entry_points`]).
pub(super) fn image_repository_path(image: &str) -> &str {
    let image = image.trim();
    // A digest and a tag both name WHICH image of the repository to fetch, not the repository.
    let path = image.split_once('@').map_or(image, |(path, _)| path);
    let path = path
        .strip_prefix(super::image_pull::registry_host(image))
        .map_or(path, |rest| rest.trim_start_matches('/'));
    // The tag is what follows a `:` in the LAST segment of the path: a `:` anywhere else
    // belongs to a registry's port, which this reference's host already carried away.
    match path.rsplit_once(':') {
        Some((repository, tag)) if !tag.contains('/') => repository,
        _ => path,
    }
}

/// The files the IMAGE `image` SHIPS, by absolute path — the filesystem a container of it runs
/// over before its own program has written anything.
///
/// A container's own layer "sits over a filesystem the image provides"
/// ([`super::container_filesystem`]), and for an official web server image part of what that
/// image provides is documented: the directory its shipped configuration serves, and the page
/// that server's own distribution ships inside it
/// ([`::service_common::static_web_servers::WebServerPackage::default_document`]). So a
/// container of such an image serves its root, and a program of it can read, copy or replace
/// that page the way the image's own documentation has one do.
///
/// Empty for every reference this emulator holds no image of: what such an image provides is
/// not known, and nothing is invented for it.
#[must_use]
pub fn image_shipped_files(image: &str) -> Vec<(String, String)> {
    let repository = image_repository_path(image);
    IMAGE_WEB_SERVERS
        .iter()
        .filter(|server| server.repositories.contains(&repository))
        .filter_map(|server| {
            let package = ::service_common::static_web_servers::package_named(server.package)?;
            let root = server.image_document_root.unwrap_or(package.document_root);
            Some((
                format!(
                    "{root}/{}",
                    ::service_common::static_web_servers::INDEX_DOCUMENT
                ),
                package.default_document.to_string(),
            ))
        })
        .collect()
}

/// The files under `root`, by their absolute path — the documents a server serving that
/// directory can answer with.
///
/// Read off the container's own filesystem, so every entry is one the container's program really
/// wrote, and bounded by [`MAX_SERVED_FILES`], [`MAX_SERVED_DIRECTORIES`] and
/// [`MAX_SERVED_DEPTH`] — the files it holds, the directories it walks into and how deep it goes.
#[must_use]
pub fn files_under(files: &impl ShellFiles, root: &str) -> BTreeMap<String, String> {
    let mut held: BTreeMap<String, String> = BTreeMap::new();
    let mut directories: Vec<(String, usize)> = vec![(root.trim_end_matches('/').to_string(), 0)];
    // How many directories this walk has taken, which is what bounds the walk itself: a tree
    // whose every entry is a directory holds no file to stop it at [`MAX_SERVED_FILES`].
    let mut walked: usize = 0;
    while let Some((directory, depth)) = directories.pop() {
        walked = walked.saturating_add(1);
        if walked > MAX_SERVED_DIRECTORIES {
            return held;
        }
        for name in files.entry_names(&directory) {
            if held.len() >= MAX_SERVED_FILES {
                return held;
            }
            let path = format!("{directory}/{name}");
            if files.is_directory(&path) {
                if depth < MAX_SERVED_DEPTH && directories.len() < MAX_SERVED_DIRECTORIES {
                    directories.push((path, depth.saturating_add(1)));
                }
                continue;
            }
            if let Ok(contents) = files.read(&path) {
                held.insert(path, contents);
            }
        }
    }
    held
}

/// WHERE one container's servers are reachable: the address the task's own elastic network
/// interface holds, and the records the server is published in.
///
/// Handed to the session performing the container's program, which starts a server by
/// publishing it here ([`Self::start`]).
#[derive(Debug, Clone)]
pub struct ContainerServing {
    /// The private address of the interface the task was allocated, which is where a load
    /// balancer reaches the task.
    address: String,
    /// The records of the shared engine, where the server is published for the services that
    /// send this task traffic.
    addresses: ServedAddresses,
    /// Where the bytes the servers it starts move are accounted for
    /// ([`super::container_consumption`]) — the accounting of the container's RUN, which the
    /// collections that report its network traffic sample.
    accounting: ::std::sync::Arc<super::container_consumption::ContainerConsumption>,
}

impl ContainerServing {
    /// The serving of a container whose task is reached at `address`, publishing into
    /// `addresses`.
    #[must_use]
    pub fn new(address: String, addresses: ServedAddresses) -> Self {
        Self {
            address,
            addresses,
            accounting: ::std::sync::Arc::new(
                super::container_consumption::ContainerConsumption::new(),
            ),
        }
    }

    /// Where the servers of this container are REACHED: the address of the interface the task
    /// was allocated, which is also the address a server with no name of its own falls back to
    /// as it starts ([`startup_output`]).
    #[must_use]
    pub fn address(&self) -> &str {
        &self.address
    }

    /// This serving accounting the bytes its servers move into `accounting` — the accounting of
    /// the container's run ([`super::container_consumption`]).
    #[must_use]
    pub fn accounting_into(
        mut self,
        accounting: ::std::sync::Arc<super::container_consumption::ContainerConsumption>,
    ) -> Self {
        self.accounting = accounting;
        self
    }

    /// Start `server` over `files`, running the scripts of its CGI directory in `scripts`: the
    /// server is reachable at the task's address on its own port until the handle answered is
    /// dropped, which is the server stopping.
    ///
    /// `scripts` is the container the server EXECUTES a request under that directory in
    /// ([`super::container_cgi`]) — `None` for a server given no container to run one in, which
    /// then answers every path out of `files` alone.
    #[must_use]
    pub fn start(
        &self,
        server: GuestServer,
        files: BTreeMap<String, String>,
        scripts: Option<super::container_cgi::ContainerScripts>,
    ) -> ServedAddressHandle {
        let port = server.port;
        self.addresses.publish(
            &self.address,
            port,
            ::std::sync::Arc::new(ContainerStaticServer {
                server,
                files,
                scripts,
                accounting: ::std::sync::Arc::clone(&self.accounting),
            }),
        )
    }
}

/// One server a container is listening with, the documents it serves and the container it runs
/// the scripts of its CGI directory in.
#[derive(Debug)]
struct ContainerStaticServer {
    /// Which server it is, where it listens and the directory it serves.
    server: GuestServer,
    /// The documents of that directory, as they stood when the server started (see this
    /// module's header).
    files: BTreeMap<String, String>,
    /// The container a request under the server's CGI directory is EXECUTED in
    /// ([`super::container_cgi`]) — the container's own live filesystem and its program's
    /// environment — and `None` for a server given none, which runs no script.
    scripts: Option<super::container_cgi::ContainerScripts>,
    /// Where the bytes it receives and answers with are accounted for
    /// ([`super::container_consumption`]).
    accounting: ::std::sync::Arc<super::container_consumption::ContainerConsumption>,
}

impl ServesHttp for ContainerStaticServer {
    /// What this server answers, through the ONE reading of what a static server answers for a
    /// request (see this module's header).
    ///
    /// A request under the server's CGI DIRECTORY is answered by RUNNING the script it names
    /// instead ([`super::container_cgi`]): that directory is executed rather than read, so what
    /// answers there is what the run produced — and a request that names no script of it is
    /// answered out of the documents like any other path.
    ///
    /// The bytes of the request it took and of the answer it gave are COUNTED into the
    /// container's run as it answers ([`super::container_consumption`]), which is the traffic
    /// its network series then reports.
    fn serve(&self, method: &str, path: &str) -> Option<AddressAnswer> {
        self.accounting
            .record_network_received(method.len().saturating_add(path.len()));
        if let Some(answered) = self.scripts.as_ref().and_then(|scripts| {
            super::container_cgi::executed(
                scripts,
                &::service_common::cgi_scripts::ServingProgram {
                    software: self.server.program.clone(),
                    port: self.server.port,
                    document_root: self.server.document_root.clone(),
                },
                method,
                path,
            )
        }) {
            self.accounting.record_network_sent(answered.body.len());
            return Some(answered);
        }
        let answered = served_by(&self.server, &self.files, method, path);
        self.accounting.record_network_sent(answered.body.len());
        Some(AddressAnswer {
            status: answered.status,
            content_type: answered.content_type,
            body: answered.body,
        })
    }

    /// Whether the documents this server answers out of are ones this emulator holds: the files
    /// the container's own program wrote into the directory the server serves, and the page the
    /// IMAGE shipped into the document root its configuration serves
    /// ([`StartingServer::served_documents`]).
    ///
    /// A server over a document root holding NONE of them — a directory the invocation itself
    /// pointed it at, which nothing wrote into — serves whatever stood there, and a container's
    /// own layer "sits over a filesystem the image provides and this emulator holds none of"
    /// ([`super::container_filesystem`]) beyond what that image ships. So what such a server
    /// answers says nothing about the container, and a reader that judges the container by a
    /// status reads no verdict into it.
    ///
    /// A server whose CGI directory the container holds a script in answers out of what this
    /// emulator holds too — the script is a file the container's own program wrote, and running
    /// it is what produced the answer — and such a container holds the documents beside it, which
    /// is what this question reads.
    fn holds_what_it_serves(&self) -> bool {
        !self.files.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a reference names an image of this catalog exactly when its REPOSITORY is one that
    /// image is published under, whatever tag or digest selects which image of it to fetch and
    /// whichever registry serves it — and such an image declares the command a container of it
    /// runs when its revision names none.
    ///
    /// The rows span what the reading generalises over: the bare repository name, the same with
    /// a tag and with a digest, the `library/` spelling a full reference carries, the public
    /// gallery's mirror of those images and a publisher's own repository there, a registry
    /// carrying a port, the other server of the catalog, a repository of someone else's that
    /// only ends in the same word, and a reference this emulator holds no image for.
    #[test]
    fn an_image_of_the_catalog_declares_the_command_a_container_of_it_runs() {
        let nginx = Some(vec!["nginx", "-g", "daemon off;"]);
        let httpd = Some(vec!["httpd-foreground"]);
        let rows: &[(&str, &str, Option<Vec<&str>>)] = &[
            ("the bare repository name", "nginx", nginx.clone()),
            ("the same with a tag", "nginx:alpine", nginx.clone()),
            (
                "the same with a digest",
                "nginx@sha256:0000000000000000000000000000000000000000000000000000000000000000",
                nginx.clone(),
            ),
            (
                "the `library/` spelling a full reference carries",
                "docker.io/library/nginx:1.27",
                nginx.clone(),
            ),
            (
                "the public gallery's mirror of the official image",
                "public.ecr.aws/docker/library/nginx:alpine",
                nginx.clone(),
            ),
            (
                "the publisher's own repository in that gallery",
                "public.ecr.aws/nginx/nginx:stable",
                nginx.clone(),
            ),
            (
                "a registry carrying a port of its own",
                "registry.example.com:5000/library/nginx:1.27",
                nginx.clone(),
            ),
            ("the other server of the catalog", "httpd:2.4", httpd.clone()),
            (
                "the same under its full reference",
                "docker.io/library/httpd",
                httpd.clone(),
            ),
            (
                "a repository of someone else's that only ends in the same word",
                "111122223333.dkr.ecr.us-east-1.amazonaws.com/team/nginx:latest",
                None,
            ),
            ("a reference this emulator holds no image for", "my/app:1", None),
            ("no reference at all", "", None),
        ];
        for (case, image, expected) in rows {
            let read = image_declared_command(image);
            let wanted = expected
                .as_ref()
                .map(|words| words.iter().map(|&word| word.to_string()).collect::<Vec<_>>());
            assert_eq!(
                read, wanted,
                "case {case:?}: expected {wanted:?} for {image:?}, got {read:?}"
            );
        }
    }

    /// RULE: a server serves the first of its documented document roots the container HOLDS, so
    /// an image that ships the server under one root and one that ships it under another are
    /// both served out of the directory that is really there — and what it answers is read out
    /// of the container's own files.
    ///
    /// The rows span what the rule generalises over: a container holding the first candidate,
    /// one holding only the second, one holding both (the first wins), and one holding neither.
    #[test]
    fn the_document_root_is_the_candidate_the_container_holds() {
        use super::super::container_filesystem::ContainerFilesystem;

        let starting = server_started_by("httpd-foreground", &[], "/")
            .expect("the catalog holds the Apache HTTP Server image's command");
        let rows: &[(&str, &[&str], &str)] = &[
            (
                "a container holding the image's own root",
                &["/usr/local/apache2/htdocs"],
                "/usr/local/apache2/htdocs",
            ),
            (
                "a container holding the distribution package's root",
                &["/var/www/html"],
                "/var/www/html",
            ),
            (
                "a container holding both",
                &["/usr/local/apache2/htdocs", "/var/www/html"],
                "/usr/local/apache2/htdocs",
            ),
            (
                "a container holding neither",
                &[],
                "/usr/local/apache2/htdocs",
            ),
        ];
        for (case, held, expected) in rows {
            let mut filesystem = ContainerFilesystem::default();
            for directory in *held {
                filesystem
                    .write(&format!("{directory}/index.html"), "the page\n", false)
                    .unwrap_or_else(|refusal| {
                        panic!("case {case:?}: the page must be written, got {refusal:?}")
                    });
            }
            let root = starting.document_root(&filesystem);
            assert_eq!(
                root, *expected,
                "case {case:?}: expected the root {expected:?}, got {root:?}"
            );
            let files = files_under(&filesystem, &root);
            let wanted = held.contains(expected);
            assert_eq!(
                files.contains_key(&format!("{expected}/index.html")),
                wanted,
                "case {case:?}: expected the page to be read {wanted}, got {files:?}"
            );
        }
    }

    /// One row of the reading below: the case, the command's name, its arguments, and the lines
    /// that command's server writes as it starts with the stream each goes to.
    type StartupRow = (&'static str, &'static str, Vec<String>, Vec<(String, bool)>);

    /// RULE: a server that starts writes its OWN startup output, so each server this emulator
    /// holds the output of writes its own lines and every other invocation writes none.
    ///
    /// The rows span what the reading generalises over: both servers of the catalog, each under
    /// the foreground command its image declares and under its own program name, the small
    /// server that shares one of those names (told apart by the operands its own options take),
    /// the interpreter's module with and without a port of its own, and an invocation that
    /// starts no server at all.
    #[test]
    fn a_started_server_writes_its_own_startup_output() {
        let argv = |words: &[&str]| -> Vec<String> {
            words.iter().map(|word| (*word).to_string()).collect()
        };
        let address = "10.0.0.17";
        let apache = format!(
            "AH00558: httpd: Could not reliably determine the server's fully qualified domain \
             name, using {address}. Set the 'ServerName' directive globally to suppress this \
             message"
        );
        let rows: &[StartupRow] = &[
            (
                "the Apache HTTP Server image's foreground command",
                "httpd-foreground",
                argv(&[]),
                vec![(apache.clone(), true)],
            ),
            (
                "the same server under the Debian family's wrapper name",
                "apache2-foreground",
                argv(&[]),
                vec![(apache.clone(), true)],
            ),
            (
                "the same server named by its own program",
                "httpd",
                argv(&[]),
                vec![(apache.clone(), true)],
            ),
            (
                "the small server sharing that name, which writes none of its notices",
                "httpd",
                argv(&["-f", "-p", "8080", "-h", "/www"]),
                Vec::new(),
            ),
            (
                "the interpreter's module, which prints where it is serving",
                "python3",
                argv(&["-m", "http.server"]),
                vec![(
                    "Serving HTTP on 0.0.0.0 port 8000 (http://0.0.0.0:8000/) ...".to_string(),
                    false,
                )],
            ),
            (
                "the same module on a port of its own",
                "python3",
                argv(&["-m", "http.server", "8080"]),
                vec![(
                    "Serving HTTP on 0.0.0.0 port 8080 (http://0.0.0.0:8080/) ...".to_string(),
                    false,
                )],
            ),
        ];
        let at = ::std::time::SystemTime::now();
        for (case, name, arguments, expected) in rows {
            let starting = server_started_by(name, arguments, "/work").unwrap_or_else(|| {
                panic!("case {case:?}: the catalog must hold the server {name:?} starts")
            });
            let written = startup_output(&starting, at, address);
            let read: Vec<(String, bool)> = written
                .iter()
                .map(|line| (line.text.clone(), line.to_error))
                .collect();
            assert_eq!(
                read, *expected,
                "case {case:?}: expected {expected:?}, got {read:?}"
            );
        }

        // The nginx master's notice carries the INSTANT it was logged at, which is this run's
        // own, so it is read as the tail of a line that begins with one.
        let nginx = server_started_by("nginx", &argv(&["-g", "daemon off;"]), "/work")
            .expect("the catalog holds the nginx image's command");
        let written = startup_output(&nginx, at, address);
        let tail = format!(": {NGINX_WORKERS_STARTED}");
        assert!(
            written.len() == 1
                && written[0].to_error
                && written[0].text.ends_with(&tail)
                && written[0].text.len() > tail.len(),
            "expected one standard-error line ending in {tail:?}, got {written:?}"
        );
    }
}
