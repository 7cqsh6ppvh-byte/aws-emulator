// SPDX-License-Identifier: CC0-1.0

//! The SCRIPTS a static web server EXECUTES: which request names one, the environment it is run
//! with, and how what it wrote becomes the response.
//!
//! # The rule this module implements
//!
//! A web server does not only read documents off the directory it serves. Every server of the
//! catalog beside it ([`super::static_web_servers`]) also serves a CGI DIRECTORY: a request whose
//! path names a script there is answered by RUNNING that script and sending what it wrote.
//! BusyBox's `httpd` documents that directory as `cgi-bin` under the home directory it serves
//! ([`CGI_DIRECTORY`]), and the Apache HTTP Server's shipped configuration maps the same URL
//! prefix onto its own script directory — so the one reading both services of this emulator need
//! is: the first segment under the served root names the CGI directory, and the longest prefix of
//! what follows that the machine HOLDS as a file is the script, the rest of the path travelling
//! with the request as [`PATH_INFO_VARIABLE`].
//!
//! What the script is run WITH is the Common Gateway Interface's own: the meta-variables of
//! CGI/1.1 ([`meta_variables`]) — the method, the script's own URL path, the extra path, the query
//! and the server's identity — in the environment of the program the server started, which a
//! process it starts inherits.
//!
//! What it ANSWERS with is what the script wrote on its standard output
//! ([`script_answer`]): a header block ended by a blank line, whose `Status` field is the status
//! and whose `Content-Type` field is the media type, and then the body. A script that wrote no
//! such block wrote a body alone, which is sent with [`SCRIPT_ANSWERED_STATUS`] — the status the
//! server puts in front of output that carries none of its own. A script the server could not run
//! at all answers [`SCRIPT_NOT_RUN_STATUS`]: nothing ran, so there is no output to send and no
//! success to report.
//!
//! # What is here and what is not
//!
//! This module READS and WRITES text: which script a path names (asked of the caller, which holds
//! the files), which variables the run is given, and what one run's output comes to. It runs
//! nothing — the service whose workload holds the script is what executes it, in that workload's
//! own session, over that workload's own filesystem — and it reaches no host path, process or
//! socket.

use std::collections::BTreeMap;

/// The directory a server EXECUTES what it serves out of, as BusyBox's `httpd` documents it
/// (`/cgi-bin/` under the home directory it was given) and as the Apache HTTP Server's shipped
/// configuration maps it.
pub const CGI_DIRECTORY: &str = "cgi-bin";

/// The interface version a server states to the script it runs, which is what CGI/1.1 names
/// itself.
pub const GATEWAY_INTERFACE: &str = "CGI/1.1";

/// The protocol version the request was made with, as the variable carrying it spells one.
pub const SERVER_PROTOCOL: &str = "HTTP/1.1";

/// The meta-variables of CGI/1.1 this reading fills, as the interface names them.
pub const GATEWAY_INTERFACE_VARIABLE: &str = "GATEWAY_INTERFACE";
pub const REQUEST_METHOD_VARIABLE: &str = "REQUEST_METHOD";
pub const SCRIPT_NAME_VARIABLE: &str = "SCRIPT_NAME";
pub const PATH_INFO_VARIABLE: &str = "PATH_INFO";
pub const PATH_TRANSLATED_VARIABLE: &str = "PATH_TRANSLATED";
pub const QUERY_STRING_VARIABLE: &str = "QUERY_STRING";
pub const SERVER_PROTOCOL_VARIABLE: &str = "SERVER_PROTOCOL";
pub const SERVER_PORT_VARIABLE: &str = "SERVER_PORT";
pub const SERVER_SOFTWARE_VARIABLE: &str = "SERVER_SOFTWARE";

/// The status a server answers a script's output with where that output states none of its own:
/// the script ran and wrote a document, which is the success a server sends in front of it.
pub const SCRIPT_ANSWERED_STATUS: u16 = 200;

/// The status a server answers a request whose script it could NOT run with: the request named a
/// script, nothing ran it, and no document was produced — which is the server's own failure
/// rather than a document or a refusal.
pub const SCRIPT_NOT_RUN_STATUS: u16 = 500;

/// The response field whose value is the STATUS the script asked for, and the one naming the
/// media type of what it wrote.
const STATUS_FIELD: &str = "status";
const CONTENT_TYPE_FIELD: &str = "content-type";

/// The statuses a response may carry, which is the range of an HTTP status code: a `Status` field
/// stating anything outside it states no status at all.
const SCRIPT_STATUSES: ::std::ops::RangeInclusive<u16> = 100..=599;

/// How many segments one request path may carry before this reading gives up on finding a script
/// in it. THIS NUMBER IS THE EMULATOR'S: the path is request-controlled and each segment of it
/// costs one question of the machine's filesystem, so the search is bounded here rather than by
/// the length a caller chose. It is the depth a server reads a tree to anyway
/// (`…ecs…::state::container_servers::MAX_SERVED_DEPTH`).
pub const MAX_SCRIPT_PATH_SEGMENTS: usize = 32;

/// How many header FIELDS one script's output may open with. The emulator's number too: the
/// output is a caller-supplied program's, so a block carrying more fields than this is read as no
/// header block at all rather than held.
pub const MAX_SCRIPT_HEADER_FIELDS: usize = 32;

/// WHICH script one request names, and the parts of the request that travel with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RequestedScript {
    /// The absolute path of the script in the machine's own filesystem — under the directory the
    /// server serves, so nothing outside that directory can be named.
    pub script_path: String,
    /// The URL path of the script itself, which is what [`SCRIPT_NAME_VARIABLE`] carries.
    pub script_name: String,
    /// The rest of the request's path, which the script reads as
    /// [`PATH_INFO_VARIABLE`] — empty for a request that named nothing past the script.
    pub path_info: String,
    /// The query the request carried, without its `?`, which is what
    /// [`QUERY_STRING_VARIABLE`] carries — empty for a request that carried none.
    pub query_string: String,
}

/// The script the request for `path` names under the CGI directory of the server serving
/// `document_root` — `None` for a request that names none: one whose path does not lead into that
/// directory, one no prefix of which the machine holds a file at (`holds_file` is asked), and one
/// whose path carries more segments than this reading walks ([`MAX_SCRIPT_PATH_SEGMENTS`]).
///
/// The path's segments are normalised first ([`super::static_web_servers::served_path`]), so a
/// request cannot name anything outside the served directory, and the SCRIPT is the longest
/// prefix of the normalised path the machine holds a file at — which is how a server resolves a
/// script whose request carries extra path after it.
#[must_use]
pub fn requested_script(
    document_root: &str,
    path: &str,
    holds_file: impl Fn(&str) -> bool,
) -> Option<RequestedScript> {
    let root = document_root.trim_end_matches('/');
    // The query is not part of the path a script is looked up by: it travels with the request.
    let requested = path.split(['?', '#']).next().unwrap_or(path);
    let query_string = path
        .split_once('?')
        .map(|(_, rest)| rest.split('#').next().unwrap_or(rest))
        .unwrap_or_default()
        .to_string();
    let under = super::static_web_servers::served_path(root, requested);
    let relative = under.strip_prefix(root)?;
    let segments: Vec<&str> = relative.split('/').filter(|part| !part.is_empty()).collect();
    if segments.len() > MAX_SCRIPT_PATH_SEGMENTS || segments.first() != Some(&CGI_DIRECTORY) {
        return None;
    }
    // The longest prefix that is a FILE of the machine is the script; what follows it is the
    // request's extra path. The directory itself is no script, so a prefix is at least the
    // directory and one name inside it.
    for cut in (2..=segments.len()).rev() {
        let named = segments[..cut].join("/");
        let script_path = format!("{root}/{named}");
        if !holds_file(&script_path) {
            continue;
        }
        let rest = segments[cut..].join("/");
        return Some(RequestedScript {
            script_path,
            script_name: format!("/{named}"),
            path_info: if rest.is_empty() {
                String::new()
            } else {
                format!("/{rest}")
            },
            query_string,
        });
    }
    None
}

/// The server one script is being run BY, as the meta-variables naming it report it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServingProgram {
    /// The server's own name, which is what [`SERVER_SOFTWARE_VARIABLE`] carries.
    pub software: String,
    /// The port it is listening on, which is what [`SERVER_PORT_VARIABLE`] carries.
    pub port: i32,
    /// The directory it serves, which is what the extra path is translated against
    /// ([`PATH_TRANSLATED_VARIABLE`]).
    pub document_root: String,
}

/// The CGI/1.1 meta-variables one run of `requested` is given, for a request made with `method`
/// to `server`.
///
/// Only the variables this seam really holds a value for are filled: the interface version, the
/// request's method, the script's own URL path, the extra path (and its translation under the
/// served directory, for a request that carried one), the query, the protocol version and the
/// server's port and name. A variable whose value is the CLIENT's — its address, the
/// authentication it used, the body it sent — is absent, because a request resolved through this
/// emulator's own records carries none of them, and nothing is invented for one.
#[must_use]
pub fn meta_variables(
    requested: &RequestedScript,
    method: &str,
    server: &ServingProgram,
) -> BTreeMap<String, String> {
    let mut variables: BTreeMap<String, String> = BTreeMap::new();
    variables.insert(
        GATEWAY_INTERFACE_VARIABLE.to_string(),
        GATEWAY_INTERFACE.to_string(),
    );
    variables.insert(
        REQUEST_METHOD_VARIABLE.to_string(),
        method.trim().to_ascii_uppercase(),
    );
    variables.insert(
        SCRIPT_NAME_VARIABLE.to_string(),
        requested.script_name.clone(),
    );
    variables.insert(PATH_INFO_VARIABLE.to_string(), requested.path_info.clone());
    if !requested.path_info.is_empty() {
        variables.insert(
            PATH_TRANSLATED_VARIABLE.to_string(),
            format!(
                "{}{}",
                server.document_root.trim_end_matches('/'),
                requested.path_info
            ),
        );
    }
    variables.insert(
        QUERY_STRING_VARIABLE.to_string(),
        requested.query_string.clone(),
    );
    variables.insert(
        SERVER_PROTOCOL_VARIABLE.to_string(),
        SERVER_PROTOCOL.to_string(),
    );
    variables.insert(SERVER_PORT_VARIABLE.to_string(), server.port.to_string());
    variables.insert(
        SERVER_SOFTWARE_VARIABLE.to_string(),
        server.software.clone(),
    );
    variables
}

/// What one run of a script ANSWERS: the status, the media type of what it wrote, and the bytes
/// of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptAnswer {
    /// The status the response carries.
    pub status: u16,
    /// The media type of the body, where the script named one.
    pub content_type: Option<String>,
    /// The bytes of the body.
    pub body: Vec<u8>,
}

/// The response the output `written` is: the header block the script wrote, where it wrote one,
/// and the body under it.
///
/// A script's output is "a parsable set of header fields, followed by a blank line, followed by a
/// response body" — so the block before the first blank line is read as header fields by the
/// maintained HTTP header parser ([`header_block`]), and output it cannot read as a set of them
/// is a body alone. The `Status` field names the status and the `Content-Type` field the media
/// type; a block naming neither leaves the server's own ([`SCRIPT_ANSWERED_STATUS`], and no media
/// type).
///
/// Output carrying no such block is a body alone, which the server sends under its own status —
/// what a server that prefixes its own status line to a script's output does.
#[must_use]
pub fn script_answer(written: &str) -> ScriptAnswer {
    let (fields, body) = header_block(written);
    let mut status = SCRIPT_ANSWERED_STATUS;
    let mut content_type = None;
    for (name, value) in fields {
        if name == STATUS_FIELD {
            // "Status: nnn reason": the status is the first word, and the reason is the server's
            // to phrase for the status it sends.
            if let Some(stated) = value
                .split_whitespace()
                .next()
                .and_then(|code| code.parse::<u16>().ok())
                .filter(|code| SCRIPT_STATUSES.contains(code))
            {
                status = stated;
            }
        } else if name == CONTENT_TYPE_FIELD && !value.is_empty() {
            content_type = Some(value);
        }
    }
    ScriptAnswer {
        status,
        content_type,
        body: body.into_bytes(),
    }
}

/// The header FIELDS `written` opens with, each as its lower-cased name and its trimmed value,
/// and the body under them — and no field at all for output whose first block is not a parsable
/// set of them, whose whole text is then the body.
///
/// The fields are read by the maintained HTTP header parser (`httparse`), which is what decides
/// whether the output opens with a parsable set of them: a line that is no field (a document's
/// first line, a name carrying whitespace) and a block carrying more fields than
/// [`MAX_SCRIPT_HEADER_FIELDS`] are both output with no block at all.
fn header_block(written: &str) -> (Vec<(String, String)>, String) {
    let mut fields = [::httparse::EMPTY_HEADER; MAX_SCRIPT_HEADER_FIELDS];
    let Ok(::httparse::Status::Complete((consumed, parsed))) =
        ::httparse::parse_headers(written.as_bytes(), &mut fields)
    else {
        return (Vec::new(), written.to_string());
    };
    if parsed.is_empty() {
        return (Vec::new(), written.to_string());
    }
    let read = parsed
        .iter()
        .map(|field| {
            (
                field.name.to_ascii_lowercase(),
                String::from_utf8_lossy(field.value).trim().to_string(),
            )
        })
        .collect();
    // Everything the header block did not take is the body, from the boundary that parser read
    // the block up to.
    (read, written.get(consumed..).unwrap_or_default().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RULE: a request names a script exactly when its normalised path leads into the server's
    /// CGI directory and the machine holds a file at the longest prefix of it — the rest of the
    /// path and the query travelling with the request.
    ///
    /// The rows span what the reading generalises over: the script itself, the same with extra
    /// path after it and with a query, a request whose path has to be normalised (a `.` segment,
    /// a `..` that cannot climb above the root, a doubled separator), a name the directory holds
    /// nothing at, the directory itself, a path that is not under the directory at all, and a
    /// path carrying more segments than the reading walks.
    #[test]
    fn a_request_under_the_cgi_directory_names_the_script_the_machine_holds() {
        let held = ["/www/cgi-bin/break", "/www/cgi-bin/tools/report"];
        let holds_file = |path: &str| held.contains(&path);
        // What one row expects: the script's path, its URL path, the extra path and the query.
        type Named = Option<(&'static str, &'static str, &'static str, &'static str)>;
        let rows: &[(&str, &str, Named)] = &[
            (
                "the script itself",
                "/cgi-bin/break",
                Some(("/www/cgi-bin/break", "/cgi-bin/break", "", "")),
            ),
            (
                "the same with a query",
                "/cgi-bin/break?who=probe&times=2",
                Some((
                    "/www/cgi-bin/break",
                    "/cgi-bin/break",
                    "",
                    "who=probe&times=2",
                )),
            ),
            (
                "the same with extra path after it",
                "/cgi-bin/break/now",
                Some(("/www/cgi-bin/break", "/cgi-bin/break", "/now", "")),
            ),
            (
                "extra path and a query together",
                "/cgi-bin/break/now/again?mode=hard",
                Some((
                    "/www/cgi-bin/break",
                    "/cgi-bin/break",
                    "/now/again",
                    "mode=hard",
                )),
            ),
            (
                "a script deeper inside the directory",
                "/cgi-bin/tools/report",
                Some((
                    "/www/cgi-bin/tools/report",
                    "/cgi-bin/tools/report",
                    "",
                    "",
                )),
            ),
            (
                "a path that has to be normalised",
                "/cgi-bin/./tools//../break",
                Some(("/www/cgi-bin/break", "/cgi-bin/break", "", "")),
            ),
            (
                "a climb that cannot reach above the served directory",
                "/cgi-bin/../../cgi-bin/break",
                Some(("/www/cgi-bin/break", "/cgi-bin/break", "", "")),
            ),
            ("a name the directory holds nothing at", "/cgi-bin/absent", None),
            ("the directory itself", "/cgi-bin/", None),
            ("a path that is not under the directory", "/index.html", None),
            (
                "a directory that only starts like it",
                "/cgi-bin-tools/break",
                None,
            ),
            ("no path at all", "", None),
        ];
        for (case, path, expected) in rows {
            let read = requested_script("/www", path, holds_file);
            let wanted = expected.map(|(script, name, info, query)| RequestedScript {
                script_path: script.to_string(),
                script_name: name.to_string(),
                path_info: info.to_string(),
                query_string: query.to_string(),
            });
            assert_eq!(
                read, wanted,
                "case {case:?}: expected {wanted:?}, got {read:?}"
            );
        }
        // A path longer than the reading walks names no script, whatever the machine holds.
        let deep = format!("/cgi-bin/{}", "down/".repeat(MAX_SCRIPT_PATH_SEGMENTS));
        let read = requested_script("/www", &deep, holds_file);
        assert_eq!(
            read, None,
            "case \"a path past the segments this reading walks\": expected no script, got {read:?}"
        );
    }

    /// RULE: a run is given the CGI/1.1 meta-variables of the request that named the script, and
    /// nothing whose value this seam does not hold.
    #[test]
    fn a_run_is_given_the_interfaces_own_variables() {
        let server = ServingProgram {
            software: "httpd".to_string(),
            port: 8080,
            document_root: "/www".to_string(),
        };
        let plain = RequestedScript {
            script_path: "/www/cgi-bin/break".to_string(),
            script_name: "/cgi-bin/break".to_string(),
            path_info: String::new(),
            query_string: String::new(),
        };
        let carried = RequestedScript {
            path_info: "/now".to_string(),
            query_string: "mode=hard".to_string(),
            ..plain.clone()
        };
        /// One row: the case, the request that named the script, the method it was made with,
        /// and the variables the run has to be given.
        type Row<'a> = (&'a str, &'a RequestedScript, &'a str, &'a [(&'a str, &'a str)]);
        let rows: &[Row<'_>] = &[
            (
                "a request naming the script alone",
                &plain,
                "get",
                &[
                    (GATEWAY_INTERFACE_VARIABLE, GATEWAY_INTERFACE),
                    (REQUEST_METHOD_VARIABLE, "GET"),
                    (SCRIPT_NAME_VARIABLE, "/cgi-bin/break"),
                    (PATH_INFO_VARIABLE, ""),
                    (QUERY_STRING_VARIABLE, ""),
                    (SERVER_PROTOCOL_VARIABLE, SERVER_PROTOCOL),
                    (SERVER_PORT_VARIABLE, "8080"),
                    (SERVER_SOFTWARE_VARIABLE, "httpd"),
                ],
            ),
            (
                "one carrying extra path and a query",
                &carried,
                "POST",
                &[
                    (GATEWAY_INTERFACE_VARIABLE, GATEWAY_INTERFACE),
                    (REQUEST_METHOD_VARIABLE, "POST"),
                    (SCRIPT_NAME_VARIABLE, "/cgi-bin/break"),
                    (PATH_INFO_VARIABLE, "/now"),
                    (PATH_TRANSLATED_VARIABLE, "/www/now"),
                    (QUERY_STRING_VARIABLE, "mode=hard"),
                    (SERVER_PROTOCOL_VARIABLE, SERVER_PROTOCOL),
                    (SERVER_PORT_VARIABLE, "8080"),
                    (SERVER_SOFTWARE_VARIABLE, "httpd"),
                ],
            ),
        ];
        for (case, requested, method, expected) in rows {
            let read = meta_variables(requested, method, &server);
            let wanted: BTreeMap<String, String> = expected
                .iter()
                .map(|(name, value)| ((*name).to_string(), (*value).to_string()))
                .collect();
            assert_eq!(
                read, wanted,
                "case {case:?}: expected {wanted:?}, got {read:?}"
            );
        }
    }

    /// RULE: a script's output is a header block and a body, and the status and media type the
    /// response carries are the ones those fields name — with the server's own status for output
    /// that names none.
    ///
    /// The rows span what the reading generalises over: a block naming a media type, one naming a
    /// status as well, a status carrying a reason phrase, a status outside the statuses a response
    /// may carry, the separator written with carriage returns, output with no block at all, output
    /// whose first line only looks like a field, an empty body under a block, and output that is
    /// empty altogether.
    #[test]
    fn what_a_script_wrote_is_the_response_its_header_block_states() {
        // The expectation of one row: the status, the media type and the body.
        type Answered = (u16, Option<&'static str>, &'static str);
        let rows: &[(&str, &str, Answered)] = &[
            (
                "a block naming the media type",
                "Content-Type: text/plain\n\nbroken\n",
                (200, Some("text/plain"), "broken\n"),
            ),
            (
                "a block naming a status too",
                "Status: 404\nContent-Type: text/plain\n\nnothing here\n",
                (404, Some("text/plain"), "nothing here\n"),
            ),
            (
                "a status carrying its reason phrase",
                "Status: 503 Service Unavailable\n\n",
                (503, None, ""),
            ),
            (
                "a status outside the statuses a response carries",
                "Status: 99\nContent-Type: text/plain\n\nbody\n",
                (200, Some("text/plain"), "body\n"),
            ),
            (
                "the separator written with carriage returns",
                "Content-Type: text/html\r\n\r\n<p>up</p>\n",
                (200, Some("text/html"), "<p>up</p>\n"),
            ),
            (
                "output with no header block at all",
                "MARKER-BREAK-OK\n",
                (200, None, "MARKER-BREAK-OK\n"),
            ),
            (
                "output whose first line only looks like a field",
                "note: this is the document\nand this is more of it\n",
                (
                    200,
                    None,
                    "note: this is the document\nand this is more of it\n",
                ),
            ),
            (
                "a field name carrying whitespace, which is no field",
                "not a field: value\n\nbody\n",
                (200, None, "not a field: value\n\nbody\n"),
            ),
            (
                "a block over an empty body",
                "Content-Type: text/plain\n\n",
                (200, Some("text/plain"), ""),
            ),
            ("output that is empty altogether", "", (200, None, "")),
        ];
        for (case, written, (status, content_type, body)) in rows {
            let read = script_answer(written);
            let wanted = ScriptAnswer {
                status: *status,
                content_type: content_type.map(str::to_string),
                body: body.as_bytes().to_vec(),
            };
            assert_eq!(
                read, wanted,
                "case {case:?}: expected {wanted:?}, got {read:?}"
            );
        }
    }
}
