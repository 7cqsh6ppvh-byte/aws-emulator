// SPDX-License-Identifier: CC0-1.0

//! The INSTANCE METADATA SERVICE one emulated node publishes to the programs running inside
//! it, and the HTTP client those programs read it with.
//!
//! # Why a node needs one
//!
//! A node's own facts are published TO it, at a link-local address only that node can reach,
//! and a program inside it is how they are read: "this document can be found by running the
//! following command from the instance", followed by a `curl` of that address, is how Amazon
//! ECS's `RegisterContainerInstance` documents obtaining the identity document an agent
//! registers with, and the same address publishes the instance's id, its type, its addresses
//! and the zone it is in. A node with no metadata service has no way to answer "which machine
//! am I", so every program inside it — a container agent, a cloud-init script, an Amazon EMR
//! bootstrap action — is stuck.
//!
//! Two kinds of node in this emulator publish one: an Amazon EC2 instance's guest, and a node
//! of an Amazon EMR cluster. WHAT each publishes is its own service's fact
//! ([`PublishedInstanceMetadata`], implemented by the service that holds the node); the wire —
//! the address, the session token a request presents, the STATUS each request is answered with
//! ([`METADATA_OK`] and the refusals beside it), the client's options and the statuses it exits
//! with — is the same for both and is therefore stated HERE rather than once per service.
//!
//! # What a program reads back
//!
//! A program reads the document the service served, and it reads the STATUS the service
//! answered through the format the client was asked to write once the transfer was over
//! (`-w '%{http_code}'`, [`written_out`]) — which is how a script observes the enforcement
//! boundary of this service rather than guessing it from an empty body: a read made without the
//! session token on a node that requires one is answered [`METADATA_UNAUTHORIZED`], a token
//! request stating a lifetime outside the range the service issues a token for is answered
//! [`METADATA_BAD_REQUEST`], and a path the node publishes nothing at is answered
//! [`METADATA_NOT_FOUND`]. The client's own exit status is not that status: a transfer it made
//! is a success however the service answered it, unless it was asked to report an HTTP error as
//! a failure ([`HTTP_RETURNED_ERROR`]).
//!
//! # No network, no host
//!
//! The client below is a PROGRAM OF THE NODE, performed by the same bounded, in-process shell
//! session the node's own programs run in ([`crate::posix_shell_session`]): it opens no socket,
//! resolves no name and reads no host path. NOTHING HERE DIALS ANYTHING — the emulator SERVES
//! this address to its own node — which is why the address is held as its four octets
//! ([`METADATA_ADDRESS_OCTETS`]) and the only thing it is ever used for is comparing the HOST
//! of a URL a program named. An invocation naming any other address is one this client performs
//! nothing of, which the session reports as a command it could not run, because such a node has
//! no network to reach one over.

use ::std::fmt::Debug;

use crate::posix_shell_session::{EnvironmentPrograms, ProgramFiles, ProgramOutcome};

/// The link-local address a node's metadata service is published at, as its four octets: an
/// address in the IPv4 link-local space (RFC 3927), which is where every documented metadata
/// read of a node is addressed.
///
/// Held as octets rather than as text because nothing here DIALS it — this emulator serves it
/// to its own node — and because the one use it has is the host comparison in
/// [`metadata_path`].
pub const METADATA_ADDRESS_OCTETS: [u8; 4] = [169, 254, 169, 254];

/// That address as the HOST of a URL, which is the form a program's URL carries it in.
#[must_use]
pub fn metadata_address() -> String {
    ::std::net::Ipv4Addr::from(METADATA_ADDRESS_OCTETS).to_string()
}

/// The program of the node that reads it: the HTTP client every AWS document spells a metadata
/// read with.
pub const METADATA_CLIENT: &str = "curl";

/// The path a session token is asked for, which is the one PUT the metadata service takes
/// (IMDSv2).
pub const METADATA_TOKEN_PATH: &str = "/latest/api/token";

/// The header a PUT asking for a session token states its lifetime in, which that request has
/// to carry.
pub const METADATA_TOKEN_TTL_HEADER: &str = "x-aws-ec2-metadata-token-ttl-seconds";

/// The header a request presents a session token in.
pub const METADATA_TOKEN_HEADER: &str = "x-aws-ec2-metadata-token";

/// The prefix of every metadata path that publishes a node FACT.
pub const METADATA_PREFIX: &str = "/latest/meta-data";

/// The status the client exits with when it could not connect to the address at all
/// (`CURLE_COULDNT_CONNECT`), which is what a node whose metadata endpoint is turned off
/// answers: there is nothing listening for it.
pub const COULD_NOT_CONNECT: i32 = 7;

/// The status it exits with when the transfer ran out of the time it was allowed
/// (`CURLE_OPERATION_TIMEDOUT`, "28  Operation timeout" in the curl manual's exit codes), which
/// is what a client answers for packets NOTHING CARRIED: no refusal came back, so the attempt
/// ends at the deadline the caller gave it (`-m`/`--max-time`) rather than at an answer. It is
/// the one outcome that tells a dropped packet from a refused connection
/// ([`COULD_NOT_CONNECT`]), which is the difference a probe of a network path is written to
/// find.
pub const OPERATION_TIMED_OUT: i32 = 28;

/// The status it exits with for a response it reports as an error
/// (`CURLE_HTTP_RETURNED_ERROR`), which the client answers only when it was asked to fail on
/// one (`-f`): a path the metadata service publishes nothing at, and a request it will not
/// answer without a session token. Asked for nothing, the client reports a status of success
/// and writes no body, since the body of such a response is the service's own error page,
/// which this metadata service publishes none of.
pub const HTTP_RETURNED_ERROR: i32 = 22;

/// The status it exits with when it could not write the file it was told to write
/// (`CURLE_WRITE_ERROR`).
pub const WRITE_ERROR: i32 = 23;

/// How many bytes one session token is minted out of.
const TOKEN_BYTES: usize = 32;

/// The statuses a node's metadata service ANSWERS a request with, which is what a client asked
/// to report the response code reports and what `-f`/`--fail` decides on. They are the ones the
/// Amazon EC2 User Guide publishes for the service ("Instance metadata and user data", the
/// error codes a metadata request is answered with):
///
/// * the request was served;
/// * a token request that did not state the lifetime it asks for is a bad request;
/// * a read that presented no valid session token where the node requires one is unauthorized;
/// * a path the service publishes nothing at is not found;
/// * a method the addressed path does not take is not allowed;
/// * a request this process could not complete at all — a session token it could not mint —
///   leaves the service unable to serve it.
const SERVED: u16 = 200;
const BAD_REQUEST: u16 = 400;
const UNAUTHORIZED: u16 = 401;
const NOT_FOUND: u16 = 404;
const METHOD_NOT_ALLOWED: u16 = 405;
const SERVICE_UNAVAILABLE: u16 = 503;

/// The lowest status that is an error of the request or of the service, which is the class
/// `-f`/`--fail` reports as the client's own failure rather than serving.
///
/// Read by every client of this reading, so two of them cannot disagree about which statuses
/// that flag reports ([`crate::posix_shell_session`]'s sessions each have one).
pub const FIRST_ERROR_STATUS: u16 = 400;

/// The media type the metadata service serves every value as, which is what a client asked for
/// the media type of the answer reports.
const SERVED_MEDIA_TYPE: &str = "text/plain";

/// The method a read is made with, and the one a session token is asked for with.
const GET_METHOD: &str = "GET";
const PUT_METHOD: &str = "PUT";

/// The lifetimes a token request may state, in seconds: the header's value is "the lifetime of
/// the token, in seconds. The maximum is 21,600 seconds (6 hours)", and the shortest one a
/// token is issued for is one second — so a request stating a lifetime outside that range is a
/// request the service will not answer with a token.
pub const SHORTEST_TOKEN_LIFETIME: i64 = 1;
pub const LONGEST_TOKEN_LIFETIME: i64 = 21_600;

/// What ONE node's metadata service publishes, which is the service holding that node's own
/// fact.
///
/// The implementation answers out of the STORED node and nothing else: no value is echoed from
/// a request, and a path whose value the node has none of is answered by nothing, which the
/// client reports as the metadata service's own `404` rather than as an invented value.
pub trait PublishedInstanceMetadata: Debug + Send + Sync {
    /// The value this node's metadata service publishes at `path`, as the lines it answers
    /// with, and `None` for a path it publishes nothing at.
    fn published(&self, path: &str) -> Option<Vec<String>>;

    /// Whether anything answers at the address at all: "indicates whether the HTTP metadata
    /// endpoint on your instances is enabled or disabled"
    /// (`InstanceMetadataOptionsResponse$HttpEndpoint`). A node whose launch turned it off
    /// answers nothing, which is [`COULD_NOT_CONNECT`].
    fn endpoint_enabled(&self) -> bool {
        true
    }

    /// Whether a read has to present the session token: "if the state is `required`, you must
    /// send a session token with any instance metadata retrieval requests"
    /// (`InstanceMetadataOptionsResponse$HttpTokens`).
    fn token_required(&self) -> bool {
        true
    }
}

/// The metadata CLIENT of one node's session: the program [`METADATA_CLIENT`] names, answering
/// out of what `published` publishes.
///
/// Holds the node's own facts and the token of the session they are read in, and nothing
/// else — no store guard, no engine and no host handle is reachable from a program.
#[derive(Debug)]
pub struct MetadataClient {
    /// What this node's metadata service publishes.
    published: Box<dyn PublishedInstanceMetadata>,
    /// The session token this run of the node's metadata service issues, minted once for the
    /// session so a program that asks for one and then presents it is answered, and a program
    /// presenting anything else is not. `None` when this process could not mint one, in which
    /// case the service issues no token and answers no request that needs one.
    token: Option<String>,
}

/// The metadata client of a node publishing `published`, for a session that runs a program of
/// that node.
#[must_use]
pub fn metadata_client(published: Box<dyn PublishedInstanceMetadata>) -> Box<dyn EnvironmentPrograms>
{
    Box::new(MetadataClient {
        published,
        token: minted_token(),
    })
}

/// One session token: random bytes from the OS CSPRNG, base64 as the metadata service publishes
/// a token. Nothing derives it from the node — a token is a credential of the session, not a
/// fact of the node — and `None` is a token that was not minted at all rather than a
/// predictable one.
fn minted_token() -> Option<String> {
    let mut bytes = [0_u8; TOKEN_BYTES];
    ::aws_lc_rs::rand::fill(&mut bytes).ok()?;
    Some(::aws_smithy_types::base64::encode(bytes))
}

impl EnvironmentPrograms for MetadataClient {
    fn run(
        &self,
        name: &str,
        arguments: &[String],
        files: &mut dyn ProgramFiles,
    ) -> Option<ProgramOutcome> {
        match name {
            METADATA_CLIENT => self.fetch(arguments, files),
            // Every other program is one this node does not have installed.
            _ => None,
        }
    }
}

/// What a node's metadata service ANSWERED one request: the status it answered with, and the
/// lines it serves for one it served.
///
/// Carries NO debug form: the value a read is answered with is the node's own session token or
/// the credentials of the role it runs as, so there is no formatting of this type for one to
/// reach a log through.
struct Answer {
    /// The status, and `None` for a request nothing answered at all — a node whose metadata
    /// endpoint is turned off, which is a connection the client could not make.
    status: Option<u16>,
    /// The value the service serves, which is empty for every status but [`SERVED`]: the body
    /// of such a response is the service's own error page, which this metadata service
    /// publishes none of.
    body: Vec<String>,
}

impl Answer {
    /// The service serving `body`.
    fn served(body: Vec<String>) -> Self {
        Self {
            status: Some(SERVED),
            body,
        }
    }

    /// The service answering `status` and no document.
    fn refused(status: u16) -> Self {
        Self {
            status: Some(status),
            body: Vec::new(),
        }
    }
}

impl MetadataClient {
    /// Perform one invocation of the client: `None` for an invocation naming anything but this
    /// node's metadata service, or written in a form the client does not perform.
    ///
    /// What the client WRITES is the document the service served, in the file `-o` named or on
    /// the program's own output, and after it the format `-w` asked for — which is how a script
    /// reads the STATUS the service answered ([`written_out`]) beside the document. The status
    /// the program exits with is the client's own: a transfer it made is a success however the
    /// service answered it, unless the invocation asked for an HTTP error to be reported as a
    /// failure (`-f`).
    fn fetch(&self, arguments: &[String], files: &mut dyn ProgramFiles) -> Option<ProgramOutcome> {
        let invocation = Invocation::read(arguments)?;
        let path = metadata_path(&invocation.url)?;
        if !self.published.endpoint_enabled() {
            // Nothing is listening at the address on such a node, so no request was answered at
            // all: the client reports a connection it could not make, and a format it was asked
            // to write reports the code of a transfer that never happened.
            return Some(reported(
                &invocation,
                &Answer {
                    status: None,
                    body: Vec::new(),
                },
                COULD_NOT_CONNECT,
                files,
            ));
        }
        let answered = self.answer(&invocation, &path);
        // `curl` reports an HTTP error as a failure only when it was asked to (`-f`/`--fail`),
        // in which case the document is not served at all; otherwise the request is over with a
        // status of success and the service's answer reported as it stands.
        let failing = invocation.fail
            && answered
                .status
                .is_some_and(|status| status >= FIRST_ERROR_STATUS);
        if failing {
            return Some(reported(
                &invocation,
                &Answer {
                    status: answered.status,
                    body: Vec::new(),
                },
                HTTP_RETURNED_ERROR,
                files,
            ));
        }
        Some(reported(&invocation, &answered, 0, files))
    }

    /// What the metadata service answers `invocation` for `path`: the value it publishes there,
    /// or the status it answers a request it will not serve — a path it publishes nothing at, a
    /// method that path does not take, a token request stating a lifetime it issues none for, or
    /// a read without the session token this node requires.
    fn answer(&self, invocation: &Invocation, path: &str) -> Answer {
        if invocation.method == PUT_METHOD {
            // The token path is the one path a PUT addresses; every other path takes reads
            // alone.
            if path != METADATA_TOKEN_PATH {
                return Answer::refused(METHOD_NOT_ALLOWED);
            }
            // A token request states how long the token is to be good for, and one that states
            // none — or a lifetime outside the range the service issues a token for
            // ([`LONGEST_TOKEN_LIFETIME`]) — is a request the service will not answer.
            let stated = invocation
                .header(METADATA_TOKEN_TTL_HEADER)
                .and_then(|stated| stated.trim().parse::<i64>().ok());
            if stated.is_none_or(|lifetime| {
                !(SHORTEST_TOKEN_LIFETIME..=LONGEST_TOKEN_LIFETIME).contains(&lifetime)
            }) {
                return Answer::refused(BAD_REQUEST);
            }
            return match self.token.clone() {
                Some(token) => Answer::served(vec![token]),
                // This process could not mint one, so the service issues no token: the request
                // is one it could not complete rather than one it answered with a token.
                None => Answer::refused(SERVICE_UNAVAILABLE),
            };
        }
        // A read of the token path is the method that path does not take, and so is every
        // method but a read of a path that publishes a value.
        if invocation.method != GET_METHOD || path == METADATA_TOKEN_PATH {
            return Answer::refused(METHOD_NOT_ALLOWED);
        }
        if self.published.token_required() {
            // "If the state is `required`, you must send a session token with any instance
            // metadata retrieval requests": the read presents the token this service ISSUED,
            // and a process that could not mint one has issued none — so there is no token
            // such a read could be presenting and the service cannot serve it, which is what
            // its own token request answers too. Nothing is served by comparing a presented
            // credential against a token that does not exist.
            let Some(issued) = self.token.as_deref() else {
                return Answer::refused(SERVICE_UNAVAILABLE);
            };
            if invocation.header(METADATA_TOKEN_HEADER).as_deref() != Some(issued) {
                return Answer::refused(UNAUTHORIZED);
            }
        }
        match self.published.published(path) {
            Some(body) => Answer::served(body),
            None => Answer::refused(NOT_FOUND),
        }
    }
}

/// What the client ANSWERS for the response `answered`: the document where the invocation writes
/// it, the format it asked the client to write once the transfer was over, and the status it
/// exits with — `status` unless the document could not be written where it was to go.
///
/// The ONE place this client reports a transfer, so what it writes out and where it puts the
/// document cannot disagree about which response they belong to.
fn reported(
    invocation: &Invocation,
    answered: &Answer,
    status: i32,
    files: &mut dyn ProgramFiles,
) -> ProgramOutcome {
    let mut output: Vec<String> = Vec::new();
    let mut status = status;
    let body: String = answered
        .body
        .iter()
        .map(|line| format!("{line}\n"))
        .collect();
    match invocation.output.as_deref() {
        // `-o PATH` writes the answer to the node's own storage instead of its output, so the
        // client's own output carries nothing of it; a path the tree will not take is the
        // client's own write failure — which is the client's status only where the transfer
        // itself left it none, since a connection that was never made is what such a client
        // reports first.
        Some(written) => {
            if !files.write(written, &body) && status == 0 {
                status = WRITE_ERROR;
            }
        }
        None => output.extend(answered.body.iter().cloned()),
    }
    // "-w, --write-out <format>  Make curl display information on stdout after a completed
    // transfer": the variables that format names are what this request came to
    // ([`written_out`]), which is where a script reads the response code the service answered.
    if let Some(format) = &invocation.write_out {
        let mut written = lines_of(&written_out(
            format,
            &TransferOutcome {
                status: answered.status,
                size: body.len(),
                content_type: answered
                    .status
                    .filter(|status| *status == SERVED)
                    .map(|_| SERVED_MEDIA_TYPE.to_string()),
            },
        ))
        .into_iter();
        // AFTER the transfer, which for a client writing both to its own output means on the
        // line the served bytes ENDED on: this metadata service terminates a value with no line
        // break of its own, so a script that asked for the response code beside the value reads
        // the two out of one line, as it does on an instance. A client that wrote the document
        // somewhere else (`-o`) has written nothing to its output yet, so the format starts it.
        if let Some(first) = written.next() {
            match output.last_mut() {
                Some(last) => last.push_str(&first),
                None => output.push(first),
            }
        }
        output.extend(written);
    }
    ProgramOutcome { status, output }
}

/// The lines `written` carries, as a session takes a program's output line by line: a text
/// ending in a line break describes no line after the break, and a text with no break at all is
/// still the one line it wrote.
///
/// The ONE reading of a client's written text this workspace has, beside [`written_out`] whose
/// answer it most often takes, so every guest's client reports what it wrote the same way.
#[must_use]
pub fn lines_of(written: &str) -> Vec<String> {
    let mut lines: Vec<String> = written.split('\n').map(str::to_string).collect();
    if lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines
}

/// The path `url` addresses on a node's metadata service, or `None` when it addresses something
/// else: another host, or a form this client does not read.
///
/// The address is read by the `http` crate's own URI type — the maintained parser this
/// workspace already carries for a request line — rather than by anything written here; a query
/// string is therefore not part of the path, and a trailing separator is trimmed off because
/// the documented read of the identity document is written with one.
#[must_use]
pub fn metadata_path(url: &str) -> Option<String> {
    let parsed = ::http::Uri::try_from(url).ok()?;
    if parsed.host() != Some(metadata_address().as_str()) {
        return None;
    }
    let trimmed = parsed.path().trim_end_matches('/');
    Some(if trimmed.is_empty() {
        "/".to_string()
    } else {
        trimmed.to_string()
    })
}

/// One invocation of a node's metadata client, as its arguments state it.
///
/// The ONE reading of that client's command line this workspace has: a node's own metadata
/// read is performed through it, and so is every other request one of this emulator's guests
/// makes with the same client — a container's own health probe
/// (`…ecs…::state::container_http_client`) and an instance guest's request to a server of its
/// own machine (`…ec2…::state::guest_http_client`) — so one command line is read one way
/// whatever answers it.
#[derive(Debug, Default)]
pub struct Invocation {
    /// The method the request is made with, `GET` where the invocation names none: the one
    /// `-X` named, the one the flag asking for the headers alone names, or the one a BODY the
    /// invocation carries asks for.
    pub method: String,
    /// The address it is made to.
    pub url: String,
    /// The headers it carries, by lowercased name.
    pub headers: Vec<(String, String)>,
    /// The path the answer is written to instead of the program's output, for an invocation
    /// that asked for one.
    pub output: Option<String>,
    /// Whether the invocation asked the client to REPORT an HTTP error as its own failure
    /// (`-f`/`--fail`), which is the only thing that makes one a non-zero exit status.
    pub fail: bool,
    /// Whether it asked the client to say nothing about itself (`-s`/`--silent`), which is
    /// what keeps a diagnostic of the client's own out of a program's error stream.
    pub silent: bool,
    /// Whether it asked for the answer to be saved under the address's own last segment
    /// (`-O`/`--remote-name`) rather than written to the program's output.
    pub remote_name: bool,
    /// The format the client writes once the transfer is done (`-w`/`--write-out`), where the
    /// invocation named one.
    pub write_out: Option<String>,
}

/// The options that carry a VALUE and are read: the method, a header, where the answer is
/// written, and the format the client writes after the transfer.
const VALUED_OPTIONS: &[&str] = &[
    "-X",
    "--request",
    "-H",
    "--header",
    "-o",
    "--output",
    "-w",
    "--write-out",
];

/// The options that carry a BODY, which is what makes the request a POST: "-d, --data … This
/// will cause curl to pass the data to the server using the content-type
/// application/x-www-form-urlencoded". The DATA itself is not kept: what every caller of this
/// reading answers a request out of is its method and its address.
const BODY_OPTIONS: &[&str] = &[
    "-d",
    "--data",
    "--data-raw",
    "--data-ascii",
    "--data-binary",
    "--data-urlencode",
    "-F",
    "--form",
];

/// The options that name a file to UPLOAD, which for HTTP is a PUT: "-T, --upload-file … This
/// transfers the specified local file to the remote URL".
const UPLOAD_OPTIONS: &[&str] = &["-T", "--upload-file"];

/// The method a request carrying a body asks for, and the one an upload asks for.
const BODY_METHOD: &str = "POST";
const UPLOAD_METHOD: &str = "PUT";

/// The method the flag asking for the headers alone names: "-I, --head — fetch the headers
/// only".
const HEAD_METHOD: &str = "HEAD";

/// The options that carry a value this client has nothing to do with — how long it would wait,
/// how often it would try again, what it would call itself — each of which is read and ignored,
/// together with its value.
const IGNORED_VALUED_OPTIONS: &[&str] = &[
    "-m",
    "--max-time",
    "--connect-timeout",
    "--retry",
    "--retry-delay",
    "--retry-max-time",
    "-A",
    "--user-agent",
    "--max-filesize",
];

/// The flags that carry no value and make the client REPORT an HTTP error as a failure of its
/// own, rather than writing the response and exiting with success.
const FAIL_FLAGS: &[&str] = &["-f", "--fail", "--fail-with-body"];

/// The flags that ask the client to say nothing about itself.
const SILENT_FLAGS: &[&str] = &["-s", "--silent"];

/// The flags that ask for everything about the document BUT its body, which is the METHOD the
/// request is made with.
const HEAD_FLAGS: &[&str] = &["-I", "--head"];

/// The flags that ask for the answer to be saved under the address's own last segment.
const REMOTE_NAME_FLAGS: &[&str] = &["-O", "--remote-name"];

/// The flags that carry no value and change nothing about what is answered here: how much the
/// client would say about itself, whether it would follow a redirection, whether it would check
/// a certificate, which address family it would resolve the host in, and what it would show
/// while the transfer runs.
const IGNORED_FLAGS: &[&str] = &[
    "-S",
    "--show-error",
    "-L",
    "--location",
    "-k",
    "--insecure",
    "-g",
    "--globoff",
    "-q",
    "-v",
    "--verbose",
    "-4",
    "--ipv4",
    "-6",
    "--ipv6",
    "--no-progress-meter",
    "-#",
    "--progress-bar",
];

/// Whether `flag` is a valueless flag this client reads: one it acts on, or one it ignores.
fn is_flag(flag: &str) -> bool {
    [
        FAIL_FLAGS,
        SILENT_FLAGS,
        HEAD_FLAGS,
        REMOTE_NAME_FLAGS,
        IGNORED_FLAGS,
    ]
    .iter()
    .any(|flags| flags.contains(&flag))
}

/// Apply the valueless flag `flag` to `invocation`, which is what one it ACTS on states; one
/// it ignores states nothing.
fn applied_flag(invocation: &mut Invocation, flag: &str) {
    if FAIL_FLAGS.contains(&flag) {
        invocation.fail = true;
    }
    if SILENT_FLAGS.contains(&flag) {
        invocation.silent = true;
    }
    if REMOTE_NAME_FLAGS.contains(&flag) {
        invocation.remote_name = true;
    }
    if HEAD_FLAGS.contains(&flag) {
        // The flag asking for the headers alone IS the method the request is made with; an
        // invocation that named one itself (`-X`) keeps it ([`Invocation::read`]).
        invocation.method = HEAD_METHOD.to_string();
    }
}

impl Invocation {
    /// `arguments` as one invocation, or `None` for a form this client does not perform: an
    /// option it does not read, or more than one address.
    ///
    /// An option's value is read in both spellings the client takes it in: as the next word
    /// (`-H NAME: v`) and joined to a long option (`--header=NAME: v`).
    ///
    /// Fails CLOSED, like every other command a node's session cannot perform: a request
    /// written in a form this does not read runs nothing rather than being answered as though
    /// it had been read.
    #[must_use]
    pub fn read(arguments: &[String]) -> Option<Self> {
        let mut invocation = Self {
            method: String::new(),
            ..Self::default()
        };
        // The method a BODY the invocation carries asks for, where it carries one — kept apart
        // from the method until the end, because a method the invocation NAMED is the one the
        // request is made with.
        let mut carried: Option<&str> = None;
        let mut arguments = arguments.iter();
        while let Some(argument) = arguments.next() {
            if argument == "-" || !argument.starts_with('-') {
                if !invocation.url.is_empty() {
                    return None;
                }
                invocation.url = argument.clone();
                continue;
            }
            if is_flag(argument) {
                applied_flag(&mut invocation, argument);
                continue;
            }
            // A long option's value joined to it by `=`, which is the other spelling every one
            // of these options is written in.
            let joined = argument
                .starts_with("--")
                .then(|| argument.split_once('='))
                .flatten();
            let (option, value) = match joined {
                Some((option, value)) => (option.to_string(), Some(value.to_string())),
                None => (argument.clone(), None),
            };
            if IGNORED_VALUED_OPTIONS.contains(&option.as_str()) {
                if value.is_none() {
                    arguments.next()?;
                }
                continue;
            }
            if BODY_OPTIONS.contains(&option.as_str())
                || UPLOAD_OPTIONS.contains(&option.as_str())
            {
                // The body itself is not kept; what it decides is the method.
                if value.is_none() {
                    arguments.next()?;
                }
                carried = Some(if UPLOAD_OPTIONS.contains(&option.as_str()) {
                    UPLOAD_METHOD
                } else {
                    BODY_METHOD
                });
                continue;
            }
            if VALUED_OPTIONS.contains(&option.as_str()) {
                let value = match value {
                    Some(value) => value,
                    None => arguments.next()?.clone(),
                };
                match option.as_str() {
                    "-X" | "--request" => invocation.method = value.to_ascii_uppercase(),
                    "-H" | "--header" => invocation.headers.push(header(&value)?),
                    "-w" | "--write-out" => invocation.write_out = Some(value),
                    _ => invocation.output = Some(value),
                }
                continue;
            }
            // Several valueless flags written as one word, as `-fsS` is.
            if !argument.starts_with("--")
                && argument.len() > 2
                && argument
                    .chars()
                    .skip(1)
                    .all(|flag| is_flag(&format!("-{flag}")))
            {
                for flag in argument.chars().skip(1) {
                    applied_flag(&mut invocation, &format!("-{flag}"));
                }
                continue;
            }
            return None;
        }
        if invocation.url.is_empty() {
            return None;
        }
        if invocation.method.is_empty() {
            // A request carrying a body asks for its own method; one carrying none is the
            // method the client makes a request with by default.
            invocation.method = carried.unwrap_or("GET").to_string();
        }
        Some(invocation)
    }

    /// The value this invocation carries for the header `name` names, and `None` when it
    /// carries no such header.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<String> {
        self.headers
            .iter()
            .find(|(carried, _)| carried == name)
            .map(|(_, value)| value.clone())
    }
}

/// What ONE request this client made came to, as the variables a write-out format name it.
///
/// The counterpart of [`Invocation`] on the answer's side: one reading of the command line, one
/// reading of what the format it asked for then says about the transfer, whichever of this
/// emulator's guests performed it.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct TransferOutcome {
    /// The status the server answered, and `None` for a request that was never answered at all
    /// — a connection nothing accepted, or packets nothing carried.
    pub status: Option<u16>,
    /// How many bytes of document came back.
    pub size: usize,
    /// The media type the server served them as, where it named one.
    pub content_type: Option<String>,
}

/// The variables a write-out format carries that this client answers, each as the name the
/// format names it by.
///
/// The ONE a script reads to learn the status is the response code, which curl publishes under
/// two names for the same value ("`http_code`  The numerical response code … `response_code`
/// The numerical response code"); beside it, how many bytes came back and the media type they
/// came as.
const WRITE_OUT_STATUS: &[&str] = &["http_code", "response_code"];
const WRITE_OUT_SIZE: &str = "size_download";
const WRITE_OUT_CONTENT_TYPE: &str = "content_type";

/// How many digits the response code is written in: "`http_code`  The numerical response code
/// … in a 3-digit form", which is also what makes the value a request that was NEVER answered
/// reports (`000`) tell itself from any status a server could answer.
const WRITE_OUT_STATUS_DIGITS: usize = 3;

/// The format `format` asked for, with the variables it names replaced by what `outcome` came
/// to and the escapes it carries read as the characters they name.
///
/// A variable this client answers nothing for is left out, which is what the client itself
/// writes for one it has no value for.
#[must_use]
pub fn written_out(format: &str, outcome: &TransferOutcome) -> String {
    let mut written = String::new();
    let mut rest = format;
    while let Some(at) = rest.find("%{") {
        written.push_str(&rest[..at]);
        let after = &rest[at + 2..];
        let Some(end) = after.find('}') else {
            written.push_str(&rest[at..]);
            rest = "";
            break;
        };
        let named = &after[..end];
        if WRITE_OUT_STATUS.contains(&named) {
            // Written into the buffer rather than through a String of its own, as every other
            // variable of this format is.
            let _ = ::std::fmt::Write::write_fmt(
                &mut written,
                format_args!(
                    "{:0width$}",
                    outcome.status.unwrap_or_default(),
                    width = WRITE_OUT_STATUS_DIGITS
                ),
            );
        } else if named == WRITE_OUT_SIZE {
            written.push_str(&outcome.size.to_string());
        } else if named == WRITE_OUT_CONTENT_TYPE {
            written.push_str(outcome.content_type.as_deref().unwrap_or_default());
        }
        rest = &after[end + 1..];
    }
    written.push_str(rest);
    // The format is read for its escapes, which is what lets `-w '%{http_code}\n'` end its own
    // line.
    written.replace("\\n", "\n").replace("\\t", "\t")
}

/// One `Name: value` header as the pair it states, or `None` for a word that is not one.
///
/// The field line is split at its colon, as HTTP defines one, and both halves are then read by
/// the `http` crate's own header types, so a name or a value that is not a header's is refused
/// by that maintained parser rather than by anything written here. The name is answered
/// lowercased, which is how that type holds one.
fn header(written: &str) -> Option<(String, String)> {
    let (name, value) = written.split_once(':')?;
    let name = ::http::HeaderName::try_from(name.trim()).ok()?;
    let value = ::http::HeaderValue::try_from(value.trim()).ok()?;
    Some((name.as_str().to_string(), value.to_str().ok()?.to_string()))
}
