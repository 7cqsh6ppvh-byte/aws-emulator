// SPDX-License-Identifier: CC0-1.0

//! What a domain DELIVERS into the CloudWatch Logs groups its `LogPublishingOptions` name
//! once a client turns publishing on with `UpdateDomainConfig`, driven end to end over real
//! sockets on an emulator that verifies every signature: the log groups and their resource
//! policies are written through CloudWatch Logs' own API, the domain is created and changed
//! through Amazon OpenSearch Service's own control plane, the work is done by DIALLING the
//! address `DescribeDomain` published, and the records are read back through
//! `logs:FilterLogEvents`, `logs:DescribeLogStreams` and `logs:GetLogEvents` — so what is
//! asserted is what a reader of the log group sees.
//!
//! The RULES the rows pin, one level above the recorded case:
//!
//! * **configuring a log type's publishing PROVES the wiring of the destination it names,
//!   whichever of the two calls that take `LogPublishingOptions` configured it**: the service
//!   opens its test streams in that group and writes its test event there, so a client that
//!   turned a log type on after the create sees the same proof as one that named it on the
//!   create;
//! * **a record a domain publishes is the JSON document the engine's own layout writes**: it
//!   names which log it is (`type`), the level, the `component` that stated it, the cluster
//!   and node it came from, the `message` that component stated, and the fields that log's
//!   records carry (`took`, `took_millis`, `source`, …) — so a consumer of the group reads a
//!   record's fields by name rather than parsing a sentence;
//! * **the records a group receives are the records of the log type its option names and no
//!   others**: a read goes to the search slow log, a write to the indexing slow log, a change
//!   to the indexes the cluster holds to the application log, and an index whose own
//!   threshold the work does not reach produces none at all.
//!
//! The rows differ along what those rules generalise over: which log type carries the work,
//! which operation produces its record, whether the index the work touches sets a threshold
//! the work reaches, and which group the record must land in — with a twin index at the
//! engine's documented disabled default standing beside the one at `0ms` in every round.
//!
//! Every wait is for a CONDITION and never for a span.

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

/// The group the domain's indexing slow log is published to.
const INDEX_GROUP: &str = "/aws/opensearch/turned-on/index-slow";

/// The group its search slow log is published to.
const SEARCH_GROUP: &str = "/aws/opensearch/turned-on/search-slow";

/// The group its application log is published to.
const APPLICATION_GROUP: &str = "/aws/opensearch/turned-on/application";

/// The domain the suite provisions.
const DOMAIN: &str = "turned-on-publishing";

/// The index whose slow-log thresholds every operation reaches.
const LOGGED: &str = "logged";

/// Its twin, at the engine's documented disabled default, which no operation reaches.
const QUIET: &str = "quiet";

/// The marker the written document carries, which the record of that write states as part of
/// the source it logged.
const MARKER: &str = "turned-on-marker";

/// The threshold every operation this suite performs reaches, and the engine's documented
/// default, which disables the level.
const REACHED: &str = "0ms";
const DISABLED: &str = "-1";

/// The settings a row writes, as the engine names them below `index.`.
const INDEX_THRESHOLD: &str = "index.indexing.slowlog.threshold.index.warn";
const SEARCH_THRESHOLD: &str = "index.search.slowlog.threshold.query.warn";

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
            &self.access_key_id,
            &self.secret_access_key,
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
/// it, written the way a client writes it — the grant scoped to the group's streams and
/// conditioned on the account and the domain that publishes. Answers the BARE group ARN, the
/// form an option names a destination by, read off the group rather than built here.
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
    let arn = described["logGroups"][0]["arn"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    assert!(
        status == 200 && arn.starts_with("arn:"),
        "setup DescribeLogGroups({name:?}): expected the group's arn, got {status} with \
         {described}"
    );
    let bare = arn.strip_suffix(":*").unwrap_or(&arn).to_string();
    let document = json!({
        "Version": "2012-10-17",
        "Statement": [{
            "Effect": "Allow",
            "Principal": { "Service": "es.amazonaws.com" },
            "Action": ["logs:CreateLogStream", "logs:PutLogEvents"],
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
            "policyName": format!("{name}-opensearch"),
            "policyDocument": document.to_string(),
            "resourceArn": arn,
        }),
    )
    .await;
    assert_eq!(
        status, 200,
        "setup PutResourcePolicy({name:?}): expected 200, got {status} with {answered}"
    );
    bare
}

/// Every message `FilterLogEvents` reports for the whole of `group`, paged to the end, with
/// the stream each was written to.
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

/// The records of `group` that are NOT the create-time or configure-time probe of a granted
/// destination, parsed as the documents the engine's layout writes them as.
///
/// The probe is the service's own proof of the wiring rather than one of the work a row did,
/// and it is excluded by the STREAM it is written to, so a record a row's own work delivered
/// is read however it is worded.
async fn records(router: &MultiServiceRouter, credential: &Credential, group: &str) -> Vec<Value> {
    use ::service_com_amazonaws_opensearch_amazonopensearchservice::state::log_probes::{
        CALLER_PROBE_STREAM, SERVICE_PROBE_STREAM,
    };
    delivered(router, credential, group)
        .await
        .into_iter()
        .filter(|(stream, _)| stream != CALLER_PROBE_STREAM && stream != SERVICE_PROBE_STREAM)
        .map(|(_, message)| {
            serde_json::from_str(&message).unwrap_or_else(|_| {
                panic!(
                    "case {group:?}: every record a domain publishes is a JSON document, got \
                     {message:?}"
                )
            })
        })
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

/// One row: the work a client does on the domain's own data plane, and the record it must
/// leave in one group and in no other.
struct Row {
    case: &'static str,
    method: &'static str,
    path: String,
    body: Option<Value>,
    status: u16,
    /// The group the record must land in, and the `type` the engine's layout gives that log —
    /// `None` for work no threshold of its index makes slow, which must leave every group as
    /// it was.
    delivered: Option<(&'static str, &'static str)>,
    /// `(field, value)` pairs the delivered record has to carry, and the substrings its
    /// `message` and `source` have to state.
    fields: Vec<(&'static str, &'static str)>,
    states: Vec<String>,
}

/// The table: the three log types a domain publishes, each carrying the work it is the log of,
/// beside the same work on an index whose threshold it does not reach.
fn rows() -> Vec<Row> {
    use ::service_com_amazonaws_opensearch_amazonopensearchservice::state::log_publishing::{
        RECORD_TYPE_APPLICATION, RECORD_TYPE_INDEX_SLOW, RECORD_TYPE_SEARCH_SLOW,
    };
    vec![
        Row {
            case: "a document written into the index whose threshold every write reaches",
            method: "PUT",
            path: format!("/{LOGGED}/_doc/marked?refresh=true"),
            body: Some(json!({ "marker": MARKER })),
            status: 201,
            delivered: Some((INDEX_GROUP, RECORD_TYPE_INDEX_SLOW)),
            fields: vec![("component", "i.i.s.index"), ("level", "WARN"), ("id", "marked")],
            states: vec![format!("[{LOGGED}]"), MARKER.to_string()],
        },
        Row {
            case: "the same write into the twin index at the engine's disabled default",
            method: "PUT",
            path: format!("/{QUIET}/_doc/marked?refresh=true"),
            body: Some(json!({ "marker": MARKER })),
            status: 201,
            delivered: None,
            fields: Vec::new(),
            states: Vec::new(),
        },
        Row {
            case: "a search of the index whose threshold every read reaches",
            method: "POST",
            path: format!("/{LOGGED}/_search"),
            body: Some(json!({ "query": { "match_all": {} } })),
            status: 200,
            delivered: Some((SEARCH_GROUP, RECORD_TYPE_SEARCH_SLOW)),
            fields: vec![("component", "i.s.s.query"), ("search_type", "QUERY_THEN_FETCH")],
            states: vec![format!("[{LOGGED}]")],
        },
        Row {
            case: "the same search of the twin index",
            method: "POST",
            path: format!("/{QUIET}/_search"),
            body: Some(json!({ "query": { "match_all": {} } })),
            status: 200,
            delivered: None,
            fields: Vec::new(),
            states: Vec::new(),
        },
        Row {
            case: "a change to the indexes the cluster holds, which its application log states",
            method: "PUT",
            path: format!("/{LOGGED}/_settings"),
            body: Some(json!({ "index.number_of_replicas": "0" })),
            status: 200,
            delivered: Some((APPLICATION_GROUP, RECORD_TYPE_APPLICATION)),
            fields: vec![("level", "INFO")],
            states: vec![format!("[{LOGGED}]"), "updating index settings".to_string()],
        },
    ]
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
async fn publishing_turned_on_by_an_update_delivers_each_log_type_to_its_own_group() {
    use ::service_com_amazonaws_opensearch_amazonopensearchservice::state::log_probes::{
        CALLER_PROBE_STREAM, PROBE_MESSAGE, SERVICE_PROBE_STREAM,
    };

    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = aws_emulator_router::build_router(engine);
    router.set_request_authentication(true);
    let credential = Credential::published();

    let index_arn = granted_group(&router, &credential, INDEX_GROUP).await;
    let search_arn = granted_group(&router, &credential, SEARCH_GROUP).await;
    let application_arn = granted_group(&router, &credential, APPLICATION_GROUP).await;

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
    assert!(
        reported["LogPublishingOptions"].is_null(),
        "case \"a domain created with no log publishing\": expected it to publish nothing, got \
         {}",
        reported["LogPublishingOptions"]
    );
    let endpoint = reported["Endpoint"]
        .as_str()
        .expect("the settled domain publishes an address")
        .to_string();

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
                "SEARCH_SLOW_LOGS": { "Enabled": true, "CloudWatchLogsLogGroupArn": search_arn },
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

    // The destinations the change configured hold the service's own proof of the wiring, in
    // the two streams it probes them through — the same proof a create's destinations hold.
    for (group, arn) in [
        (INDEX_GROUP, &index_arn),
        (SEARCH_GROUP, &search_arn),
        (APPLICATION_GROUP, &application_arn),
    ] {
        let events = delivered(&router, &credential, group).await;
        for stream in [CALLER_PROBE_STREAM, SERVICE_PROBE_STREAM] {
            assert!(
                events
                    .iter()
                    .any(|(written, message)| written == stream && message == PROBE_MESSAGE),
                "case \"the destination {arn} a change configured\": expected the service's test \
                 event in {stream}, got {events:?}"
            );
        }
    }

    // The echo every descriptor of the domain carries: each log type enabled against the bare
    // ARN the change named, and exactly those types.
    let reported = settled(&router, &credential, "the changed domain").await;
    for (log_type, arn) in [
        ("INDEX_SLOW_LOGS", &index_arn),
        ("SEARCH_SLOW_LOGS", &search_arn),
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
        Some(3),
        "case \"the echo of the enabled types\": expected exactly the three the change named, \
         got {}",
        reported["LogPublishingOptions"]
    );
    let (status, config) = opensearch(
        &router,
        &credential,
        "GET",
        &format!("{PREFIX}/opensearch/domain/{DOMAIN}/config"),
        None,
    )
    .await;
    assert_eq!(
        (
            status,
            config["DomainConfig"]["LogPublishingOptions"]["Status"]["State"].as_str(),
        ),
        (200, Some("Active")),
        "case \"the option's own state once the change has landed\": got {status} with {}",
        config["DomainConfig"]["LogPublishingOptions"]
    );

    // The indexes the rows work on: one setting a threshold every operation reaches, and its
    // twin at the engine's documented default, which disables the level.
    for (index, threshold) in [(LOGGED, REACHED), (QUIET, DISABLED)] {
        let (status, body) = dial(
            "an index created",
            &endpoint,
            &credential,
            "PUT",
            &format!("/{index}"),
            Some(json!({
                "settings": {
                    "number_of_shards": 1,
                    INDEX_THRESHOLD: threshold,
                    SEARCH_THRESHOLD: threshold,
                },
            })),
        )
        .await;
        assert_eq!(
            status, 200,
            "setup PUT /{index}: expected 200 from the published address, got {status} with \
             {body:?}"
        );
    }

    for row in rows() {
        let before: Vec<usize> = {
            let mut counts = Vec::new();
            for group in [INDEX_GROUP, SEARCH_GROUP, APPLICATION_GROUP] {
                counts.push(records(&router, &credential, group).await.len());
            }
            counts
        };
        let (status, body) = dial(
            row.case,
            &endpoint,
            &credential,
            row.method,
            &row.path,
            row.body.clone(),
        )
        .await;
        assert_eq!(
            status, row.status,
            "case {:?}: expected HTTP {} from the published address, got {status} with {body:?}",
            row.case, row.status
        );

        for (position, group) in [INDEX_GROUP, SEARCH_GROUP, APPLICATION_GROUP]
            .into_iter()
            .enumerate()
        {
            let after = records(&router, &credential, group).await;
            let produced = &after[before[position].min(after.len())..];
            let expected = row.delivered.filter(|(named, _)| *named == group);
            match expected {
                None => assert!(
                    produced.is_empty(),
                    "case {:?}: expected {group} to take no record, got {produced:?}",
                    row.case
                ),
                Some((_, record_type)) => {
                    assert_eq!(
                        produced.len(),
                        1,
                        "case {:?}: expected one record in {group}, got {produced:?}",
                        row.case
                    );
                    let record = &produced[0];
                    assert_eq!(
                        (
                            record["type"].as_str(),
                            record["cluster.name"].as_str(),
                            record["node.name"].as_str().is_some_and(|node| !node.is_empty()),
                        ),
                        (
                            Some(record_type),
                            Some(format!("{ACCOUNT}:{DOMAIN}").as_str()),
                            true,
                        ),
                        "case {:?}: expected the {record_type} record of this cluster, got \
                         {record}",
                        row.case
                    );
                    for (field, value) in &row.fields {
                        assert_eq!(
                            record[*field].as_str(),
                            Some(*value),
                            "case {:?}: expected {field} to be {value:?}, got {record}",
                            row.case
                        );
                    }
                    let rendered = record.to_string();
                    for stated in &row.states {
                        assert!(
                            rendered.contains(stated.as_str()),
                            "case {:?}: expected the record to state {stated:?}, got {record}",
                            row.case
                        );
                    }
                    // A slow-log record states how long the work took, which is the figure a
                    // reader of the group filters on; the application log states no duration
                    // for work it logs whatever it took.
                    let slow = record_type != ::service_com_amazonaws_opensearch_amazonopensearchservice::state::log_publishing::RECORD_TYPE_APPLICATION;
                    assert_eq!(
                        record["took_millis"].as_str().is_some() && record["took"].as_str().is_some(),
                        slow,
                        "case {:?}: expected took/took_millis on a slow-log record only, got \
                         {record}",
                        row.case
                    );
                }
            }
        }
    }

    // And the records are readable the way a consumer reads a group: by stream, and from the
    // head of one.
    let (status, streams) = logs(
        &router,
        &credential,
        "DescribeLogStreams",
        json!({ "logGroupName": INDEX_GROUP }),
    )
    .await;
    let stream = streams["logStreams"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|stream| stream["logStreamName"].as_str())
        .find(|name| *name != CALLER_PROBE_STREAM && *name != SERVICE_PROBE_STREAM)
        .unwrap_or_else(|| {
            panic!("case DescribeLogStreams: expected the node's own stream, got {streams}")
        })
        .to_string();
    assert_eq!(
        status, 200,
        "case DescribeLogStreams: expected 200, got {status} with {streams}"
    );
    let (status, read) = logs(
        &router,
        &credential,
        "GetLogEvents",
        json!({
            "logGroupName": INDEX_GROUP,
            "logStreamName": stream,
            "startFromHead": true,
        }),
    )
    .await;
    assert!(
        status == 200
            && read["events"]
                .as_array()
                .is_some_and(|events| !events.is_empty()),
        "case GetLogEvents({stream:?}): expected the node's own records, got {status} with {read}"
    );
}
