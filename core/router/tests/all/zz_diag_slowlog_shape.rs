// SPDX-License-Identifier: CC0-1.0

//! The slow-log and application-log publishing a client turns on with `UpdateDomainConfig`,
//! driven END TO END over real sockets on an emulator that verifies every signature: the log
//! groups and their resource policies are written through CloudWatch Logs' own API, the domain
//! is created and changed through Amazon OpenSearch Service's own control plane, the indexes
//! and documents are written by DIALLING the address `DescribeDomain` published, and the
//! records are read back through `logs:FilterLogEvents` — so what is asserted is what a reader
//! of the log group sees.
//!
//! The rules this suite pins, one level above the recorded case:
//!
//! * **an enabled log-publishing option is refused unless the group it names exists**: the
//!   call is answered with the operation's own `ValidationException` and the domain keeps the
//!   publishing it had, so the refused ARN appears nowhere in any later read of it;
//! * **a slow-log threshold takes effect whichever SHAPE the settings body carried it in** —
//!   here the shape a settings read answers with, the settings wrapped in `settings` — because
//!   the update-settings API reads the settings it applies out of that member when the body
//!   carries one;
//! * **the records a group receives are the records of the log type its option names, for the
//!   indexes whose own threshold the work reaches, and no others**: the write into the index at
//!   `0ms` is published into the indexing slow-log group naming that index, its twin at the
//!   engine's documented disabled default produces nothing, and no slow-log record reaches the
//!   application-log group, which carries the cluster's own line for each index created.
//!
//! Every wait here is for a CONDITION and never for a span.

use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

/// The Region every request here is signed for, and so the Region every resource belongs to.
const REGION: &str = "us-east-1";

/// The account this emulator serves, which every ARN below names.
const ACCOUNT: &str = ::engine::EMULATOR_ACCOUNT_ID;

/// The path prefix every modelled route of this control plane carries.
const PREFIX: &str = "/2021-01-01";

/// The group the domain's indexing slow log is published to, and the group its application
/// log is published to.
const INDEX_GROUP: &str = "/aws/opensearch/slowlog-shape/index-slow";
const APPLICATION_GROUP: &str = "/aws/opensearch/slowlog-shape/application";

/// A group nobody creates, which the negative leg names as a destination.
const MISSING_GROUP: &str = "/aws/opensearch/slowlog-shape/nobody-created-this";

/// The domain the suite provisions.
const DOMAIN: &str = "slowlog-shape";

/// The index whose indexing slow-log threshold every write reaches, and its twin at the
/// engine's documented default.
const LOGGED: &str = "slowlog-logged";
const QUIET: &str = "slowlog-quiet";

/// The marker the written documents carry, which the record of the logged write states as
/// part of the source it logged.
const MARKER: &str = "slowlog-shape-marker";

/// The threshold every write reaches, as the engine names the setting below `index.`.
const THRESHOLD: &str = "indexing.slowlog.threshold.index.warn";
const REACHED: &str = "0ms";

/// How long a wait on a condition may take, and how often it looks again. Generous: no case
/// here measures how fast a domain is provisioned.
const SETTLE_DEADLINE: Duration = Duration::from_secs(120);
const LOOK_AGAIN: Duration = Duration::from_millis(50);

/// How long one dial of the published address waits for its answer.
const DIAL_DEADLINE: Duration = Duration::from_secs(60);

/// A credential a request is signed with. No `Debug`: a value holding a secret must not be
/// renderable into a panic message.
#[derive(Clone)]
struct Credential {
    access_key_id: String,
    secret_access_key: String,
}

impl Credential {
    /// The key pair this process publishes, which is the credential a client of a started
    /// emulator signs with.
    fn published() -> Self {
        let minted = ::emulator_server::SigV4Authenticator::for_this_process();
        Self {
            access_key_id: minted.access_key_id.clone(),
            secret_access_key: minted.secret_access_key.clone(),
        }
    }

    fn identity(&self) -> ::aws_credential_types::Credentials {
        ::aws_credential_types::Credentials::new(
            self.access_key_id.clone(),
            self.secret_access_key.clone(),
            None,
            None,
            "the credential under test",
        )
    }
}

/// `request` SIGNED with `credential` for `signing_name`, the way an SDK signs it. The ONE
/// signing site of this suite, so a control-plane call and a dialled data-plane request cannot
/// differ in how they are signed.
fn signed(
    mut request: ::http::Request<Vec<u8>>,
    credential: &Credential,
    signing_name: &str,
) -> ::http::Request<Vec<u8>> {
    use ::aws_sigv4::http_request::{sign, SignableBody, SignableRequest, SigningSettings};
    use ::aws_sigv4::sign::v4::SigningParams;

    let identity = credential.identity().into();
    let params: ::aws_sigv4::http_request::SigningParams<'_> = SigningParams::builder()
        .identity(&identity)
        .region(REGION)
        .name(signing_name)
        .time(SystemTime::now())
        .settings(SigningSettings::default())
        .build()
        .expect("the signing parameters are complete")
        .into();
    let (method, uri) = (request.method().to_string(), request.uri().to_string());
    let fields: Vec<(String, String)> = request
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_string(),
                value.to_str().expect("a text header").to_string(),
            )
        })
        .collect();
    let signable = SignableRequest::new(
        &method,
        &uri,
        fields
            .iter()
            .map(|(name, value)| (name.as_str(), value.as_str())),
        SignableBody::Bytes(request.body()),
    )
    .expect("the request is signable");
    let (instructions, _signature) = sign(signable, &params)
        .expect("the request signs")
        .into_parts();
    instructions.apply_to_request_http1x(&mut request);
    request
}

/// One signed call through the router's front door, answered as its status and parsed body.
#[allow(clippy::too_many_arguments)]
async fn front_door(
    router: &MultiServiceRouter,
    credential: &Credential,
    signing_name: &str,
    method: &str,
    path: &str,
    headers: &[(&str, &str)],
    content_type: &str,
    body: Vec<u8>,
) -> (u16, Value) {
    let host = format!("{signing_name}.{REGION}.amazonaws.com");
    let mut builder = ::http::Request::builder()
        .method(method)
        .uri(path)
        .header("host", &host)
        .header("content-type", content_type);
    for (name, value) in headers {
        builder = builder.header(*name, *value);
    }
    let request = builder.body(body).expect("the test request is well formed");
    let (parts, body) = signed(request, credential, signing_name).into_parts();
    let answered = router
        .dispatch(::http::Request::from_parts(parts, Bytes::from(body)))
        .await;
    let status = answered.status().as_u16();
    let text = String::from_utf8_lossy(answered.body()).into_owned();
    (
        status,
        serde_json::from_str(&text).unwrap_or(Value::String(text)),
    )
}

/// One Amazon OpenSearch Service control-plane call over its `restJson1` wire.
async fn opensearch(
    router: &MultiServiceRouter,
    credential: &Credential,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, Value) {
    let payload = body.map(|value| value.to_string()).unwrap_or_default();
    front_door(
        router,
        credential,
        "es",
        method,
        path,
        &[],
        "application/json",
        payload.into_bytes(),
    )
    .await
}

/// One CloudWatch Logs call (`awsJson1_1`, `Logs_20140328.<Operation>`).
async fn logs(
    router: &MultiServiceRouter,
    credential: &Credential,
    operation: &str,
    body: Value,
) -> (u16, Value) {
    front_door(
        router,
        credential,
        "logs",
        "POST",
        "/",
        &[("x-amz-target", &format!("Logs_20140328.{operation}"))],
        "application/x-amz-json-1.1",
        body.to_string().into_bytes(),
    )
    .await
}

/// A log group CloudWatch Logs holds whose own resource policy lets this service deliver into
/// it, written the way a client writes it. Answers the BARE group ARN, the form an option names
/// a destination by, read off the group rather than built here.
async fn granted_group(router: &MultiServiceRouter, credential: &Credential, name: &str) -> String {
    let (status, created) = logs(
        router,
        credential,
        "CreateLogGroup",
        json!({ "logGroupName": name }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup CreateLogGroup({name:?}): expected 200, got {status} with {created}"
    );
    let (status, described) = logs(
        router,
        credential,
        "DescribeLogGroups",
        json!({ "logGroupNamePrefix": name }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup DescribeLogGroups({name:?}): expected 200, got {status} with {described}"
    );
    let arn = described["logGroups"][0]["arn"]
        .as_str()
        .unwrap_or_else(|| panic!("setup DescribeLogGroups({name:?}): expected the group's ARN, got {described}"))
        .to_string();
    let bare = arn.strip_suffix(":*").unwrap_or(&arn).to_string();
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "es.amazonaws.com" },
            "Action": ["logs:PutLogEvents", "logs:CreateLogStream"],
            "Resource": format!("{bare}:*"),
            "Condition": {
                "StringEquals": { "aws:SourceAccount": ACCOUNT },
                "ArnLike": {
                    "aws:SourceArn": format!("arn:aws:es:{REGION}:{ACCOUNT}:domain/{DOMAIN}"),
                },
            },
        }],
    });
    let (status, answered) = logs(
        router,
        credential,
        "PutResourcePolicy",
        json!({
            "policyDocument": document.to_string(),
            "resourceArn": bare,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup PutResourcePolicy({name:?}): expected 200, got {status} with {answered}"
    );
    bare
}

/// Every message `FilterLogEvents` reports for the whole of `group`, paged to the end, with the
/// stream each was written to.
async fn delivered(
    router: &MultiServiceRouter,
    credential: &Credential,
    group: &str,
) -> Vec<(String, String)> {
    let mut events = Vec::new();
    let mut token: Option<String> = None;
    loop {
        let mut request = json!({ "logGroupName": group });
        if let Some(next) = &token {
            request["nextToken"] = json!(next);
        }
        let (status, body) = logs(router, credential, "FilterLogEvents", request).await;
        assert_eq!(
            status, 200,
            "case FilterLogEvents({group:?}): expected 200, got {status} with {body}"
        );
        for event in body["events"].as_array().into_iter().flatten() {
            events.push((
                event["logStreamName"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                event["message"].as_str().unwrap_or_default().to_string(),
            ));
        }
        match body["nextToken"].as_str() {
            Some(next) if Some(next.to_string()) != token => token = Some(next.to_string()),
            _ => return events,
        }
    }
}

/// The records of `group` that are NOT the configure-time probe of a granted destination,
/// which is the service's own proof of the wiring rather than one of the work this suite did.
async fn records(
    router: &MultiServiceRouter,
    credential: &Credential,
    group: &str,
) -> Vec<String> {
    use ::service_com_amazonaws_opensearch_amazonopensearchservice::state::log_probes::{
        CALLER_PROBE_STREAM, SERVICE_PROBE_STREAM,
    };
    delivered(router, credential, group)
        .await
        .into_iter()
        .filter(|(stream, _)| stream != CALLER_PROBE_STREAM && stream != SERVICE_PROBE_STREAM)
        .map(|(_, message)| message)
        .collect()
}

/// Poll `DescribeDomain` until the domain reports itself done processing with an address to
/// dial — the condition a client's own wait polls for — and answer the `DomainStatus` it saw.
async fn settled(router: &MultiServiceRouter, credential: &Credential, case: &str) -> Value {
    let giving_up_at = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, read) = opensearch(
            router,
            credential,
            "GET",
            &format!("{PREFIX}/opensearch/domain/{DOMAIN}"),
            None,
        )
        .await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected 200 from DescribeDomain, got {status} with {read}"
        );
        let reported = read["DomainStatus"].clone();
        if reported["Processing"].as_bool() == Some(false)
            && reported["Endpoint"]
                .as_str()
                .is_some_and(|host| !host.is_empty())
        {
            return reported;
        }
        assert!(
            Instant::now() < giving_up_at,
            "case {case:?}: the domain never reported itself settled with an address, last read \
             {reported}"
        );
        tokio::time::sleep(LOOK_AGAIN).await;
    }
}

/// One request a client sends by DIALLING the address the domain published — a real TLS
/// connection to that `host:port`, signed as every other request here is.
async fn dial(
    case: &str,
    endpoint: &str,
    credential: &Credential,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> (u16, String) {
    let url = format!("https://{endpoint}{path}");
    let payload = body.map(|value| value.to_string().into_bytes());
    let mut building = ::http::Request::builder()
        .method(method)
        .uri(&url)
        .header("host", endpoint);
    if payload.is_some() {
        building = building.header("content-type", "application/json");
    }
    let request = building
        .body(payload.clone().unwrap_or_default())
        .expect("the test request is well formed");
    let sent: Vec<(String, String)> = signed(request, credential, "es")
        .headers()
        .iter()
        .map(|(name, value)| {
            (
                name.as_str().to_string(),
                value.to_str().expect("a text header").to_string(),
            )
        })
        .collect();
    let verb = method.to_string();
    let named = case.to_string();
    let dialled = url.clone();
    ::tokio::task::spawn_blocking(move || {
        let client = ::reqwest::blocking::Client::builder()
            .danger_accept_invalid_certs(true)
            .timeout(DIAL_DEADLINE)
            .build()
            .expect("a TLS client");
        let verb = ::reqwest::Method::from_bytes(verb.as_bytes()).expect("a known HTTP method");
        let mut building = client.request(verb, &dialled);
        for (name, value) in &sent {
            building = building.header(name, value);
        }
        if let Some(payload) = payload {
            building = building.body(payload);
        }
        let answered = building.send().unwrap_or_else(|error| {
            panic!("case {named:?}: the published address {dialled} answered nothing: {error}")
        });
        let status = answered.status().as_u16();
        (status, answered.text().unwrap_or_default())
    })
    .await
    .unwrap_or_else(|error| panic!("case {case:?}: the dial of {url} did not finish: {error}"))
}

/// The `CreateDomain` body: the cheapest legal single-node topology, publishing NO log type —
/// "all the logs are disabled by default" — with an access policy that admits this account.
fn create_body() -> Value {
    json!({
        "DomainName": DOMAIN,
        "EngineVersion": "OpenSearch_2.11",
        "ClusterConfig": {
            "InstanceType": "t3.small.search",
            "InstanceCount": 1,
            "DedicatedMasterEnabled": false,
            "ZoneAwarenessEnabled": false,
        },
        "EBSOptions": { "EBSEnabled": true, "VolumeType": "gp3", "VolumeSize": 10 },
        "AccessPolicies": json!({
            "Version": "2012-10-17",
            "Statement": [{
                "Effect": "Allow",
                "Principal": { "AWS": format!("arn:aws:iam::{ACCOUNT}:root") },
                "Action": "es:*",
                "Resource": format!("arn:aws:es:{REGION}:{ACCOUNT}:domain/{DOMAIN}/*"),
            }],
        })
        .to_string(),
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn slow_log_publishing_turned_on_delivers_only_what_each_group_is_the_log_of() {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    router.set_request_authentication(true);
    let credential = Credential::published();

    let index_arn = granted_group(&router, &credential, INDEX_GROUP).await;
    let application_arn = granted_group(&router, &credential, APPLICATION_GROUP).await;
    let missing_arn =
        format!("arn:aws:logs:{REGION}:{ACCOUNT}:log-group:{MISSING_GROUP}");

    let (status, created) = opensearch(
        &router,
        &credential,
        "POST",
        &format!("{PREFIX}/opensearch/domain"),
        Some(create_body()),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup CreateDomain({DOMAIN:?}): expected 200, got {status} with {created}"
    );
    let reported = settled(&router, &credential, "the created domain").await;
    let endpoint = reported["Endpoint"]
        .as_str()
        .expect("the settled domain publishes an address")
        .to_string();

    // RULE: an enabled option naming a log group CloudWatch Logs does not hold is refused, and
    // the domain keeps the publishing it had — so the ARN it named is nowhere in a later read.
    let (status, refused) = opensearch(
        &router,
        &credential,
        "POST",
        &format!("{PREFIX}/opensearch/domain/{DOMAIN}/config"),
        Some(json!({
            "DomainName": DOMAIN,
            "LogPublishingOptions": {
                "INDEX_SLOW_LOGS": {
                    "CloudWatchLogsLogGroupArn": missing_arn,
                    "Enabled": true,
                },
            },
        })),
    )
    .await;
    assert_eq!(
        (status, refused["__type"].as_str()),
        (400, Some("ValidationException")),
        "case \"a destination nobody created\": expected the modelled refusal, got {status} with \
         {refused}"
    );
    let (status, read) = opensearch(
        &router,
        &credential,
        "GET",
        &format!("{PREFIX}/opensearch/domain/{DOMAIN}"),
        None,
    )
    .await;
    assert!(
        status == 200
            && read["DomainStatus"]["LogPublishingOptions"].is_null()
            && !read.to_string().contains(MISSING_GROUP),
        "case \"a destination nobody created\": expected the refusal to leave no trace, got \
         {status} with {read}"
    );

    // Turning publishing on: one call, naming each log type's own destination by the BARE
    // group ARN.
    let (status, updated) = opensearch(
        &router,
        &credential,
        "POST",
        &format!("{PREFIX}/opensearch/domain/{DOMAIN}/config"),
        Some(json!({
            "DomainName": DOMAIN,
            "LogPublishingOptions": {
                "INDEX_SLOW_LOGS": { "Enabled": true, "CloudWatchLogsLogGroupArn": index_arn },
                "ES_APPLICATION_LOGS": {
                    "Enabled": true,
                    "CloudWatchLogsLogGroupArn": application_arn,
                },
            },
        })),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup UpdateDomainConfig({DOMAIN:?}): expected 200, got {status} with {updated}"
    );
    let reported = settled(&router, &credential, "the changed domain").await;
    for (log_type, arn) in [
        ("INDEX_SLOW_LOGS", &index_arn),
        ("ES_APPLICATION_LOGS", &application_arn),
    ] {
        let option = &reported["LogPublishingOptions"][log_type];
        assert_eq!(
            (
                option["CloudWatchLogsLogGroupArn"].as_str(),
                option["Enabled"].as_bool(),
            ),
            (Some(arn.as_str()), Some(true)),
            "case \"the {log_type} echo\": expected the group the change named, enabled, got \
             {option}"
        );
    }
    assert_eq!(
        reported["LogPublishingOptions"]
            .as_object()
            .map(|options| options.len()),
        Some(2),
        "case \"the echo of the enabled types\": expected exactly the two the change named, got {}",
        reported["LogPublishingOptions"]
    );

    // The indexes the work is done on: one given a threshold every write reaches — through the
    // body shape a settings READ answers with, the settings WRAPPED in `settings` — and its
    // twin, left at the engine's documented default, which disables the level.
    for index in [LOGGED, QUIET] {
        let (status, body) = dial(
            "an index created",
            &endpoint,
            &credential,
            "PUT",
            &format!("/{index}"),
            Some(json!({ "settings": { "number_of_shards": 1 } })),
        )
        .await;
        assert_eq!(
            status, 200,
            "setup PUT /{index}: expected 200 from the published address, got {status} with \
             {body:?}"
        );
    }
    let (status, body) = dial(
        "a threshold written through a wrapped settings body",
        &endpoint,
        &credential,
        "PUT",
        &format!("/{LOGGED}/_settings"),
        Some(json!({ "settings": { format!("index.{THRESHOLD}"): REACHED } })),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup PUT /{LOGGED}/_settings: expected 200 from the published address, got {status} \
         with {body:?}"
    );

    for index in [LOGGED, QUIET] {
        let (status, body) = dial(
            "a document written",
            &endpoint,
            &credential,
            "PUT",
            &format!("/{index}/_doc/marked"),
            Some(json!({ "marker": MARKER })),
        )
        .await;
        assert_eq!(
            status, 201,
            "setup PUT /{index}/_doc/marked: expected 201 from the published address, got \
             {status} with {body:?}"
        );
    }

    // What the indexing slow-log group received: the record of the write into the index whose
    // threshold that write reached, naming that index, carrying how long it took and the
    // document it logged — and nothing about the twin.
    let indexing = records(&router, &credential, INDEX_GROUP).await;
    assert_eq!(
        indexing.len(),
        1,
        "case \"the indexing slow log\": expected exactly the record of the logged write, got \
         {indexing:?}"
    );
    assert!(
        indexing[0].contains(LOGGED)
            && indexing[0].contains("\"took_millis\":")
            && indexing[0].contains(MARKER),
        "case \"the indexing slow log\": expected the record to name {LOGGED} with its duration \
         and the document it logged, got {indexing:?}"
    );
    assert!(
        !indexing[0].contains(QUIET),
        "case \"the twin at the disabled default\": expected the group to carry nothing about \
         it, got {indexing:?}"
    );

    // What the application-log group received: the cluster's own line for each index created,
    // and no slow-log record — each group holds the records of the log type its option names.
    let application = records(&router, &credential, APPLICATION_GROUP).await;
    for index in [LOGGED, QUIET] {
        assert!(
            application
                .iter()
                .any(|message| message.contains("creating index") && message.contains(index)),
            "case \"the application log\": expected the cluster's own line for {index}, got \
             {application:?}"
        );
    }
    let slow_log_types = [
        ::service_com_amazonaws_opensearch_amazonopensearchservice::state::log_publishing::RECORD_TYPE_INDEX_SLOW,
        ::service_com_amazonaws_opensearch_amazonopensearchservice::state::log_publishing::RECORD_TYPE_SEARCH_SLOW,
    ];
    assert!(
        !application.iter().any(|message| {
            let document: Value = serde_json::from_str(message).unwrap_or(Value::Null);
            slow_log_types
                .iter()
                .any(|named| document["type"].as_str() == Some(*named))
        }),
        "case \"the application log\": expected no slow-log record in it, got {application:?}"
    );
}
