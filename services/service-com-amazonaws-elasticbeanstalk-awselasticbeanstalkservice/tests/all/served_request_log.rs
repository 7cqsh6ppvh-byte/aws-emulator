// SPDX-License-Identifier: CC0-1.0

//! The instance's standard-output LOG FILE, and what a request the application
//! answered puts in it — driven end to end over the service's awsQuery HTTP
//! surface and the address the environment publishes.
//!
//! RULE under test: an Elastic Beanstalk instance holds ONE standard-output log
//! file for the application it runs ("/var/log/web.stdout.log", the file the
//! compiled environment information names), so every line the application wrote
//! is in it — what it wrote while the deployment started it, and what it wrote
//! while ANSWERING a request — each line once, in the order it was written. So
//! "compiles the last lines from the application server log files of every
//! Amazon EC2 instance in your environment" carries the lines a client's own
//! traffic produced, whichever engine of this emulator the platform starts the
//! deployment in.
//!
//! The table spans what the rule generalises over: the LANGUAGE the deployed
//! entry point is written in — and so the engine the platform starts it in and
//! the layer that captures its output — and how many requests the application
//! has answered when the information is compiled.
//!
//! Nothing here reaches into the store: the bundle is uploaded to object
//! storage, the address is dialled as a client dials it, and the compiled file
//! is FOLLOWED at the URL the service published for it, so the assertions are
//! made over the bytes a client really downloads.

use service_com_amazonaws_elasticbeanstalk_awselasticbeanstalkservice as eb;

use crate::application_version_processing::zip_of;
use crate::deployed_application::solution_stack_of;
use crate::environment_info::entries;
use crate::lifecycle::{wait_for_status, Answer, Emulator, POLL_INTERVAL, STATUS_DEADLINE};

/// The application and the version every environment below deploys, and where
/// its source bundle is uploaded.
const APPLICATION: &str = "served-log-app";
const VERSION: &str = "v1";
const BUNDLE_BUCKET: &str = "eb-served-log-bundles";
const BUNDLE_KEY: &str = "bundles/served.zip";

/// What the deployed code writes while the deployment STARTS it, and what it
/// writes while ANSWERING one request. Both carry non-ASCII text, so an encoding
/// regression anywhere in the log path is visible: the bytes the application
/// wrote have to come back byte for byte.
const STARTUP_LINE: &str = "started: naïve ✓ marker";
/// See [`STARTUP_LINE`].
const SERVED_LINE: &str = "served: naïve ✓ marker";

/// A Node.js application that logs [`STARTUP_LINE`] while starting and
/// [`SERVED_LINE`] from inside its own request handler.
const APP_JS: &[u8] = br#"
const http = require('http');
console.log('started: nai\u0308ve \u2713 marker'.normalize('NFC'));
http.createServer(function (req, res) {
  console.log('served: nai\u0308ve \u2713 marker'.normalize('NFC'));
  res.writeHead(200, { 'Content-Type': 'text/plain; charset=utf-8' });
  res.end('answered ' + req.url);
}).listen(process.env.PORT);
"#;

/// A Python WSGI application that writes the same two lines: one while the module
/// is imported, one from inside the callable the platform's server calls.
const APPLICATION_PY: &[u8] = "print('started: naïve ✓ marker')\n\
     \n\
     \n\
     def application(environ, start_response):\n\
     \u{20}   print('served: naïve ✓ marker')\n\
     \u{20}   start_response('200 OK', [('Content-Type', 'text/plain; charset=utf-8')])\n\
     \u{20}   return [('answered ' + environ['PATH_INFO']).encode('utf-8')]\n"
    .as_bytes();

/// One deployment the rule is asserted over: the platform the environment runs
/// on and the bundle it deploys.
struct Row {
    case: &'static str,
    /// The platform category, which decides the engine the entry point is
    /// started in.
    platform_category: &'static str,
    /// The files of the source bundle, as `(path, content)`.
    files: &'static [(&'static str, &'static [u8])],
}

/// One row per engine this emulator starts a deployment in.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a Node.js bundle that logs from its request handler",
            platform_category: eb::state::PLATFORM_CATEGORY_NODEJS,
            files: &[("app.js", APP_JS)],
        },
        Row {
            case: "a Python bundle that logs from its WSGI callable",
            platform_category: eb::state::PLATFORM_CATEGORY_PYTHON,
            files: &[("application.py", APPLICATION_PY)],
        },
    ]
}

/// Call `action`, failing the named case unless it answered 200.
async fn ok(emulator: &Emulator, case: &str, action: &str, params: &[(&str, &str)]) -> Answer {
    let answer = emulator.call(action, params).await;
    assert_eq!(
        answer.status, 200,
        "case {case:?}: expected 200 from {action}, got {} and body {}",
        answer.status, answer.body
    );
    answer
}

/// Upload `row`'s bundle, create the application and a version from it, launch an
/// environment deploying that version on `row`'s platform, and wait for it to be
/// ready to serve.
///
/// The environment's name and its CNAME prefix are both `prefix`.
async fn deployed(emulator: &Emulator, row: &Row, prefix: &str) {
    let case = row.case;
    emulator
        .put_object(BUNDLE_BUCKET, BUNDLE_KEY, &zip_of(row.files))
        .await;
    ok(
        emulator,
        case,
        "CreateApplication",
        &[("ApplicationName", APPLICATION)],
    )
    .await;
    ok(
        emulator,
        case,
        "CreateApplicationVersion",
        &[
            ("ApplicationName", APPLICATION),
            ("VersionLabel", VERSION),
            ("SourceBundle.S3Bucket", BUNDLE_BUCKET),
            ("SourceBundle.S3Key", BUNDLE_KEY),
        ],
    )
    .await;
    ok(
        emulator,
        case,
        "CreateEnvironment",
        &[
            ("ApplicationName", APPLICATION),
            ("EnvironmentName", prefix),
            ("CNAMEPrefix", prefix),
            (
                "SolutionStackName",
                &solution_stack_of(row.platform_category),
            ),
            ("VersionLabel", VERSION),
        ],
    )
    .await;
    // The launch the clock owes is waited for as the CONDITION the environment
    // reaches, never as a fixed time: the application behind the address is
    // started by it.
    wait_for_status(emulator, case, prefix, eb::state::STATUS_READY).await;
}

/// Look again until the environment information a `RequestEnvironmentInfo`
/// started is there to retrieve — the CONDITION a client waits on — and hand
/// back the bytes the one entry's URL downloads.
async fn compiled_tail(emulator: &Emulator, case: &str, environment: &str) -> String {
    let started = std::time::Instant::now();
    let retrieved = loop {
        let retrieved = ok(
            emulator,
            case,
            "RetrieveEnvironmentInfo",
            &[
                ("EnvironmentName", environment),
                ("InfoType", eb::state::ENVIRONMENT_INFO_TYPE_TAIL),
            ],
        )
        .await;
        if !entries(&retrieved).is_empty() {
            break retrieved;
        }
        assert!(
            started.elapsed() < STATUS_DEADLINE,
            "case {case:?}: the environment information was never compiled, last body {}",
            retrieved.body
        );
        tokio::time::sleep(POLL_INTERVAL).await;
    };
    let compiled = entries(&retrieved);
    let entry = compiled
        .first()
        .unwrap_or_else(|| panic!("case {case:?}: expected an entry, got {compiled:?}"));
    let downloaded = emulator.get_url(&entry.message).await;
    assert_eq!(
        downloaded.status, 200,
        "case {case:?}: the compiled file must download, got {} and body {}",
        downloaded.status, downloaded.body
    );
    downloaded.body
}

/// RULE: the compiled environment information carries the application's own log
/// file, which holds what the application wrote while being started AND what it
/// wrote while answering each request the environment's address served — one
/// line per write, whichever engine the platform started the deployment in.
#[tokio::test]
async fn the_instance_log_carries_what_the_application_wrote_while_serving() {
    // The requests the client makes before the information is compiled: more
    // than one, so a line written per request is counted per request.
    const REQUESTS: usize = 2;
    for row in rows() {
        let case = row.case;
        let environment = "served-log-env-1";
        let emulator = Emulator::with_object_storage();
        deployed(&emulator, &row, environment).await;

        for request in 0..REQUESTS {
            let url = format!(
                "http://{}/answer/{request}",
                emulator.dialable_name(crate::lifecycle::TEST_REGION, environment)
            );
            let served = emulator.get_url(&url).await;
            assert_eq!(
                served.status, 200,
                "case {case:?}: GET {url} must be answered by the application, got {} and body {}",
                served.status, served.body
            );
            assert!(
                served.body.contains(&format!("answered /answer/{request}")),
                "case {case:?}: expected the application's own answer, got {:?}",
                served.body
            );
        }

        ok(
            &emulator,
            case,
            "RequestEnvironmentInfo",
            &[
                ("EnvironmentName", environment),
                ("InfoType", eb::state::ENVIRONMENT_INFO_TYPE_TAIL),
            ],
        )
        .await;
        let tail = compiled_tail(&emulator, case, environment).await;

        // The file the lines belong to is named, beside this service's own
        // activity log.
        assert!(
            tail.contains(eb::state::APPLICATION_STDOUT_LOG),
            "case {case:?}: the application's log file must be named, got {tail:?}"
        );
        assert!(
            tail.contains("createEnvironment"),
            "case {case:?}: the activity log must be carried too, got {tail:?}"
        );
        // Written once while the deployment started the application, and once
        // per request it answered — each line in the file exactly as often as
        // the application wrote it.
        assert_eq!(
            tail.matches(STARTUP_LINE).count(),
            1,
            "case {case:?}: expected the start-up line once, got {tail:?}"
        );
        assert_eq!(
            tail.matches(SERVED_LINE).count(),
            REQUESTS,
            "case {case:?}: expected the line the application wrote while answering each of \
             {REQUESTS} requests, got {tail:?}"
        );
    }
}
