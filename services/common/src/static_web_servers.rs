// SPDX-License-Identifier: CC0-1.0

//! The STATIC WEB SERVERS a caller-supplied program can start, and the invocations that start
//! them.
//!
//! Several services of this emulator run a program a caller supplied and then have to answer an
//! HTTP request at the address that program's machine is reached at: an Amazon EC2 instance
//! whose own user data "installs and starts a web server"
//! (`service_com_amazonaws_ec2_amazonec2::state::guest_services`), an Amazon ECS container
//! whose `command` — "the command that's passed to the container" — runs the server its image
//! ships (`service_com_amazonaws_ecs_amazonec2containerservicev20141113::state::container_servers`),
//! and a pod of an Amazon EKS cluster whose container runs the same servers out of the same
//! images (`service_com_amazonaws_eks_awswesleyfrontend::state::kubernetes_pod_servers`).
//! They ask the same two questions of the same program text: WHICH server one of these
//! invocations names, and WHERE that server listens and serves. This module is the one place
//! those answers live, so they cannot drift apart — a reading corrected here is corrected
//! for all of them.
//!
//! What a server is configured to do includes what it SHIPS: a distribution installs a server
//! together with the directory its configuration serves and a page inside it
//! ([`WebServerPackage::default_document`]), so a server that was installed and started, and
//! nothing else, answers its root with that page rather than with nothing. A program that
//! writes its own page at that path replaces it, which is what every tutorial's `echo … >
//! index.html` does.
//!
//! What is NOT here is where each service puts the answer: an instance records it on its own
//! guest's runtime and a container publishes it at its task's address, because that is the part
//! that differs. Nothing here starts a process, opens a socket or reaches a host path: it reads
//! an argument vector and answers what the server it names is configured to do.

use super::posix_shell_files::ShellFiles;

/// One web server, as a distribution's own package ships it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WebServerPackage {
    /// The name a package manager installs it under, which is also the name its init-system
    /// unit carries.
    pub name: &'static str,
    /// The port its shipped configuration listens on.
    pub port: i32,
    /// The directory its shipped configuration serves.
    pub document_root: &'static str,
    /// The document it ships INSIDE that directory, under [`INDEX_DOCUMENT`]: the page a
    /// freshly installed server answers its root with, before anything of the machine or the
    /// container has written a page of its own there ([`DEFAULT_DOCUMENTS`]).
    pub default_document: &'static str,
}

/// The document the Apache HTTP Server's own distribution ships at its document root: the
/// one-line page its source tree carries as `docs/docroot/index.html`, which is what a server
/// installed from it — the distribution's package, or the official container image — answers a
/// request for its root with until something replaces it.
pub const APACHE_DEFAULT_DOCUMENT: &str = "<html><body><h1>It works!</h1></body></html>\n";

/// The document nginx's own distribution ships at its document root, as its source tree
/// carries it (`html/index.html`) and its package and official container image install it.
pub const NGINX_DEFAULT_DOCUMENT: &str = "<!DOCTYPE html>\n\
     <html>\n\
     <head>\n\
     <title>Welcome to nginx!</title>\n\
     <style>\n\
     html { color-scheme: light dark; }\n\
     body { width: 35em; margin: 0 auto;\n\
     font-family: Tahoma, Verdana, Arial, sans-serif; }\n\
     </style>\n\
     </head>\n\
     <body>\n\
     <h1>Welcome to nginx!</h1>\n\
     <p>If you see this page, the nginx web server is successfully installed and\n\
     working. Further configuration is required.</p>\n\
     \n\
     <p>For online documentation and support please refer to\n\
     <a href=\"http://nginx.org/\">nginx.org</a>.<br/>\n\
     Commercial support is available at\n\
     <a href=\"http://nginx.com/\">nginx.com</a>.</p>\n\
     \n\
     <p><em>Thank you for using nginx.</em></p>\n\
     </body>\n\
     </html>\n";

/// The web servers a program of this emulator can start.
///
/// The Apache HTTP Server package of the Amazon Linux family is `httpd`, serving
/// `/var/www/html` on port 80 — the configuration the EC2 user guide's own web-server
/// tutorial relies on, which installs that package, starts its unit and then writes the page
/// it serves into that directory; `apache2` is the same server under the name the Debian
/// family's package carries; and the `nginx` package serves `/usr/share/nginx/html` on the
/// same port. A package name carrying a version suffix (`httpd24`, `nginx1`) names the same
/// server ([`package_named`]).
///
/// Each ships a PAGE in that directory as well as the directory itself, which is what a server
/// that was installed and started, and nothing else, answers its root with: the two spellings
/// of the Apache HTTP Server are the same server, so they ship the same document
/// ([`APACHE_DEFAULT_DOCUMENT`]), and nginx ships its own ([`NGINX_DEFAULT_DOCUMENT`]).
pub const WEB_SERVER_PACKAGES: &[WebServerPackage] = &[
    WebServerPackage {
        name: "httpd",
        port: 80,
        document_root: "/var/www/html",
        default_document: APACHE_DEFAULT_DOCUMENT,
    },
    WebServerPackage {
        name: "apache2",
        port: 80,
        document_root: "/var/www/html",
        default_document: APACHE_DEFAULT_DOCUMENT,
    },
    WebServerPackage {
        name: "nginx",
        port: 80,
        document_root: "/usr/share/nginx/html",
        default_document: NGINX_DEFAULT_DOCUMENT,
    },
];

/// The document a static server answers a DIRECTORY with, where the directory holds one.
pub const INDEX_DOCUMENT: &str = "index.html";

/// The absolute path a request for `path` names under the served directory `root`, with its
/// segments normalised: an empty segment and `.` name the directory itself, and `..` names the
/// one above — never above the root, so nothing outside the served directory can be named.
///
/// The ONE reading of that for every caller resolving a request against a directory a server
/// serves: the document a static server answers with
/// (`…ec2…::state::guest_services::served_from`) and the script it EXECUTES
/// ([`super::cgi_scripts::requested_script`]) are looked up under the same resolution, so a path
/// cannot reach one and not the other.
#[must_use]
pub fn served_path(root: &str, path: &str) -> String {
    let mut segments: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            segment => segments.push(segment),
        }
    }
    let root = root.trim_end_matches('/');
    if segments.is_empty() {
        return root.to_string();
    }
    format!("{root}/{}", segments.join("/"))
}

/// The suffix an init-system unit name carries, which an invocation may leave off.
pub const UNIT_SUFFIX: &str = ".service";

/// The web server `name` names, where this emulator has one of that name — a package name
/// carrying a VERSION suffix (`httpd24`, `nginx1`) names the same server, which is how the
/// Amazon Linux topic and collection packages are written.
#[must_use]
pub fn package_named(name: &str) -> Option<&'static WebServerPackage> {
    let name = name.trim().trim_end_matches(UNIT_SUFFIX);
    WEB_SERVER_PACKAGES.iter().find(|package| {
        name == package.name
            || name
                .strip_prefix(package.name)
                .is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()))
    })
}

/// The interpreters that serve a directory with the module below.
pub const INTERPRETERS: &[&str] = &["python3", "python"];

/// The module a Python interpreter serves a directory over HTTP with, named after `-m`.
pub const HTTP_SERVER_MODULE: &str = "http.server";

/// The port that module serves on when the invocation names none: its own documented default.
pub const DEFAULT_MODULE_PORT: i32 = 8000;

/// The ports a server can be asked to listen on: the range of a TCP port number, which is also
/// the range `PortMapping$containerPort` states ("range 0..65535", with 0 naming no port to
/// listen on). An invocation naming anything outside it names no port a server could be reached
/// at.
pub const SERVED_PORTS: ::std::ops::RangeInclusive<i32> = 1..=65535;

/// The INTERPRETER's own options that leave it RUNNING what it was asked to run, and so may
/// stand in front of the module: `python [-bBdEhiIOqsSuvVWx?] [-m module-name | -c cmd | file]
/// [args]` (the interpreter's own usage), less the two that print and EXIT — `-h` writes the
/// usage and `-V` the version, and neither runs a module at all, so an invocation carrying one
/// starts no server and is read as naming none.
///
/// None of the ones left decides WHICH module runs — `-u` only leaves the streams unbuffered,
/// which is what a program whose output is read as it is written is started with — so an
/// invocation carrying them runs the same server as one that does not.
const INTERPRETER_FLAGS: &[char] = &[
    'b', 'B', 'd', 'i', 'I', 'E', 'O', 'q', 's', 'S', 'u', 'v', 'x',
];

/// The interpreter's own options that carry a VALUE, which stands in the next word or joined to
/// the option: a warning filter and an implementation-specific option.
const INTERPRETER_VALUED_FLAGS: &[char] = &['W', 'X'];

/// The option that names the MODULE to run, which is where [`served_module`] starts reading.
const MODULE_OPTION: &str = "-m";

/// What one invocation of [`HTTP_SERVER_MODULE`] serves: the port it listens on and the
/// directory it serves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServedModule {
    /// The port the invocation named, else [`DEFAULT_MODULE_PORT`].
    pub port: i32,
    /// The directory `--directory` named, else the working directory of the session the
    /// command was written in, which the caller passes.
    pub document_root: String,
}

/// The directory and port an interpreter's own HTTP server module was invoked for: `-m
/// http.server`, with the port it was given (else [`DEFAULT_MODULE_PORT`]) and the directory
/// `--directory` names (else `working_directory`).
///
/// The INTERPRETER's own options may stand in front of `-m` ([`INTERPRETER_FLAGS`]) and name the
/// same module, so they are read and skipped: `-u -m http.server` serves what `-m http.server`
/// serves.
///
/// `None` for every other invocation of the interpreter: a program may run an interpreter for
/// anything, and only this module of it starts a server — and for one whose port operand is no
/// port a server could listen on ([`SERVED_PORTS`]), which names no server either.
#[must_use]
pub fn served_module(arguments: &[String], working_directory: &str) -> Option<ServedModule> {
    let mut words = arguments.iter();
    // Everything in front of the module is the interpreter's own: a word that is not one of its
    // options names something else for it to run, which serves nothing here.
    loop {
        let word = words.next()?;
        if word == MODULE_OPTION {
            break;
        }
        let flags = word.strip_prefix('-').filter(|rest| !rest.is_empty())?;
        let mut letters = flags.chars();
        while let Some(letter) = letters.next() {
            if INTERPRETER_FLAGS.contains(&letter) {
                continue;
            }
            if !INTERPRETER_VALUED_FLAGS.contains(&letter) {
                return None;
            }
            // Such an option's value takes the rest of the word where there is one and the next
            // word otherwise — the two spellings the interpreter takes it in — and the word is
            // over either way.
            if letters.as_str().is_empty() {
                words.next()?;
            }
            break;
        }
    }
    if words.next().map(String::as_str) != Some(HTTP_SERVER_MODULE) {
        return None;
    }
    let mut port = DEFAULT_MODULE_PORT;
    let mut document_root = working_directory.to_string();
    while let Some(word) = words.next() {
        match word.as_str() {
            "--directory" | "-d" => document_root = words.next()?.clone(),
            "--bind" | "-b" => {
                // The interface it binds is not a fact this emulator holds: the machine running
                // it has one address, and the module is serving on it either way.
                let _ = words.next()?;
            }
            operand => {
                port = operand
                    .parse()
                    .ok()
                    .filter(|port| SERVED_PORTS.contains(port))?;
            }
        }
    }
    Some(ServedModule {
        port,
        document_root,
    })
}

/// One web server an IMAGE ships, as that image's documented command runs it.
///
/// What the server IS — its name, the port its shipped configuration listens on and the
/// document root a distribution's package of it serves — is read through the catalog of static
/// web servers above ([`WEB_SERVER_PACKAGES`], which an Amazon EC2 guest's own package manager
/// installs from). What is this entry's own is the part that is the IMAGE's rather than the
/// package's: the names a container's command invokes it under, and the document root its own
/// image serves where that differs from the package's.
#[derive(Debug, Clone, Copy)]
pub struct ImageWebServer {
    /// The names a command may invoke it under: the server's own program name, and the
    /// foreground wrappers its official image ships as its command.
    pub invocations: &'static [&'static str],
    /// The server in the catalog above this names, which carries its name, its port and the
    /// document root the distribution's package serves.
    pub package: &'static str,
    /// The document root the server's OWN image serves, where that differs from the package's —
    /// and `None` where the image serves the same directory.
    pub image_document_root: Option<&'static str>,
    /// The REPOSITORIES the server's official image is published under, as the path of a
    /// reference naming it carries past the registry host: a container of one of them runs that
    /// image, and a repository of someone else's that only happens to end in the same word does
    /// not.
    pub repositories: &'static [&'static str],
    /// The command that image DECLARES, which is what runs in a container whose own
    /// declaration overrides neither the entry point nor the command.
    pub image_command: &'static [&'static str],
}

/// The web servers a container of this emulator can run.
///
/// The names are the two servers' own programs plus the foreground commands their official
/// images are documented to run — `nginx -g 'daemon off;'` for the `nginx` image, and
/// `httpd-foreground` for the `httpd` one, with `apache2-foreground` the same wrapper under the
/// name the Debian-family image carries. Each image DECLARES exactly that command, which is
/// what a container of it runs when its own declaration names none. The Apache HTTP Server's
/// own image serves `/usr/local/apache2/htdocs` where the distribution's package serves
/// `/var/www/html`, and the `nginx` image serves the same directory its package does, so it
/// names no root of its own.
///
/// The repositories are where each official image is published: the Docker official image (both
/// spellings of its repository, the bare name and the `library/` path a reference may carry in
/// full), the same image in the public gallery's mirror of those images, and — for nginx — the
/// publisher's own repository there.
pub const IMAGE_WEB_SERVERS: &[ImageWebServer] = &[
    ImageWebServer {
        invocations: &["nginx", "nginx-debug"],
        package: "nginx",
        image_document_root: None,
        repositories: &["nginx", "library/nginx", "docker/library/nginx", "nginx/nginx"],
        image_command: &["nginx", "-g", "daemon off;"],
    },
    ImageWebServer {
        invocations: &[
            "httpd",
            "httpd-foreground",
            "apachectl",
            "apache2",
            "apache2-foreground",
        ],
        package: "httpd",
        image_document_root: Some("/usr/local/apache2/htdocs"),
        repositories: &["httpd", "library/httpd", "docker/library/httpd"],
        image_command: &["httpd-foreground"],
    },
];

/// The option a small server's invocation names its PORT with, and the one it names the
/// directory it serves with.
///
/// BusyBox's own `httpd` usage is `httpd [-ifv[v]] [-c CONFFILE] [-p [IP:]PORT] [-u USER[:GRP]]
/// [-r REALM] [-h HOME]`, so an invocation of it serves `HOME` on `PORT` rather than the
/// directory and port the full server's shipped configuration carries. The applet and the full
/// Apache HTTP Server are invoked under the SAME name — which of the two an image ships is not
/// something this emulator can know — so both options are read only where an operand FOLLOWS
/// them in the form BusyBox's own option takes: a path for the directory and a number for the
/// port. The full server has no option of either letter that takes such an operand (its own `-h`
/// asks for its usage and takes none), so an invocation carrying one is the applet's.
pub const SERVED_DIRECTORY_OPTION: &str = "-h";
/// See [`SERVED_DIRECTORY_OPTION`].
pub const SERVED_PORT_OPTION: &str = "-p";

/// The multi-call binary whose applets a small image's command invokes through it.
pub const MULTI_CALL_BINARY: &str = "busybox";

/// How many times one command may name the multi-call binary before the applet it runs.
///
/// THIS NUMBER IS THE EMULATOR'S: the applet name comes out of the argument vector, which is
/// request-controlled, and the form the binary documents (`busybox <applet> [arguments...]`) is
/// ONE indirection — so a vector that repeats it is peeled this far and no further, which is
/// what keeps the reading's cost independent of the length a caller chose.
pub const MAX_APPLET_INDIRECTIONS: usize = 2;

/// A server one command is STARTING: where it listens, which directories it may serve, and
/// whether it lists a directory that holds no index document.
#[derive(Debug, Clone)]
pub struct StartingServer {
    /// What the server is named, which is what the record of it carries.
    pub program: String,
    /// The port it listens on.
    pub port: i32,
    /// The directories it may serve, most specific first: the one the workload HOLDS is the one
    /// it serves ([`Self::document_root`]).
    pub document_roots: Vec<String>,
    /// Whether it answers a DIRECTORY that holds no index document with a listing of what that
    /// directory holds: the interpreter's own HTTP server module does, and a web server image
    /// does not — both ship with that setting as it is here.
    pub lists_directories: bool,
    /// Whether the invocation that starts it is the SMALL server's rather than the full server
    /// the catalog's package names: the multi-call binary's applet of the same name, told apart
    /// by the operand form its own options take ([`SERVED_PORT_OPTION`],
    /// [`SERVED_DIRECTORY_OPTION`]).
    ///
    /// The two differ in what they WRITE as they start — the full server logs its startup
    /// notices and the applet logs none — which is what the caller that delivers a server's
    /// startup output decides by.
    pub small_server: bool,
}

impl StartingServer {
    /// The directory this server serves: the first of its candidates the workload's filesystem
    /// holds as a directory, and the first candidate otherwise — which then holds nothing, so
    /// the server answers nothing for every path.
    #[must_use]
    pub fn document_root(&self, files: &impl ShellFiles) -> String {
        self.document_roots
            .iter()
            .find(|root| files.is_directory(root))
            .or_else(|| self.document_roots.first())
            .cloned()
            .unwrap_or_default()
    }
}

/// The server the command `name` with `arguments` STARTS, or `None` for a command that starts
/// none.
///
/// `working_directory` is the directory the program runs in, which is what the interpreter's
/// module serves when the invocation names no directory of its own.
///
/// A program named by its absolute path is the same program: `/usr/sbin/nginx` and `nginx` are
/// one, as a shell resolving a name on `PATH` finds.
#[must_use]
pub fn server_started_by(
    name: &str,
    arguments: &[String],
    working_directory: &str,
) -> Option<StartingServer> {
    let (name, arguments) = applet_invoked(name, arguments)?;
    if INTERPRETERS.contains(&name) {
        // The port and the directory the interpreter's own HTTP server module was invoked for.
        let served = served_module(arguments, working_directory)?;
        return Some(StartingServer {
            program: HTTP_SERVER_MODULE.to_string(),
            port: served.port,
            document_roots: vec![served.document_root],
            // The module LISTS a directory that holds no index document, which is what
            // `SimpleHTTPRequestHandler` answers such a request with.
            lists_directories: true,
            small_server: false,
        });
    }
    let image = IMAGE_WEB_SERVERS
        .iter()
        .find(|server| server.invocations.contains(&name))?;
    // What the server IS, out of the catalog above: its name, the port its shipped
    // configuration listens on, and the document root a distribution's package of it serves.
    let package = package_named(image.package)?;
    Some(StartingServer {
        program: package.name.to_string(),
        // The port and the directory the INVOCATION names, where it names them
        // ([`SERVED_PORT_OPTION`], [`SERVED_DIRECTORY_OPTION`]), and the shipped configuration's
        // own otherwise.
        port: named_port(arguments).unwrap_or(package.port),
        document_roots: named_directory(arguments).map_or_else(
            || {
                // The image's own root first, where it serves one of its own, then the
                // package's: WHICH of them the workload holds is what decides
                // ([`StartingServer::document_root`]).
                image
                    .image_document_root
                    .into_iter()
                    .chain(::std::iter::once(package.document_root))
                    .map(str::to_string)
                    .collect()
            },
            |root| vec![root],
        ),
        lists_directories: false,
        // An invocation carrying one of the applet's own operands is the applet's, which is the
        // one reading this module has of the two servers that share a name (see
        // [`SERVED_DIRECTORY_OPTION`]).
        small_server: named_port(arguments).is_some() || named_directory(arguments).is_some(),
    })
}

/// The command `name` with `arguments` resolves to once the MULTI-CALL binary in front of it is
/// peeled off: the applet it names, with the words after that applet as its own.
///
/// A multi-call binary is invoked as itself with the applet's name as its first argument
/// (BusyBox: "it can be invoked as `busybox <applet> [arguments...]`"), which names the same
/// program as the applet's own link does. The indirection is peeled under a bound of this
/// emulator's ([`MAX_APPLET_INDIRECTIONS`]) rather than as far as a vector asks: that form
/// describes one indirection, and a vector repeating it past the bound names no program — which
/// is what `None` says, as it does for a binary naming no applet at all.
///
/// A program named by its absolute path is the same program, so the name answered is its final
/// path component.
#[must_use]
pub fn applet_invoked<'a>(
    name: &'a str,
    arguments: &'a [String],
) -> Option<(&'a str, &'a [String])> {
    let mut name = name.rsplit('/').next().unwrap_or(name);
    let mut arguments = arguments;
    let mut indirections: usize = 0;
    while name == MULTI_CALL_BINARY {
        if indirections >= MAX_APPLET_INDIRECTIONS {
            return None;
        }
        indirections = indirections.saturating_add(1);
        let (applet, rest) = arguments.split_first()?;
        name = applet.rsplit('/').next().unwrap_or(applet);
        arguments = rest;
    }
    Some((name, arguments))
}

/// The port an invocation names with [`SERVED_PORT_OPTION`], in either of the forms that option
/// takes (`PORT` and `IP:PORT`) — `None` for an invocation that names none, and for one whose
/// operand is no port a server could listen on ([`SERVED_PORTS`]), which leaves the server's own
/// shipped port.
#[must_use]
pub fn named_port(arguments: &[String]) -> Option<i32> {
    let mut words = arguments.iter();
    while let Some(word) = words.next() {
        if word != SERVED_PORT_OPTION {
            continue;
        }
        let operand = words.next()?;
        let port = operand.rsplit(':').next().unwrap_or(operand);
        return port.parse().ok().filter(|port| SERVED_PORTS.contains(port));
    }
    None
}

/// The directory an invocation names with [`SERVED_DIRECTORY_OPTION`] — `None` for an
/// invocation that names none, including one whose option carries no path operand at all.
#[must_use]
pub fn named_directory(arguments: &[String]) -> Option<String> {
    let mut words = arguments.iter();
    while let Some(word) = words.next() {
        if word != SERVED_DIRECTORY_OPTION {
            continue;
        }
        let operand = words.next()?;
        if !operand.starts_with('/') {
            return None;
        }
        return Some(operand.trim_end_matches('/').to_string());
    }
    None
}

/// The server of the catalog above whose master logs the startup notice below. The catalog
/// carries it under this name ([`WEB_SERVER_PACKAGES`]), which is the name
/// [`StartingServer::program`] holds for an invocation of it — the same way
/// [`IMAGE_WEB_SERVERS`] names the package each image ships.
const NGINX_SERVER: &str = "nginx";

/// The OTHER server of that catalog, under the name it carries there — the Apache HTTP Server,
/// whose own startup notice is below.
const APACHE_SERVER: &str = "httpd";

/// The notice the Apache HTTP Server logs as it starts under a configuration that names no
/// `ServerName`: it has no name of its own to serve under, so it falls back to the address its
/// host resolves to and says which one. The official image's shipped configuration names none
/// and routes the error log this notice goes to onto the container's standard error, so the
/// notice is one event of that container's log stream.
///
/// The text is the server's own, with its message id and the program that logged it; what the
/// emulator fills in is the ADDRESS the server fell back to, which is the address of the
/// workload the server runs in.
const APACHE_SERVER_NAME_FALLBACK_ID: &str = "AH00558";

/// The LEVEL the nginx master's startup notice is logged at, and the notice itself: once the
/// worker processes the master forked are up it logs `start worker processes`, which is the
/// point that server is serving from.
const NGINX_NOTICE_LEVEL: &str = "notice";
/// See [`NGINX_NOTICE_LEVEL`].
pub const NGINX_WORKERS_STARTED: &str = "start worker processes";

/// How the nginx error log spells the instant of a line — `2026/11/08 19:18:14` — which every
/// line of that log begins with, before the level and the process that wrote it.
const NGINX_LOG_INSTANT: &str = "%Y/%m/%d %H:%M:%S";

/// The process a workload's server runs as, and its thread — the pair an nginx error-log line
/// carries as `<pid>#<tid>`.
///
/// One session runs a container's whole program and forks nothing, so the server IS that
/// session: the workload's main process, which a container runtime starts as process 1.
const MAIN_PROCESS: u32 = 1;

/// The address the interpreter's HTTP server module reports itself serving on: the one it binds
/// when its invocation names no other, which is the address it prints.
const MODULE_BOUND_ADDRESS: &str = "0.0.0.0";

/// One line a server writes as it STARTS, and which of the workload's two streams it goes to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartupLine {
    /// The text of the line, without the newline that ends it.
    pub text: String,
    /// Whether the server writes it to standard ERROR rather than to standard output.
    pub to_error: bool,
}

/// The lines the server `starting` writes as it begins serving, in the order it writes them.
///
/// Starting a server is not silent, and whatever collects a workload's output keeps what the
/// server writes exactly as it keeps everything else the workload's program writes. What is
/// written is each server's OWN output and nothing else:
///
/// * the nginx master logs its notices to the error log, each line `<instant> [<level>]
///   <pid>#<tid>: <message>`, and that image routes the error log to the container's standard
///   error — so the notice it logs once its workers are up ([`NGINX_WORKERS_STARTED`]) is one
///   event of the workload's stream;
/// * the Apache HTTP Server, which has no `ServerName` in the configuration its image ships,
///   logs the notice naming the address it fell back to instead
///   ([`APACHE_SERVER_NAME_FALLBACK_ID`]) — to the same error log, which that image routes to
///   the container's standard error too;
/// * the interpreter's own HTTP server module PRINTS the address and the port it is serving on,
///   which is the one line that invocation writes, on its standard output;
/// * a server whose startup output this emulator does not hold writes nothing here, so a stream
///   holding none is a workload whose program wrote none. The small server sharing the Apache
///   HTTP Server's name is such a server: it logs nothing as it starts, so an invocation that is
///   the applet's ([`StartingServer::small_server`]) writes none of the full server's notices.
///
/// `at` is the instant the server started, which is what the line that carries one reports, and
/// `address` is where the server is reached — the address of the workload it runs in, which is
/// the one a server with no name of its own falls back to.
#[must_use]
pub fn startup_output(
    starting: &StartingServer,
    at: ::std::time::SystemTime,
    address: &str,
) -> Vec<StartupLine> {
    if starting.program == NGINX_SERVER {
        let instant = ::chrono::DateTime::<::chrono::Utc>::from(at)
            .format(NGINX_LOG_INSTANT)
            .to_string();
        return vec![StartupLine {
            text: format!(
                "{instant} [{NGINX_NOTICE_LEVEL}] {MAIN_PROCESS}#\
                 {MAIN_PROCESS}: {NGINX_WORKERS_STARTED}"
            ),
            to_error: true,
        }];
    }
    if starting.program == APACHE_SERVER && !starting.small_server {
        return vec![StartupLine {
            text: format!(
                "{APACHE_SERVER_NAME_FALLBACK_ID}: {APACHE_SERVER}: Could not reliably \
                 determine the server's fully qualified domain name, using {address}. Set the \
                 'ServerName' directive globally to suppress this message"
            ),
            to_error: true,
        }];
    }
    if starting.program == HTTP_SERVER_MODULE {
        let port = starting.port;
        return vec![StartupLine {
            text: format!(
                "Serving HTTP on {MODULE_BOUND_ADDRESS} port {port} \
                 (http://{MODULE_BOUND_ADDRESS}:{port}/) ..."
            ),
            to_error: false,
        }];
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What one row expects of the command it names: the server's program, the port it listens
    /// on, the first of the directories it may serve and whether it lists one — and `None` for
    /// a command that starts no server at all.
    type Started = Option<(&'static str, i32, &'static str, bool)>;

    /// RULE: a command of the catalog starts a server on the port and directory that server
    /// ships with, and every other command starts none.
    ///
    /// The rows span what the reading generalises over: both servers of the catalog, the
    /// foreground wrapper names their images run them under, a program named by its absolute
    /// path, a small server's own invocation of the port and directory it serves (and the same
    /// applet through the multi-call binary), the interpreter's module with and without a port
    /// and a directory of its own, and the commands that start no server at all (another
    /// invocation of the interpreter, a utility, a name the catalog does not hold).
    #[test]
    fn a_command_of_the_catalog_starts_the_server_its_image_ships() {
        let argv =
            |words: &[&str]| -> Vec<String> { words.iter().map(|word| (*word).to_string()).collect() };
        let rows: &[(&str, &str, Vec<String>, Started)] = &[
            (
                "the nginx image's own command",
                "nginx",
                argv(&["-g", "daemon off;"]),
                Some(("nginx", 80, "/usr/share/nginx/html", false)),
            ),
            (
                "the same server named by its absolute path",
                "/usr/sbin/nginx",
                argv(&[]),
                Some(("nginx", 80, "/usr/share/nginx/html", false)),
            ),
            (
                "the Apache HTTP Server image's foreground command",
                "httpd-foreground",
                argv(&[]),
                Some(("httpd", 80, "/usr/local/apache2/htdocs", false)),
            ),
            (
                "the same server under the Debian family's wrapper name",
                "apache2-foreground",
                argv(&[]),
                Some(("httpd", 80, "/usr/local/apache2/htdocs", false)),
            ),
            (
                "the small server's own invocation, which names its port and directory",
                "httpd",
                argv(&["-f", "-v", "-p", "80", "-h", "/www"]),
                Some(("httpd", 80, "/www", false)),
            ),
            (
                "the same applet invoked through the multi-call binary",
                "busybox",
                argv(&["httpd", "-f", "-p", "8080", "-h", "/srv/site"]),
                Some(("httpd", 8080, "/srv/site", false)),
            ),
            (
                "the multi-call binary repeated past the indirections it describes",
                "busybox",
                argv(&["busybox", "busybox", "httpd", "-f", "-p", "80", "-h", "/www"]),
                None,
            ),
            (
                "the multi-call binary naming no applet at all",
                "busybox",
                argv(&[]),
                None,
            ),
            (
                "the same invocation naming the port with an address of its own",
                "httpd",
                argv(&["-f", "-p", "0.0.0.0:8080", "-h", "/www"]),
                Some(("httpd", 8080, "/www", false)),
            ),
            (
                "an invocation naming a port no server could listen on",
                "httpd",
                argv(&["-f", "-p", "70000", "-h", "/www"]),
                Some(("httpd", 80, "/www", false)),
            ),
            (
                "the full server's own option of that letter, which takes no path",
                "httpd-foreground",
                argv(&["-h"]),
                Some(("httpd", 80, "/usr/local/apache2/htdocs", false)),
            ),
            (
                "the interpreter's module on a port and directory it names",
                "python3",
                argv(&["-m", "http.server", "8080", "--directory", "/srv/app"]),
                Some(("http.server", 8080, "/srv/app", true)),
            ),
            (
                "the same module naming neither",
                "python3",
                argv(&["-m", "http.server"]),
                Some(("http.server", 8000, "/work", true)),
            ),
            (
                "the same module on an address it binds",
                "python",
                argv(&["-m", "http.server", "--bind", "0.0.0.0", "80"]),
                Some(("http.server", 80, "/work", true)),
            ),
            (
                "another invocation of the interpreter",
                "python3",
                argv(&["app.py"]),
                None,
            ),
            ("a utility of the session", "echo", argv(&["hello"]), None),
            (
                "a name the catalog does not hold",
                "my-server",
                argv(&["--serve"]),
                None,
            ),
        ];
        for (case, name, arguments, expected) in rows {
            let started = server_started_by(name, arguments, "/work");
            let read = started.as_ref().map(|server| {
                (
                    server.program.clone(),
                    server.port,
                    server.document_roots.first().cloned().unwrap_or_default(),
                    server.lists_directories,
                )
            });
            let wanted = expected
                .map(|(program, port, root, lists)| (program.to_string(), port, root.to_string(), lists));
            assert_eq!(
                read, wanted,
                "case {case:?}: expected {wanted:?}, got {read:?}"
            );
        }
    }

    /// What a row expects of the name it names: the server's name, the port its shipped
    /// configuration listens on and the directory it serves — and `None` for a name that is no
    /// server of this emulator.
    type Shipped = Option<(&'static str, i32, &'static str)>;

    /// What a row expects of an invocation of the module: the port it listens on and the
    /// directory it serves — and `None` for an invocation that serves nothing.
    type Served = Option<(i32, &'static str)>;

    /// RULE: a name is a web server of this emulator exactly when it is one of the packages'
    /// own names, with an init-system unit suffix or a version suffix or neither.
    #[test]
    fn a_package_name_resolves_to_the_server_it_ships() {
        let rows: &[(&str, &str, Shipped)] = &[
            (
                "the Amazon Linux family's Apache package",
                "httpd",
                Some(("httpd", 80, "/var/www/html")),
            ),
            (
                "the same package as an init-system unit",
                "httpd.service",
                Some(("httpd", 80, "/var/www/html")),
            ),
            (
                "the same server under a version suffix",
                "httpd24",
                Some(("httpd", 80, "/var/www/html")),
            ),
            (
                "the Debian family's name for it",
                "apache2",
                Some(("apache2", 80, "/var/www/html")),
            ),
            (
                "the other server",
                "nginx1",
                Some(("nginx", 80, "/usr/share/nginx/html")),
            ),
            ("a name that is no server of this emulator", "lighttpd", None),
            ("a name that only starts like one", "httpdx", None),
            ("no name at all", "", None),
        ];
        for (case, name, expected) in rows {
            let read = package_named(name)
                .map(|package| (package.name, package.port, package.document_root));
            assert_eq!(
                read, *expected,
                "case {case:?}: expected {expected:?}, got {read:?}"
            );
        }
    }

    /// RULE: every server of the catalog ships a page inside the directory its configuration
    /// serves, so one that was installed and started — and had nothing else written for it —
    /// has a document at its root to answer with.
    ///
    /// The rows span the catalog: both spellings of the one server, which ship the same page,
    /// and the other server, which ships its own.
    #[test]
    fn every_server_ships_the_page_its_document_root_holds() {
        let rows: &[(&str, &str, &str)] = &[
            ("the Amazon Linux family's Apache package", "httpd", "It works!"),
            ("the Debian family's name for it", "apache2", "It works!"),
            ("the other server", "nginx", "Welcome to nginx!"),
        ];
        for (case, name, marker) in rows {
            let package = package_named(name)
                .unwrap_or_else(|| panic!("case {case:?}: the catalog must hold {name:?}"));
            assert!(
                package.default_document.contains(marker),
                "case {case:?}: expected the shipped page to carry {marker:?}, got {:?}",
                package.default_document
            );
        }
    }

    /// RULE: the interpreter's own HTTP server module serves the port and the directory the
    /// invocation names, and its documented default port and the session's working directory
    /// where the invocation names neither; every other invocation of the interpreter serves
    /// nothing.
    ///
    /// The rows span what the reading generalises over: both option spellings of the directory,
    /// an invocation naming only the port, one naming only the directory, one naming the
    /// address it binds, one naming nothing, the interpreter's OWN options in front of the
    /// module (one, several written as one word, one carrying a value in either spelling, and
    /// the two that print and exit rather than running anything), and the invocations that are
    /// not this module.
    #[test]
    fn the_interpreters_module_serves_what_its_invocation_names() {
        let argv =
            |words: &[&str]| -> Vec<String> { words.iter().map(|word| (*word).to_string()).collect() };
        let rows: &[(&str, Vec<String>, Served)] = &[
            (
                "the port and the directory, long spelling",
                argv(&["-m", "http.server", "8080", "--directory", "/srv/app"]),
                Some((8080, "/srv/app")),
            ),
            (
                "the same, short spelling of the directory",
                argv(&["-m", "http.server", "-d", "/srv/app", "80"]),
                Some((80, "/srv/app")),
            ),
            (
                "the port alone",
                argv(&["-m", "http.server", "9000"]),
                Some((9000, "/work")),
            ),
            (
                "the directory alone",
                argv(&["-m", "http.server", "--directory", "/pages"]),
                Some((DEFAULT_MODULE_PORT, "/pages")),
            ),
            (
                "the address it binds, beside the port",
                argv(&["-m", "http.server", "--bind", "0.0.0.0", "80"]),
                Some((80, "/work")),
            ),
            (
                "neither",
                argv(&["-m", "http.server"]),
                Some((DEFAULT_MODULE_PORT, "/work")),
            ),
            (
                "the interpreter's own unbuffered-output flag in front of the module",
                argv(&["-u", "-m", "http.server", "8080"]),
                Some((8080, "/work")),
            ),
            (
                "several of its own flags written as one word",
                argv(&["-uB", "-m", "http.server", "8080", "--directory", "/srv/app"]),
                Some((8080, "/srv/app")),
            ),
            (
                "one of its own options carrying a value in the next word",
                argv(&["-W", "ignore", "-m", "http.server", "8080"]),
                Some((8080, "/work")),
            ),
            (
                "the same option with its value joined to it",
                argv(&["-Xutf8", "-u", "-m", "http.server"]),
                Some((DEFAULT_MODULE_PORT, "/work")),
            ),
            (
                "an option of its own this reading does not read",
                argv(&["-Z", "-m", "http.server"]),
                None,
            ),
            (
                "the option that writes its usage and exits, which runs no module",
                argv(&["-h", "-m", "http.server", "8080"]),
                None,
            ),
            (
                "the option that writes its version and exits, likewise",
                argv(&["-V", "-m", "http.server", "8080"]),
                None,
            ),
            (
                "a command the interpreter runs instead of a module",
                argv(&["-c", "print(1)"]),
                None,
            ),
            ("another module of the interpreter", argv(&["-m", "venv"]), None),
            ("a program of its own", argv(&["app.py"]), None),
            ("no argument at all", argv(&[]), None),
            (
                "an option with nothing after it",
                argv(&["-m", "http.server", "--directory"]),
                None,
            ),
            (
                "an operand that is no port",
                argv(&["-m", "http.server", "eighty"]),
                None,
            ),
            (
                "an operand outside the ports a server can listen on",
                argv(&["-m", "http.server", "70000"]),
                None,
            ),
            (
                "the port no server listens on",
                argv(&["-m", "http.server", "0"]),
                None,
            ),
        ];
        for (case, arguments, expected) in rows {
            let read = served_module(arguments, "/work")
                .map(|served| (served.port, served.document_root));
            let wanted = expected.map(|(port, root)| (port, root.to_string()));
            assert_eq!(
                read, wanted,
                "case {case:?}: expected {wanted:?}, got {read:?}"
            );
        }
    }
}
