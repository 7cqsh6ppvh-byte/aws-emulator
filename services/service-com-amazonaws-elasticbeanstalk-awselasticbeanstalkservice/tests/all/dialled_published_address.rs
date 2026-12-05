// SPDX-License-Identifier: CC0-1.0

//! What a client reaches when it dials an environment's PUBLISHED address, exactly
//! as the API handed it over.
//!
//! The rule under test: every value this service publishes for a client to reach
//! an environment — `EnvironmentDescription$CNAME` ("the URL to the CNAME for this
//! environment") and the `EndpointURL` beside it — is a HOST a client states and
//! is then answered at: a client that knows nothing but that value opens a
//! connection to the socket this emulator serves the environment plane on (what a
//! resolver pointed at this emulator answers the published host with), states that
//! published host, asks for a path, and is answered by the application of the
//! environment the host names NOW — the instance that application runs on carrying
//! everything the deployment applied to it from the bundle's
//! `.ebextensions/*.config`. `SwapEnvironmentCNAMEs` exchanges the CNAMEs and with
//! them which application answers at each of them, while each environment's own
//! `EndpointURL` goes on reaching its own.
//!
//! Every assertion here is made over a REAL connection stating the host the API
//! published, with no credential of any kind, so a published host no environment
//! answers at fails this suite — which is what publishing one is for. The table
//! spans what the rule generalises over: which member published the host (the
//! name, the environment's own address), which environment published it, whether
//! it is dialled before or after a swap has moved the names, and whether the path
//! the application is asked to read is one its OWN bundle's configuration wrote (so
//! the answer says which instance answered) or one nothing wrote at all.
//!
//! The bundle, its probe server, the upload and the launch are
//! `running_application_process.rs`'s, which owns one copy of each in this same
//! test binary; the form of the published values themselves is
//! `published_environment_name.rs`'s subject, and what a deployment applies to an
//! instance is `bundle_provisioned_instance.rs`'s.

use std::time::{Duration, Instant};

use crate::lifecycle::{assert_published_host, Emulator, POLL_INTERVAL};
use crate::running_application_process::{launched, published};

/// The two environments the suite launches, each deploying a bundle of its own.
const BLUE: &str = "dialled-blue";
/// See [`BLUE`].
const GREEN: &str = "dialled-green";

/// The directory each bundle's configuration writes into on its instance.
const DIRECTORY: &str = "/tmp/eb-dialled";

/// The path the blue bundle's `files:` section writes, and the content it declares
/// for it — so an answer naming this content came from BLUE's instance.
const BLUE_FILE: &str = "/tmp/eb-dialled/blue.txt";
/// See [`BLUE_FILE`].
const BLUE_CONTENT: &str = "carried by the blue configuration";
/// The path the blue bundle's `container_commands:` section writes, and what it
/// writes there.
const BLUE_COMMANDED: &str = "/tmp/eb-dialled/blue-ran.txt";
/// See [`BLUE_COMMANDED`].
const BLUE_COMMANDED_CONTENT: &str = "blue-ran";

/// The same for the green bundle, so the two instances are told apart by what
/// their own deployments left on them.
const GREEN_FILE: &str = "/tmp/eb-dialled/green.txt";
/// See [`GREEN_FILE`].
const GREEN_CONTENT: &str = "carried by the green configuration";
/// See [`GREEN_FILE`].
const GREEN_COMMANDED: &str = "/tmp/eb-dialled/green-ran.txt";
/// See [`GREEN_FILE`].
const GREEN_COMMANDED_CONTENT: &str = "green-ran";

/// A path no configuration of either bundle mentions, which therefore exists on
/// neither instance.
const UNWRITTEN: &str = "/tmp/eb-dialled/never-written.txt";

/// What the probe answers for a path the instance it runs on does not hold.
const NO_SUCH_FILE: &str = "no such file";

/// The statuses this emulator renders ITSELF for an address whose environment has
/// no application answering yet — a request it had no run slot for — rather than
/// answers of the application's.
const NOT_THE_APPLICATIONS: &[u16] = &[502, 504];

/// How long a dial is given to be answered by the application, and how often it is
/// tried again. GENEROUS: it bounds nothing this suite asserts, it only stops a
/// published address that never answers from hanging the target, and the wait is
/// for the CONDITION (an answer of the application's) rather than for a duration.
const ANSWER_DEADLINE: Duration = Duration::from_secs(180);

/// WHICH published member a row dials.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Member {
    /// `CNAME`, the address a swap MOVES between two environments.
    Cname,
    /// `EndpointURL`, the environment's own address, which no swap moves.
    Endpoint,
}

/// One read a client makes at a published address, and what must answer it.
struct ReadRow {
    case: &'static str,
    /// The member whose published value is dialled …
    member: Member,
    /// … of this environment.
    of: &'static str,
    /// The path on the instance the application is asked to read.
    path: &'static str,
    /// The body that answer must carry: the content the answering instance's own
    /// deployment wrote there, or the probe's own report for a path that instance
    /// does not hold.
    body: &'static str,
    /// The status that answer must carry — the probe's 404 for a path nothing
    /// wrote on the instance that answered.
    status: u16,
}

/// Before the swap: each published address reaches the environment that published
/// it, and that environment's instance holds what its OWN bundle's configuration
/// applied and nothing of the other's.
const BEFORE_ROWS: &[ReadRow] = &[
    ReadRow {
        case: "the blue CNAME reads what blue's files: section wrote",
        member: Member::Cname,
        of: BLUE,
        path: BLUE_FILE,
        body: BLUE_CONTENT,
        status: 200,
    },
    ReadRow {
        case: "the blue CNAME reads what blue's container_commands: section ran",
        member: Member::Cname,
        of: BLUE,
        path: BLUE_COMMANDED,
        body: BLUE_COMMANDED_CONTENT,
        status: 200,
    },
    ReadRow {
        case: "the blue CNAME does not reach green's instance",
        member: Member::Cname,
        of: BLUE,
        path: GREEN_FILE,
        body: NO_SUCH_FILE,
        status: 404,
    },
    ReadRow {
        case: "the green CNAME reads what green's own configuration wrote",
        member: Member::Cname,
        of: GREEN,
        path: GREEN_FILE,
        body: GREEN_CONTENT,
        status: 200,
    },
    ReadRow {
        case: "the green CNAME reads what green's container command ran",
        member: Member::Cname,
        of: GREEN,
        path: GREEN_COMMANDED,
        body: GREEN_COMMANDED_CONTENT,
        status: 200,
    },
    ReadRow {
        case: "blue's own address reaches blue's instance",
        member: Member::Endpoint,
        of: BLUE,
        path: BLUE_FILE,
        body: BLUE_CONTENT,
        status: 200,
    },
    ReadRow {
        case: "green's own address reaches green's instance",
        member: Member::Endpoint,
        of: GREEN,
        path: GREEN_FILE,
        body: GREEN_CONTENT,
        status: 200,
    },
    ReadRow {
        case: "a path no configuration of either bundle mentions",
        member: Member::Cname,
        of: BLUE,
        path: UNWRITTEN,
        body: NO_SUCH_FILE,
        status: 404,
    },
];

/// After the swap: the CNAMES have traded places, so the address that was blue's
/// is answered by GREEN's application and the other way round — while each
/// environment's own address still reaches its own.
const AFTER_ROWS: &[ReadRow] = &[
    ReadRow {
        case: "the address that was blue's now reaches green's instance",
        member: Member::Cname,
        of: BLUE,
        path: GREEN_FILE,
        body: GREEN_CONTENT,
        status: 200,
    },
    ReadRow {
        case: "and no longer reaches blue's",
        member: Member::Cname,
        of: BLUE,
        path: BLUE_FILE,
        body: NO_SUCH_FILE,
        status: 404,
    },
    ReadRow {
        case: "the address that was green's now reaches blue's instance",
        member: Member::Cname,
        of: GREEN,
        path: BLUE_FILE,
        body: BLUE_CONTENT,
        status: 200,
    },
    ReadRow {
        case: "and reads what blue's container command ran",
        member: Member::Cname,
        of: GREEN,
        path: BLUE_COMMANDED,
        body: BLUE_COMMANDED_CONTENT,
        status: 200,
    },
    ReadRow {
        case: "blue's own address still reaches blue's instance",
        member: Member::Endpoint,
        of: BLUE,
        path: BLUE_FILE,
        body: BLUE_CONTENT,
        status: 200,
    },
    ReadRow {
        case: "green's own address still reaches green's instance",
        member: Member::Endpoint,
        of: GREEN,
        path: GREEN_FILE,
        body: GREEN_CONTENT,
        status: 200,
    },
];

/// The configuration file one bundle carries: one `files:` entry writing `content`
/// at `file`, and one `container_commands:` entry whose shell command writes
/// `commanded_content` at `commanded`.
///
/// Both sections are what Elastic Beanstalk's own configuration-file reference
/// documents a deployment does with them — the file is written at the declared
/// path with the declared content, and the command really runs on the instance —
/// so what either leaves is readable on the instance the application then runs on.
fn configuration(
    file: &str,
    content: &str,
    commanded: &str,
    commanded_content: &str,
) -> Vec<u8> {
    format!(
        "files:\n  \"{file}\":\n    mode: \"000644\"\n    content: {content}\n\
         container_commands:\n  01_record:\n    command: printf %s {commanded_content} > \
         {commanded}\n    cwd: {DIRECTORY}\n"
    )
    .into_bytes()
}

/// The published value of `member` for the environment `environment_name`, read
/// back through `DescribeEnvironments` — the only thing the dials below know.
async fn published_address(
    emulator: &Emulator,
    case: &str,
    environment_name: &str,
    member: Member,
) -> String {
    let described = emulator
        .call(
            "DescribeEnvironments",
            &[("EnvironmentNames.member.1", environment_name)],
        )
        .await;
    assert_eq!(
        described.status, 200,
        "case {case:?}: expected 200 from DescribeEnvironments, got {} and body {}",
        described.status, described.body
    );
    let member = match member {
        Member::Cname => "CNAME",
        Member::Endpoint => "EndpointURL",
    };
    described
        .expect(&format!("Environments/member/{member}"), case)
        .to_string()
}

/// One answer a client gets by stating the published host `host` and asking for
/// `request_path`: the status it carries and its body.
///
/// The connection goes to the socket this emulator serves the environment plane on
/// — `port`, what a resolver pointed here answers the published host with — and
/// the request states that host and asks for that path; nothing else about this
/// emulator is known to the client, which is what makes the published value a host
/// it can be reached at. Tried again until the APPLICATION has answered (a request
/// this emulator had no run slot for is its own answer, not the application's) or
/// [`ANSWER_DEADLINE`] has passed.
async fn dialled_read(case: &str, port: u16, host: &str, request_path: &str) -> (u16, String) {
    assert_published_host(case, "host", host);
    let deadline = Instant::now() + ANSWER_DEADLINE;
    loop {
        let answered = one_request(case, port, host, request_path).await;
        let status = status_of(case, &answered, host);
        if !NOT_THE_APPLICATIONS.contains(&status) || Instant::now() >= deadline {
            assert!(
                !NOT_THE_APPLICATIONS.contains(&status),
                "case {case:?}: expected {host}{request_path} to be answered by the deployed \
                 application, got {answered:?}"
            );
            return (status, body_of(&answered));
        }
        tokio::time::sleep(POLL_INTERVAL).await;
    }
}

/// One request written on a fresh connection to `port`, stating `authority` and
/// asking for `target`, and the whole answer it was given.
async fn one_request(case: &str, port: u16, authority: &str, target: &str) -> String {
    let request = format!(
        "GET {target} HTTP/1.1\r\nHost: {authority}\r\nAccept: */*\r\nConnection: close\r\n\r\n"
    );
    let mut connection = tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
        .await
        .unwrap_or_else(|error| {
            panic!("case {case:?}: expected {authority} to be dialable, got {error}")
        });
    tokio::io::AsyncWriteExt::write_all(&mut connection, request.as_bytes())
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: the request must be sent, got {error}"));
    let mut answered = Vec::new();
    tokio::io::AsyncReadExt::read_to_end(&mut connection, &mut answered)
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: the answer must be read, got {error}"));
    String::from_utf8_lossy(&answered).into_owned()
}

/// The status of one raw HTTP/1.1 answer.
fn status_of(case: &str, answered: &str, address: &str) -> u16 {
    answered
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected a status line from {address}, got {answered:?}")
        })
}

/// Its body: everything behind the empty line that ends the headers.
fn body_of(answered: &str) -> String {
    answered
        .split_once("\r\n\r\n")
        .map_or_else(String::new, |(_headers, body)| body.to_string())
}

/// Hold one table to the rule, at the hosts `addresses` names per environment
/// and member, dialled on the plane's socket at `port`.
async fn assert_rows(
    rows: &[ReadRow],
    addresses: &[((&str, Member), String)],
    port: u16,
    phase: &str,
) {
    for row in rows {
        let case = format!("{phase}: {}", row.case);
        let address = addresses
            .iter()
            .find(|((environment, member), _)| *environment == row.of && *member == row.member)
            .map(|(_, address)| address.clone())
            .unwrap_or_else(|| panic!("case {case:?}: no published host for {}", row.of));
        let (status, body) =
            dialled_read(&case, port, &address, &format!("/file?{}", row.path)).await;
        assert_eq!(
            status, row.status,
            "case {case:?}: expected {} reading {} at {address}, got {status} and body {body:?}",
            row.status, row.path
        );
        assert_eq!(
            body, row.body,
            "case {case:?}: expected {:?} reading {} at {address}, got {body:?}",
            row.body, row.path
        );
    }
}

/// RULE: a host this service publishes is reached exactly as published — stated as
/// the request's `Host` on the socket this emulator serves the plane on — and what
/// answers there is the application of the environment that host names now, on an
/// instance carrying what that deployment's own `.ebextensions` wrote and ran; a
/// `SwapEnvironmentCNAMEs` moves the names, so each name is then answered by the
/// other environment's application, while each environment's own `EndpointURL`
/// still reaches its own.
#[tokio::test]
async fn a_published_address_is_answered_by_the_environment_it_names_now() {
    let case = "a dialled published address";
    let emulator = Emulator::with_object_storage();
    published(
        &emulator,
        case,
        "v-blue",
        &[(
            ".ebextensions/sim.config",
            &configuration(BLUE_FILE, BLUE_CONTENT, BLUE_COMMANDED, BLUE_COMMANDED_CONTENT),
        )],
    )
    .await;
    published(
        &emulator,
        case,
        "v-green",
        &[(
            ".ebextensions/sim.config",
            &configuration(
                GREEN_FILE,
                GREEN_CONTENT,
                GREEN_COMMANDED,
                GREEN_COMMANDED_CONTENT,
            ),
        )],
    )
    .await;
    launched(&emulator, case, BLUE, "v-blue", &[]).await;
    launched(&emulator, case, GREEN, "v-green", &[]).await;

    // The only thing the dials know: the four values the API published.
    let mut addresses: Vec<((&str, Member), String)> = Vec::new();
    for environment in [BLUE, GREEN] {
        for member in [Member::Cname, Member::Endpoint] {
            let address = published_address(&emulator, case, environment, member).await;
            addresses.push(((environment, member), address));
        }
    }
    let published_values: Vec<&String> = addresses.iter().map(|(_, address)| address).collect();
    for (at, address) in published_values.iter().enumerate() {
        assert!(
            published_values
                .iter()
                .enumerate()
                .all(|(other, beside)| other == at || beside != address),
            "case {case:?}: every published host names one thing, got {published_values:?}"
        );
    }
    // The socket a resolver pointed at this emulator answers every one of those
    // hosts with, which is the only thing beside the published value the dials use.
    let authority = emulator.plane_authority();
    let port: u16 = authority
        .rsplit_once(':')
        .and_then(|(_host, port)| port.parse().ok())
        .unwrap_or_else(|| {
            panic!("case {case:?}: expected the plane to answer on a port, got {authority:?}")
        });

    assert_rows(BEFORE_ROWS, &addresses, port, "before the swap").await;

    let swapped = emulator
        .call(
            "SwapEnvironmentCNAMEs",
            &[
                ("SourceEnvironmentName", BLUE),
                ("DestinationEnvironmentName", GREEN),
            ],
        )
        .await;
    assert_eq!(
        swapped.status, 200,
        "case {case:?}: expected 200 from SwapEnvironmentCNAMEs, got {} and body {}",
        swapped.status, swapped.body
    );

    // The control plane reports the names exactly exchanged …
    for (environment, other) in [(BLUE, GREEN), (GREEN, BLUE)] {
        let now_held = published_address(&emulator, case, environment, Member::Cname).await;
        let was_the_others = addresses
            .iter()
            .find(|((named, member), _)| *named == other && *member == Member::Cname)
            .map(|(_, address)| address.clone())
            .unwrap_or_default();
        assert_eq!(
            now_held, was_the_others,
            "case {case:?}: the swap must give {environment} the address {other} held"
        );
        // … and neither environment's own address moved with them.
        let own = published_address(&emulator, case, environment, Member::Endpoint).await;
        let before = addresses
            .iter()
            .find(|((named, member), _)| *named == environment && *member == Member::Endpoint)
            .map(|(_, address)| address.clone())
            .unwrap_or_default();
        assert_eq!(
            own, before,
            "case {case:?}: the swap must leave {environment}'s own address where it was"
        );
    }

    // … and the bytes follow: the hosts are the SAME strings as before, so
    // what changed is only which application answers at each of them.
    assert_rows(AFTER_ROWS, &addresses, port, "after the swap").await;
}
