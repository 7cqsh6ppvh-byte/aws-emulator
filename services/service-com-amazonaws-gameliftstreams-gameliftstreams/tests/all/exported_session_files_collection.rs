// SPDX-License-Identifier: CC0-1.0

//! What an exported stream-session archive HOLDS — the files the application produced — and
//! what an export of a session that is not in progress is refused with.
//!
//! The two rules under test, from this service's Smithy model
//! (`smithy_query(query="operation", operation="ExportStreamSessionFiles")`) and the
//! operation's documentation:
//!
//! * "Export the files that your application modifies or generates in a stream session ...
//!   Amazon GameLift Streams produces a compressed folder that contains all of the files and
//!   directories that were modified or created by the application during the stream session
//!   ... Amazon GameLift Streams collects the following generated and modified files. Find
//!   them in the corresponding folders in the .zip archive. application/: The folder where
//!   your application or game is stored. profile/: The user profile folder. temp/: The
//!   system temp folder." So the archive carries those folders and, in them, the files the
//!   application itself wrote or changed — which is why every row below creates its
//!   application from a program and asserts the files THAT program produces, including the
//!   bytes it put in them. A file of the application's content the program left alone is not
//!   an entry, and a program that wrote nothing leaves an archive of folders alone.
//! * "You can only call this action on a stream session that is in progress, specifically in
//!   one of the following statuses ACTIVE, CONNECTED, PENDING_CLIENT_RECONNECTION, and
//!   RECONNECTING": a session in any other status is refused 400 `ValidationException` with
//!   a message that STATES the status the session holds — so a caller can tell a stream that
//!   has not activated yet from one that has stopped for good — and a session that has
//!   stopped carries the further sentence that says waiting for it is not the remediation.
//!
//! The tables span those classes — what the program writes and where (its own folder, a
//! directory it makes, the user profile folder, the system temp folder, a file of the content
//! it was given, nothing at all), and which status the session left the in-progress set for —
//! rather than one recorded call. Every request goes through the same front door a client
//! uses, against a router that mounts this service beside this emulator's own Amazon S3 on
//! ONE engine, so the archive's entries and their bytes are read back out of the object store
//! itself. Nothing here waits a fixed time: every wait polls for the CONDITION it needs.
//!
//! The transient statuses (`ACTIVATING`, `TERMINATING`) are deliberately not rows: the clock
//! owes each of them a move within one transition, so a row for one would assert how fast
//! the host runs rather than what the service does.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use super::application_read_projection::{
    application_in_ready_status, emulator_with_object_store, poll_until, s3,
    stream_group_fully_active,
};
use super::stream_workflow::{call, call_with_headers, text, REGION};

/// The bucket this suite stages every application's content in, and delivers every export
/// into.
const BUCKET: &str = "gameliftstreams-collected-files";

/// A `SignalRequest` carrying a WebRTC offer the placement accepts, so the session it starts
/// reaches `ACTIVE`.
const OFFER: &str = "{\"type\":\"offer\",\"sdp\":\"v=0\"}";

/// A `SignalRequest` carrying no offer at all, so the placement of the session it starts
/// fails and the session settles in `ERROR`.
const NOT_AN_OFFER: &str = "no-offer";

/// The folders the service collects files into: "application/: The folder where your
/// application or game is stored. profile/: The user profile folder. temp/: The system temp
/// folder."
const COLLECTED_FOLDERS: [&str; 3] = ["application/", "profile/", "temp/"];

/// The file name every row's application is launched by (`ExecutablePath`).
const EXECUTABLE: &str = "launch.sh";

/// One file staged into an application's content location, as `(the path under that
/// location, the file's bytes)`.
type StagedFile = (&'static str, &'static str);

/// This service beside this emulator's own Amazon S3, with [`BUCKET`] created in it.
async fn emulator_with_bucket() -> MultiServiceRouter {
    let router = emulator_with_object_store();
    let created = s3(&router)
        .create_bucket()
        .bucket(BUCKET)
        .create_bucket_configuration(
            ::aws_sdk_s3::types::CreateBucketConfiguration::builder()
                .location_constraint(::aws_sdk_s3::types::BucketLocationConstraint::from(REGION))
                .build(),
        )
        .send()
        .await;
    assert!(
        created.is_ok(),
        "Amazon S3 must create the bucket {BUCKET}, got {created:?}"
    );
    router
}

/// Put one object per entry of `files` under `prefix`, through Amazon S3's own API.
async fn stage(router: &MultiServiceRouter, case: &str, prefix: &str, files: &[StagedFile]) {
    for (path, contents) in files {
        let key = format!("{prefix}{path}");
        let stored = s3(router)
            .put_object()
            .bucket(BUCKET)
            .key(&key)
            .body(::aws_sdk_s3::primitives::ByteStream::from(
                contents.as_bytes().to_vec(),
            ))
            .send()
            .await;
        assert!(
            stored.is_ok(),
            "case {case:?}: Amazon S3 must store {key} in {BUCKET}, got {stored:?}"
        );
    }
}

/// Create an application from `s3://BUCKET/<prefix>`, launched by [`EXECUTABLE`], and wait
/// until it is `READY`.
async fn ready_application(router: &MultiServiceRouter, case: &str, prefix: &str) -> String {
    let (status, created) = call(
        router,
        "POST",
        "/applications",
        Some(json!({
            "Description": case,
            "RuntimeEnvironment": {"Type": "PROTON", "Version": "20250516"},
            "ExecutablePath": EXECUTABLE,
            "ApplicationSourceUri": format!("s3://{BUCKET}/{prefix}"),
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected CreateApplication 201, got {status} {created}"
    );
    let application = text(&created, "/Id", case);
    application_in_ready_status(router, &application, case).await;
    application
}

/// Create a stream group holding `capacity` streams of `application` in this Region and wait
/// until it and its location are `ACTIVE`.
async fn active_group(
    router: &MultiServiceRouter,
    case: &str,
    application: &str,
    capacity: i64,
) -> String {
    let (status, created) = call(
        router,
        "POST",
        "/streamgroups",
        Some(json!({
            "Description": case,
            "StreamClass": "gen5n_ultra",
            "DefaultApplicationIdentifier": application,
            "LocationConfigurations": [
                {"LocationName": REGION, "AlwaysOnCapacity": capacity}
            ],
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected CreateStreamGroup 201, got {status} {created}"
    );
    let group = text(&created, "/Id", case);
    stream_group_fully_active(router, &group, case).await;
    group
}

/// Start one stream session in `group` with `signal_request` and wait until the clock has
/// settled it in `expected_status`. Answers the session's id and ARN.
async fn session_in_status(
    router: &MultiServiceRouter,
    case: &str,
    group: &str,
    application: &str,
    signal_request: &str,
    expected_status: &str,
) -> (String, String) {
    let (status, session) = call(
        router,
        "POST",
        &format!("/streamgroups/{group}/streamsessions"),
        Some(json!({
            "Protocol": "WebRTC",
            "SignalRequest": signal_request,
            "ApplicationIdentifier": application,
        })),
    )
    .await;
    assert_eq!(
        status, 201,
        "case {case:?}: expected StartStreamSession 201, got {status} {session}"
    );
    let arn = text(&session, "/Arn", case);
    let id = arn
        .rsplit('/')
        .next()
        .expect("a stream session ARN ends in the session id")
        .to_string();
    poll_until(
        router,
        &format!("/streamgroups/{group}/streamsessions/{id}"),
        case,
        |body| body["Status"] == json!(expected_status),
    )
    .await;
    (id, arn)
}

/// Terminate `session` and wait until the clock has made it `TERMINATED`.
async fn terminate(router: &MultiServiceRouter, case: &str, group: &str, session: &str) {
    let (status, body) = call(
        router,
        "DELETE",
        &format!("/streamgroups/{group}/streamsessions/{session}"),
        None,
    )
    .await;
    assert_eq!(
        status, 204,
        "case {case:?}: expected TerminateStreamSession 204, got {status} {body}"
    );
    poll_until(
        router,
        &format!("/streamgroups/{group}/streamsessions/{session}"),
        case,
        |body| body["Status"] == json!("TERMINATED"),
    )
    .await;
}

/// `PUT /streamgroups/<group>/streamsessions/<session>/exportfiles`, answering the status,
/// the wire error code and the parsed body.
async fn export(
    router: &MultiServiceRouter,
    group: &str,
    session: &str,
    output_uri: &str,
) -> (u16, String, Value) {
    let (status, headers, body) = call_with_headers(
        router,
        "PUT",
        &format!("/streamgroups/{group}/streamsessions/{session}/exportfiles"),
        Some(json!({"OutputUri": output_uri})),
    )
    .await;
    let code = headers
        .get("x-amzn-errortype")
        .cloned()
        .unwrap_or_default();
    (status, code, body)
}

/// The entries of the archive the export delivered to `uri`, and the bytes of each — read
/// back out of Amazon S3 itself, so this asserts what the object store holds rather than
/// what this service answered.
async fn archive_at(router: &MultiServiceRouter, uri: &str, case: &str) -> Vec<(String, String)> {
    let key = uri
        .strip_prefix(&format!("s3://{BUCKET}/"))
        .unwrap_or_else(|| panic!("case {case:?}: {uri:?} names no object of {BUCKET}"));
    let object = s3(router)
        .get_object()
        .bucket(BUCKET)
        .key(key)
        .send()
        .await
        .unwrap_or_else(|error| {
            panic!("case {case:?}: Amazon S3 must hold the exported archive at {uri}: {error:?}")
        });
    let bytes = object
        .body
        .collect()
        .await
        .unwrap_or_else(|error| panic!("case {case:?}: the archive's bytes are readable: {error:?}"))
        .into_bytes();
    let mut archive = ::zip::ZipArchive::new(::std::io::Cursor::new(bytes.to_vec()))
        .unwrap_or_else(|error| {
            panic!("case {case:?}: the object at {uri} must be a readable .zip: {error:?}")
        });
    let mut entries: Vec<(String, String)> = Vec::new();
    for position in 0..archive.len() {
        let mut entry = archive.by_index(position).unwrap_or_else(|error| {
            panic!("case {case:?}: entry {position} of the archive is readable: {error:?}")
        });
        let name = entry
            .name()
            .unwrap_or_else(|error| {
                panic!("case {case:?}: entry {position} names a path: {error:?}")
            })
            .to_string();
        let mut content = Vec::new();
        let read = ::std::io::Read::read_to_end(&mut entry, &mut content);
        assert!(
            read.is_ok(),
            "case {case:?}: entry {name:?} of the archive is readable, got {read:?}"
        );
        let content = String::from_utf8(content).unwrap_or_else(|error| {
            panic!("case {case:?}: entry {name:?} holds the text the program wrote: {error:?}")
        });
        entries.push((name, content));
    }
    entries.sort();
    entries
}

/// The entries an archive must hold when the application produced `produced`: the collected
/// folders, each empty, and those files.
fn expected_entries(produced: &[(&str, &str)]) -> Vec<(String, String)> {
    let mut expected: Vec<(String, String)> = COLLECTED_FOLDERS
        .iter()
        .map(|folder| ((*folder).to_string(), String::new()))
        .chain(
            produced
                .iter()
                .map(|(path, contents)| ((*path).to_string(), (*contents).to_string())),
        )
        .collect();
    expected.sort();
    expected
}

/// One row of the program table: a case, the key prefix the application's content lives
/// under, the content staged there (its [`EXECUTABLE`] among it) and the entries the
/// archive must then hold beside the collected folders.
type ProgramRow = (
    &'static str,
    &'static str,
    &'static [StagedFile],
    &'static [(&'static str, &'static str)],
);

/// The exported archive carries the collected folders and the files the application itself
/// wrote or changed, with the bytes its program put in them.
#[tokio::test]
async fn the_archive_carries_the_files_the_application_produced() {
    let router = emulator_with_bucket().await;
    // The rows differ along what the rule generalises over: where the program writes (its
    // own folder, a directory it makes, the user profile folder, the system temp folder),
    // how many files it writes, whether it CHANGES a file of the content it was given, and
    // whether it writes anything at all.
    let rows: [ProgramRow; 6] = [
        (
            "a program that writes one file in its own folder",
            "marker/",
            &[(EXECUTABLE, "#!/bin/bash\necho marked > marker.txt\n")],
            &[("application/marker.txt", "marked\n")],
        ),
        (
            "a program that writes a nested file under a directory it makes",
            "nested/",
            &[(
                EXECUTABLE,
                "#!/bin/bash\nmkdir -p logs/run\necho started > logs/run/trace.log\n",
            )],
            &[("application/logs/run/trace.log", "started\n")],
        ),
        (
            "a program that writes the user profile and the system temp folders",
            "elsewhere/",
            &[(
                EXECUTABLE,
                "#!/bin/bash\necho resolution=1920 > \"$HOME/settings.cfg\"\necho warm > \
                 \"$TMPDIR/scratch.log\"\n",
            )],
            &[
                ("profile/settings.cfg", "resolution=1920\n"),
                ("temp/scratch.log", "warm\n"),
            ],
        ),
        (
            "a program that changes a file of the content it was given",
            "changed/",
            &[
                (EXECUTABLE, "#!/bin/bash\necho changed > data.txt\n"),
                ("data.txt", "as uploaded"),
                ("untouched.txt", "as uploaded"),
            ],
            &[("application/data.txt", "changed\n")],
        ),
        (
            "a program whose own loop writes every line of a file",
            "computed/",
            &[(
                EXECUTABLE,
                "#!/bin/bash\nfor level in 1 2 3; do\n  echo \"level $level\" >> \
                 progress.log\ndone\n",
            )],
            &[("application/progress.log", "level 1\nlevel 2\nlevel 3\n")],
        ),
        (
            "a program that writes nothing",
            "silent/",
            &[(EXECUTABLE, "#!/bin/bash\ntrue\n")],
            &[],
        ),
    ];

    for (case, prefix, content, produced) in rows {
        stage(&router, case, prefix, content).await;
        let application = ready_application(&router, case, prefix).await;
        let group = active_group(&router, case, &application, 1).await;
        let (session, _) =
            session_in_status(&router, case, &group, &application, OFFER, "ACTIVE").await;

        let output_uri = format!("s3://{BUCKET}/exports/{prefix}archive.zip");
        let (status, code, body) = export(&router, &group, &session, &output_uri).await;
        assert_eq!(
            (status, code.as_str()),
            (200, ""),
            "case {case:?}: expected ExportStreamSessionFiles 200, got {status} {code:?} {body}"
        );
        let settled = poll_until(
            &router,
            &format!("/streamgroups/{group}/streamsessions/{session}"),
            case,
            |body| body["ExportFilesMetadata"]["Status"] == json!("SUCCEEDED"),
        )
        .await;
        assert_eq!(
            settled["ExportFilesMetadata"]["OutputUri"],
            json!(output_uri),
            "case {case:?}: the export names the object it was asked for, got {settled}"
        );

        let entries = archive_at(&router, &output_uri, case).await;
        let expected = expected_entries(produced);
        assert_eq!(
            entries, expected,
            "case {case:?}: expected the archive to hold {expected:?}, got {entries:?}"
        );
    }
}

/// A launcher that finds its OWN folder with the path utility its runtime environment
/// provides, stamps what it writes with that environment's clock, and leaves both files under
/// the folder it found — so the archive carries them where the program put them.
#[tokio::test]
async fn a_program_finds_its_own_folder_and_stamps_what_it_writes() {
    let case = "a launcher that resolves its own directory";
    let router = emulator_with_bucket().await;
    let prefix = "resolved/";
    // The program of this row names the two programs a launcher of a real runtime
    // environment has: `dirname`, to find the folder it was started from, and `date`, to
    // stamp what it writes.
    let content: &[StagedFile] = &[(
        EXECUTABLE,
        "#!/bin/bash\nBASE=\"$(dirname \"$0\")\"\nmkdir -p \"$BASE/session\"\necho \"started \
         $(date -I)\" > \"$BASE/session/marker.txt\"\necho \"$(basename \"$0\")\" > \
         \"$BASE/session/launched-by.txt\"\n",
    )];
    stage(&router, case, prefix, content).await;
    let application = ready_application(&router, case, prefix).await;
    let group = active_group(&router, case, &application, 1).await;
    let (session, _) =
        session_in_status(&router, case, &group, &application, OFFER, "ACTIVE").await;

    let output_uri = format!("s3://{BUCKET}/exports/resolved.zip");
    let (status, code, body) = export(&router, &group, &session, &output_uri).await;
    assert_eq!(
        (status, code.as_str()),
        (200, ""),
        "case {case:?}: expected ExportStreamSessionFiles 200, got {status} {code:?} {body}"
    );
    poll_until(
        &router,
        &format!("/streamgroups/{group}/streamsessions/{session}"),
        case,
        |body| body["ExportFilesMetadata"]["Status"] == json!("SUCCEEDED"),
    )
    .await;

    let entries = archive_at(&router, &output_uri, case).await;
    let names: Vec<&str> = entries.iter().map(|(name, _)| name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "application/",
            "application/session/launched-by.txt",
            "application/session/marker.txt",
            "profile/",
            "temp/",
        ],
        "case {case:?}: the program's own folder is where it wrote, got {names:?}"
    );
    let held = |name: &str| -> String {
        entries
            .iter()
            .find(|(entry, _)| entry == name)
            .map(|(_, contents)| contents.clone())
            .unwrap_or_else(|| panic!("case {case:?}: the archive holds {name}"))
    };
    assert_eq!(
        held("application/session/launched-by.txt"),
        format!("{EXECUTABLE}\n"),
        "case {case:?}: the program wrote the name it was launched under"
    );
    // The stamp is the one the runtime environment's clock answered, in the form the
    // invocation asked for (`date -I`, "output date/time in ISO 8601 format ... date only"):
    // nothing here asserts WHICH instant that was, only that the program's own stamp is one.
    let stamped = held("application/session/marker.txt");
    let stamp = stamped
        .strip_prefix("started ")
        .and_then(|rest| rest.strip_suffix('\n'))
        .unwrap_or_else(|| panic!("case {case:?}: expected a stamped line, got {stamped:?}"));
    let calendar_day: Vec<char> = stamp.chars().collect();
    assert!(
        calendar_day.len() == 10
            && calendar_day
                .iter()
                .enumerate()
                .all(|(position, character)| match position {
                    4 | 7 => *character == '-',
                    _ => character.is_ascii_digit(),
                }),
        "case {case:?}: expected an ISO 8601 calendar day, got {stamp:?}"
    );
}

/// An application whose content the object store no longer holds launched nothing, so its
/// archive carries the collected folders and no file: nothing is invented for them.
#[tokio::test]
async fn an_archive_of_an_emptied_content_location_carries_no_file() {
    let case = "the content was deleted after the application was created";
    let router = emulator_with_bucket().await;
    let prefix = "emptied/";
    let content: &[StagedFile] = &[(EXECUTABLE, "#!/bin/bash\necho marked > marker.txt\n")];
    stage(&router, case, prefix, content).await;
    let application = ready_application(&router, case, prefix).await;
    let group = active_group(&router, case, &application, 1).await;
    let (session, _) =
        session_in_status(&router, case, &group, &application, OFFER, "ACTIVE").await;

    let deleted = s3(&router)
        .delete_object()
        .bucket(BUCKET)
        .key(format!("{prefix}{EXECUTABLE}"))
        .send()
        .await;
    assert!(
        deleted.is_ok(),
        "case {case:?}: Amazon S3 must delete the staged program, got {deleted:?}"
    );

    let output_uri = format!("s3://{BUCKET}/exports/emptied.zip");
    let (status, code, body) = export(&router, &group, &session, &output_uri).await;
    assert_eq!(
        (status, code.as_str()),
        (200, ""),
        "case {case:?}: expected ExportStreamSessionFiles 200, got {status} {code:?} {body}"
    );
    poll_until(
        &router,
        &format!("/streamgroups/{group}/streamsessions/{session}"),
        case,
        |body| body["ExportFilesMetadata"]["Status"] == json!("SUCCEEDED"),
    )
    .await;

    let entries = archive_at(&router, &output_uri, case).await;
    let expected = expected_entries(&[]);
    assert_eq!(
        entries, expected,
        "case {case:?}: expected only the collected folders {expected:?}, got {entries:?}"
    );
}

/// The refusal of an export of a session that is not in progress names the status the
/// session actually holds, the statuses the export requires and the remediation — and only a
/// session that has stopped carries the sentence that says waiting for it is not one.
#[tokio::test]
async fn an_export_outside_the_in_progress_statuses_states_the_status_the_session_holds() {
    let case = "refusal rows";
    let router = emulator_with_bucket().await;
    let prefix = "statuses/";
    stage(
        &router,
        case,
        prefix,
        &[(EXECUTABLE, "#!/bin/bash\ntrue\n")],
    )
    .await;
    let application = ready_application(&router, case, prefix).await;
    // Two streams of capacity, so one row's session does not starve the next row's
    // placement.
    let group = active_group(&router, case, &application, 2).await;

    // (case, the SignalRequest the start carries, whether the session is terminated first,
    // the status it then holds). The rows differ along HOW the session left the statuses the
    // export is documented for — a placement that failed, and a stream that was stopped —
    // which is what the message has to state.
    let rows: [(&str, &str, bool, &str); 2] = [
        (
            "a session whose placement failed",
            NOT_AN_OFFER,
            false,
            "ERROR",
        ),
        ("a session that was stopped", OFFER, true, "TERMINATED"),
    ];
    for (case, signal_request, stopped, status_held) in rows {
        let (session, session_arn) = session_in_status(
            &router,
            case,
            &group,
            &application,
            signal_request,
            match stopped {
                true => "ACTIVE",
                false => status_held,
            },
        )
        .await;
        if stopped {
            terminate(&router, case, &group, &session).await;
        }

        let output_uri = format!("s3://{BUCKET}/exports/refused-{status_held}.zip");
        let (status, code, body) = export(&router, &group, &session, &output_uri).await;
        assert_eq!(
            (status, code.as_str()),
            (400, "ValidationException"),
            "case {case:?}: expected a 400 ValidationException for a {status_held} session, \
             got {status} {code:?} {body}"
        );
        let message = text(&body, "/Message", case);
        let expected = expected_refusal(&session_arn, status_held);
        assert_eq!(
            stated(&message, case),
            expected,
            "case {case:?}: expected the refusal {expected:?}, got {message:?}"
        );
        // Only the stopped session's refusal says that waiting is not the remediation.
        assert_eq!(
            message.contains("Terminated sessions cannot be exported."),
            status_held == "TERMINATED",
            "case {case:?}: a {status_held} session's refusal must say so exactly once, got \
             {message:?}"
        );

        // A refused export records nothing, and writes no object.
        let after = poll_until(
            &router,
            &format!("/streamgroups/{group}/streamsessions/{session}"),
            case,
            |_| true,
        )
        .await;
        assert_eq!(
            after.get("ExportFilesMetadata"),
            None,
            "case {case:?}: a refused export must record nothing, got {after}"
        );
        let found = s3(&router)
            .head_object()
            .bucket(BUCKET)
            .key(format!("exports/refused-{status_held}.zip"))
            .send()
            .await;
        assert!(
            found.is_err(),
            "case {case:?}: a refused export must write no object, got {found:?}"
        );
    }
}

/// The message AWS words a refusal of this operation's status gate with: the session, the
/// status it holds, the four statuses the export requires and what to do about it — plus,
/// for a session that has stopped, the sentence that says waiting for it is not it.
fn expected_refusal(session_arn: &str, status: &str) -> String {
    let mut message = format!(
        "GameLiftStreams cannot enable export stream session files for session \
         {session_arn} because the status is {status}, but must be ACTIVE, CONNECTED, \
         PENDING_CLIENT_RECONNECTION, or RECONNECTING. Wait for the session to activate \
         before exporting files."
    );
    if status == "TERMINATED" {
        message.push_str(" Terminated sessions cannot be exported.");
    }
    message
}

/// `message` with the per-request internal id every handler-side message of this service
/// ends in taken off: the body a client reads is `"<what went wrong> (Internal ID: <uuid>)"`,
/// and the id identifies the call rather than the refusal.
fn stated(message: &str, case: &str) -> String {
    let (stated, suffix) = message.split_once(" (Internal ID: ").unwrap_or_else(|| {
        panic!("case {case:?}: expected a per-request internal id in {message:?}")
    });
    assert!(
        // The canonical 8-4-4-4-12 form is 36 characters, and the closing parenthesis the
        // 37th.
        suffix.ends_with(')') && suffix.len() == 37,
        "case {case:?}: expected a canonical 36-character internal id, got {suffix:?}"
    );
    stated.to_string()
}
