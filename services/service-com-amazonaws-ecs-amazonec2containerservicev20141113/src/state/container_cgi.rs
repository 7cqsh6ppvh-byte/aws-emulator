// SPDX-License-Identifier: CC0-1.0

//! The SCRIPT a request to a container's own server names under that server's CGI directory, RUN
//! inside that container.
//!
//! # The rule this module implements
//!
//! A container's server does not only read documents off the container's filesystem
//! ([`super::container_servers`]): the directory every one of those servers serves scripts out of
//! is EXECUTED rather than read. BusyBox's `httpd` serves `cgi-bin` under the home directory it
//! was given by running the file a request names there and answering with that file's output, and
//! the Apache HTTP Server's shipped configuration maps the same URL prefix onto its own script
//! directory. WHICH request names a script, what variables the Common Gateway Interface gives the
//! run and how the script's output becomes a response are the ONE reading this workspace has
//! ([`::service_common::cgi_scripts`]), shared with the Amazon EC2 guest that runs the same
//! servers as packages. This module holds no second copy of it.
//!
//! What is this module's own is the EXECUTION: the script is a program of the CONTAINER, so it
//! runs in a session of that container over that container's own filesystem
//! ([`super::container_filesystem`]) — the layer the container's own program wrote the script
//! into — and what it writes there STAYS written, exactly as what the container's program writes
//! does. That is why a script that removes the file the container's `healthCheck` command tests
//! for is a script whose run makes the next probe of that container fail
//! ([`super::container_health`]).
//!
//! # Which session, and why this one
//!
//! A request to a server is answered where it arrives ([`::service_common::served_http_addresses`]
//! is asked for an answer and takes none of its caller's time back), so the run is SYNCHRONOUS:
//! it is the one bounded shell session this workspace drives for every caller-supplied script
//! ([`::service_common::posix_shell_session`]), performed IN the container's layer the way every
//! other synchronous session performs in a machine's tree
//! ([`super::container_filesystem::ContainerFilesystem::in_layer_volume`]). The container's own
//! program runs in the asynchronous session beside it ([`super::container_shell`]), which waits,
//! loops and answers signals — none of which a script answering one request does.
//!
//! The run is given the container's own ENVIRONMENT as well as the interface's variables: the
//! server is the container's program, and a process that program starts inherits its environment.
//!
//! # Bounds
//!
//! The script is caller-supplied text reached from a request, so one run performs no more than
//! [`MAX_SCRIPT_COMMANDS`] commands and keeps no more than [`MAX_SCRIPT_OUTPUT_LINES`] lines of
//! what it wrote; a `sleep` it states is TIME THE PROGRAM TOOK rather than a wait of this process
//! ([`::service_common::posix_shell_session`]), bounded by [`MAX_SCRIPT_STATED_SLEEP_SECONDS`].
//! The container's layer is held for the run — the run is IN it — so those bounds are also what
//! bounds how long another session of the same container waits for its filesystem, and the work
//! under them is a fixed number of in-memory commands rather than anything that waits.
//!
//! The path a request names is resolved under the directory the server serves before anything is
//! looked up ([`::service_common::cgi_scripts`]), so the whole of what a request can reach is the
//! container's own tree. Nothing here starts a process, opens a socket or reaches a host path.

use ::service_common::cgi_scripts::{self, RequestedScript, ServingProgram};
use ::service_common::posix_shell_files::ShellFiles;
use ::service_common::posix_shell_session::{
    command_base_name, script_interpreter, stream_text, Bounds, OutputLimits, SessionConfig,
    ShellSession, NESTED_SHELL_NAMES,
};
use ::service_common::served_http_addresses::AddressAnswer;

use super::container_filesystem::ContainerFilesystem;

/// How many commands ONE run of a script performs. THIS NUMBER IS THE EMULATOR'S: the script is
/// text a caller's own program wrote and the run is reached from a request, so what one request
/// can cost is bounded here.
pub const MAX_SCRIPT_COMMANDS: usize = 200;

/// How many lines of what one run WROTE are kept — the body of the response is those lines — and
/// how many bytes one of them may carry. The emulator's numbers, for the same reason.
pub const MAX_SCRIPT_OUTPUT_LINES: usize = 256;
pub const MAX_SCRIPT_OUTPUT_LINE_BYTES: usize = 4 * 1024;

/// How many seconds of `sleep` one run may state in total: a wait a script states is the time the
/// program took rather than time this process spends, and a request is answered as it arrives, so
/// a script cannot state a longer one than this.
pub const MAX_SCRIPT_STATED_SLEEP_SECONDS: u64 = 60;

/// The METHODS a server runs a script for: the two a static server serves a document for, and the
/// one whose whole purpose is to be handed to a script. Every other method is one this server
/// serves no script for, so such a request is answered the way the static reading answers it.
pub const SCRIPT_METHODS: &[&str] = &["GET", "HEAD", "POST"];

/// The one of those methods that asks for everything about a document but its BODY, which is what
/// the answer to it carries none of — the same method the static reading beside this one serves a
/// document without its bytes for.
pub const BODYLESS_METHOD: &str = "HEAD";

/// What a container's server EXECUTES a request under its CGI directory with: the container's own
/// filesystem, and the environment its program was started with.
///
/// Held beside the server the container's program started ([`super::container_servers`]), so the
/// script a request names is the one that program wrote and what the script writes is written
/// where that program writes.
#[derive(Debug, Clone)]
pub struct ContainerScripts {
    /// The container's own filesystem — the LIVE tree, not a reading of it taken when the server
    /// started: a script is run over the files the container holds now, and what it writes stays.
    filesystem: ContainerFilesystem,
    /// The environment of the container's program, which a process that program starts inherits.
    environment: ::std::collections::BTreeMap<String, String>,
}

impl ContainerScripts {
    /// The scripts of a container whose filesystem is `filesystem` and whose program runs with
    /// `environment`.
    #[must_use]
    pub fn new(
        filesystem: ContainerFilesystem,
        environment: ::std::collections::BTreeMap<String, String>,
    ) -> Self {
        Self {
            filesystem,
            environment,
        }
    }
}

/// What the server `server` answers for a request for `path` with `method` by RUNNING the script
/// that request names — `None` for a request that names no script of the server's CGI directory,
/// which is answered by the static reading beside this one
/// ([`super::container_servers`]).
///
/// The script is the file the request names under that directory
/// ([`::service_common::cgi_scripts::requested_script`]); it is run in a session of the container
/// (see the module docs), and the answer is what the run WROTE, as the interface reads a script's
/// output ([`::service_common::cgi_scripts::script_answer`]).
///
/// A script this emulator cannot run — one whose interpreter line names a program the container's
/// image holds and this session has none of, and one no command of which this session performed
/// and which wrote nothing — produced no document at all, so the answer is the status a server
/// gives a script it could not run
/// ([`::service_common::cgi_scripts::SCRIPT_NOT_RUN_STATUS`]) rather than a success for work
/// nothing did.
///
/// The script RUNS for a request that asks for everything about its document but the BODY, as it
/// does for the one that asks for the document — the method travels to it, so the script is what
/// decides what such a request produces — and the body is then left off the answer, exactly as
/// the static reading beside this one leaves a document's off ([`super::container_servers`]).
#[must_use]
pub(super) fn executed(
    scripts: &ContainerScripts,
    server: &ServingProgram,
    method: &str,
    path: &str,
) -> Option<AddressAnswer> {
    let requested = cgi_scripts::requested_script(&server.document_root, path, |candidate| {
        scripts.filesystem.is_file(candidate)
    })?;
    let asked = method.trim().to_ascii_uppercase();
    // A method the server serves no document for is one it runs no script for either: the static
    // reading beside this one answers such a request, as it does for every path.
    if !SCRIPT_METHODS.contains(&asked.as_str()) {
        return None;
    }
    Some(match ran(scripts, server, &asked, &requested) {
        Some(written) => {
            let answered = cgi_scripts::script_answer(&written);
            AddressAnswer {
                status: answered.status,
                content_type: answered.content_type,
                // A request that asks for everything about the document but its body is answered
                // without one.
                body: if asked == BODYLESS_METHOD {
                    Vec::new()
                } else {
                    answered.body
                },
            }
        }
        None => AddressAnswer {
            status: cgi_scripts::SCRIPT_NOT_RUN_STATUS,
            content_type: None,
            body: Vec::new(),
        },
    })
}

/// What one run of the script `requested` WROTE on its standard output — and `None` for a script
/// this session ran nothing of (see [`executed`]).
///
/// The session's standard ERROR is not part of it: a script's output is the response, and what it
/// reported it could not do is the server's error log rather than the document.
fn ran(
    scripts: &ContainerScripts,
    server: &ServingProgram,
    method: &str,
    requested: &RequestedScript,
) -> Option<String> {
    let text = scripts.filesystem.read(&requested.script_path).ok()?;
    // "#!": the program that runs the script. A line naming a shell is this session's to perform,
    // one naming anything else is a program the container's IMAGE holds and this session does
    // not, and a script with no such line is run by the shell — which is what a shell that could
    // not hand the file to the kernel does with it.
    if !script_interpreter(&text)
        .is_none_or(|named| NESTED_SHELL_NAMES.contains(&command_base_name(&named)))
    {
        return None;
    }
    // The container's own environment first, then the interface's variables: those are the
    // request's, so a container that exports a name of its own does not shadow what the server
    // states about the request it is answering.
    let mut variables = scripts.environment.clone();
    variables.extend(cgi_scripts::meta_variables(requested, method, server));
    // The directory the script runs in is the one holding it, which is where a server puts a
    // script it runs.
    let working_directory = ::service_common::posix_shell_volume::parent_path(
        &requested.script_path,
    )
    .unwrap_or_else(|| server.document_root.clone());
    let script_path = requested.script_path.clone();
    scripts.filesystem.in_layer_volume(move |volume| {
        let mut session = ShellSession::in_volume(variables, script_session_config(), volume)
            // The two streams are the script's own: standard output is the response and
            // standard error is what it reported it could not do.
            .reporting_both_streams()
            .in_directory(&working_directory)
            // `$0` is the name the script was invoked under, which is the file the server ran.
            .with_arguments(vec![script_path]);
        // The whole script is read by the grammar in ONE piece, so a here-document opened on one
        // line carries the lines under it and the status is the last command's.
        let _status = session.run(&text);
        let written = stream_text(session.output(), session.output_ends_with_newline());
        // A script this session performed NO command of wrote nothing that was really produced:
        // such a run answers no document at all (see [`executed`]).
        let ran_something = session.unresolved_commands() == 0 || !written.is_empty();
        (ran_something.then_some(written), session.into_volume())
    })
}

/// What a script's session is constructed with: the bounds and the output one run of a
/// caller-supplied script is given (see the module docs).
fn script_session_config() -> SessionConfig {
    SessionConfig {
        bounds: Bounds {
            commands: MAX_SCRIPT_COMMANDS,
            sleep_seconds: MAX_SCRIPT_STATED_SLEEP_SECONDS,
            ..Bounds::default()
        },
        output: Some(OutputLimits {
            lines: MAX_SCRIPT_OUTPUT_LINES,
            line_bytes: MAX_SCRIPT_OUTPUT_LINE_BYTES,
        }),
        ..SessionConfig::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The server the rows below are requests to: the small server's own invocation of the
    /// directory it serves, on the port that invocation names.
    fn server() -> ServingProgram {
        ServingProgram {
            software: "httpd".to_string(),
            port: 80,
            document_root: "/www".to_string(),
        }
    }

    /// A container holding `files`, as a container's program leaves them.
    fn container(files: &[(&str, &str)]) -> ContainerScripts {
        let mut filesystem = ContainerFilesystem::default();
        for (path, contents) in files {
            filesystem
                .write(path, contents, false)
                .unwrap_or_else(|refusal| panic!("the file {path} must be written: {refusal:?}"));
        }
        ContainerScripts::new(filesystem, ::std::collections::BTreeMap::new())
    }

    /// RULE: a request naming a script under the server's CGI directory is answered by RUNNING
    /// that script, with the status and body its run produced; a request naming no script there
    /// is not answered here at all.
    ///
    /// The rows span what the rule generalises over: a script writing a document alone, one
    /// writing a header block of its own, one asking for a status of its own, one whose
    /// interpreter line names a shell and one naming a program this session has none of, a
    /// request that asks for everything about the document but its body, a request for a method
    /// no script is run for, a path the directory holds nothing at, and a path outside the
    /// directory.
    #[test]
    fn a_request_naming_a_script_is_answered_by_running_it() {
        // What one row expects: the status and the body, and `None` for a request this reading
        // answers nothing for.
        type Answered = Option<(u16, &'static str)>;
        let rows: &[(&str, &str, &str, &str, Answered)] = &[
            (
                "a script writing a document alone",
                "/cgi-bin/plain",
                "GET",
                "echo done\n",
                Some((200, "done\n")),
            ),
            (
                "a script writing a header block of its own",
                "/cgi-bin/typed",
                "GET",
                "printf 'Content-Type: text/plain\\n\\n'\necho typed\n",
                Some((200, "typed\n")),
            ),
            (
                "a script asking for a status of its own",
                "/cgi-bin/refusing",
                "GET",
                "printf 'Status: 404 Not Found\\n\\n'\necho gone\n",
                Some((404, "gone\n")),
            ),
            (
                "a script whose interpreter line names a shell",
                "/cgi-bin/shelled",
                "POST",
                "#!/bin/sh\necho posted\n",
                Some((200, "posted\n")),
            ),
            (
                "a request asking for everything about the document but its body",
                "/cgi-bin/headed",
                "HEAD",
                "#!/bin/sh\nprintf 'Content-Type: text/plain\\n\\n'\necho headed\n",
                Some((200, "")),
            ),
            (
                "a script whose interpreter line names a program this session has none of",
                "/cgi-bin/foreign",
                "GET",
                "#!/usr/bin/perl\nprint \"never\";\n",
                Some((500, "")),
            ),
            (
                "a method no script is run for",
                "/cgi-bin/plain",
                "DELETE",
                "echo done\n",
                None,
            ),
            (
                "a path the directory holds nothing at",
                "/cgi-bin/absent",
                "GET",
                "echo done\n",
                None,
            ),
            (
                "a path outside the directory",
                "/index.html",
                "GET",
                "echo done\n",
                None,
            ),
        ];
        for (case, path, method, script, expected) in rows {
            // The container holds the page it serves statically, and the row's own script at the
            // path that row requests — except the row whose path the directory holds nothing at.
            let mut files: Vec<(String, &str)> = vec![("/www/index.html".to_string(), "the page\n")];
            if path.starts_with("/cgi-bin/") && *path != "/cgi-bin/absent" {
                files.push((format!("/www{path}"), script));
            }
            let held: Vec<(&str, &str)> = files
                .iter()
                .map(|(path, contents)| (path.as_str(), *contents))
                .collect();
            let scripts = container(&held);
            let answered = executed(&scripts, &server(), method, path);
            let read = answered.as_ref().map(|answer| {
                (
                    answer.status,
                    String::from_utf8_lossy(&answer.body).to_string(),
                )
            });
            let wanted = expected.map(|(status, body)| (status, body.to_string()));
            assert_eq!(
                read, wanted,
                "case {case:?}: expected {wanted:?}, got {read:?}"
            );
        }
    }

    /// RULE: what a script WRITES to the container's filesystem stays written — the next reader
    /// of that container sees it — and what the script reads is what the container holds now.
    #[test]
    fn what_a_script_writes_is_the_containers_filesystem_from_then_on() {
        let scripts = container(&[
            ("/tmp/healthy", "up\n"),
            (
                "/www/cgi-bin/break",
                "#!/bin/sh\nrm -f /tmp/healthy\necho BROKEN\n",
            ),
        ]);
        let before = scripts.filesystem.is_file("/tmp/healthy");
        assert!(
            before,
            "case \"before the script ran\": expected the container to hold the file its program \
             wrote, got {before}"
        );
        let answered = executed(&scripts, &server(), "GET", "/cgi-bin/break")
            .expect("the request names the script the container holds");
        assert_eq!(
            answered.status, 200,
            "case \"the script that removes the file\": expected the run's own status, got {:?}",
            answered
        );
        assert_eq!(
            String::from_utf8_lossy(&answered.body),
            "BROKEN\n",
            "case \"the script that removes the file\": expected what it wrote, got {:?}",
            answered
        );
        let after = scripts.filesystem.is_file("/tmp/healthy");
        assert!(
            !after,
            "case \"after the script ran\": expected the file it removed to be gone, got {after}"
        );
        // The rest of the container's filesystem is untouched: a run writes what the script
        // wrote and nothing else.
        let page = scripts.filesystem.read("/www/cgi-bin/break");
        assert!(
            page.is_ok(),
            "case \"the script itself\": expected it still held, got {page:?}"
        );
    }

    /// RULE: a script is run with the Common Gateway Interface's own variables, so what it writes
    /// out of them is the request it was asked for.
    #[test]
    fn a_script_reads_the_request_out_of_the_interfaces_variables() {
        let scripts = container(&[(
            "/www/cgi-bin/report",
            "#!/bin/sh\necho \"$REQUEST_METHOD $SCRIPT_NAME $PATH_INFO $QUERY_STRING\"\n",
        )]);
        let rows: &[(&str, &str, &str, &str)] = &[
            (
                "the script alone",
                "GET",
                "/cgi-bin/report",
                "GET /cgi-bin/report  \n",
            ),
            (
                "extra path and a query with it",
                "POST",
                "/cgi-bin/report/now?mode=hard",
                "POST /cgi-bin/report /now mode=hard\n",
            ),
        ];
        for (case, method, path, expected) in rows {
            let answered = executed(&scripts, &server(), method, path)
                .unwrap_or_else(|| panic!("case {case:?}: the request names the script"));
            let body = String::from_utf8_lossy(&answered.body).to_string();
            assert_eq!(
                body, *expected,
                "case {case:?}: expected {expected:?}, got {body:?}"
            );
        }
    }
}
