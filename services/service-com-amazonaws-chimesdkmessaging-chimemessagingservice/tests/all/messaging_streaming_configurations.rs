// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the DATA STREAMING configurations of an app instance:
//! `PutMessagingStreamingConfigurations`, `GetMessagingStreamingConfigurations` and
//! `DeleteMessagingStreamingConfigurations`.
//!
//! Every case drives real HTTP through the production router — restJson1 request on the
//! wire in, restJson1 response out — so nothing here can pass by reading a handler's Rust
//! types directly. The rules under test:
//!
//! * the three operations compute their answers from ONE persisted setting, held per app
//!   instance: what a `Put` wrote is what a `Get` reports, a later `Put` REPLACES the whole
//!   setting rather than adding to it, and a `Delete` leaves the app instance streaming
//!   under nothing;
//! * that setting is scoped to the `AppInstanceArn` the write named, so one app instance's
//!   configurations are never reported for another;
//! * an app instance that streams under nothing is reported with an EMPTY
//!   `StreamingConfigurations` list — the member is always on the 200 — and a `Get` changes
//!   nothing a later caller sees, nor does a `Delete` of an app instance that streams under
//!   nothing (which answers the modelled 204 all the same, because the operation models no
//!   absent-resource error);
//! * a `Put` the service refuses stores NOTHING: the app instance goes on streaming under
//!   whatever it streamed under before. Which GATE refuses what is part of the contract: a
//!   `DataType` outside the modelled `MessagingDataType` catalog breaks a MODELLED
//!   constraint, so the request boundary refuses it with `ValidationException` before the
//!   handler runs, while the rules the model cannot state — two configurations carrying the
//!   same `DataType`, a `ResourceArn` that does not name an Amazon Kinesis data stream in a
//!   Region — are the service's own, refused with the modelled `BadRequestException`; and
//! * an `AppInstanceArn` that satisfies the modelled `ChimeArn` pattern but names no app
//!   instance is refused on the INPUT by all three operations, with the sentence this
//!   service states for that member.
//!
//! The tables span what those rules generalise over rather than re-running one request:
//! every `MessagingDataType` value, one and two configurations (both ends of the modelled
//! `StreamingConfigurationList len 1..2`), both orders of a two-element list, both
//! separators a Kinesis stream ARN writes its name with, streams in another Region and
//! account, and six shapes of ARN that name no app instance.
//!
//! What Amazon Kinesis itself says about a stream — whether it is there, and whether it is
//! encrypted — is resolved through the in-process callback, so a router with this service
//! alone has nothing to ask and refuses nothing on it; that half of the rule is pinned by
//! `core/router/tests/all/chime_messaging_streaming_configurations_resolve_in_kinesis.rs`,
//! where Amazon Kinesis is mounted beside this service.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use service_com_amazonaws_chimesdkmessaging_chimemessagingservice::EmulatedService;
use smithy_server_runtime::MultiServiceRouter;

// The restJson1 label encoder this binary's other suites already state: one copy for the
// whole test target, so two suites cannot encode an ARN differently.
use super::channel_messaging::encode;

/// The app instance most cases set their configurations on.
const APP_INSTANCE: &str = "arn:aws:chime:us-east-1:111122223333:app-instance/ai1";
/// A second app instance, so a case can show the setting is scoped to one of them.
const OTHER_APP_INSTANCE: &str = "arn:aws:chime:us-east-1:111122223333:app-instance/ai2";

/// The `Message` an `AppInstanceArn` that names no app instance is refused with: fixed
/// text, with no value from the request in it. Stated here independently of the crate under
/// test.
const INVALID_APP_INSTANCE_ARN: &str =
    "An invalid App Instance ARN was supplied for the input parameter.";

/// Every value `MessagingDataType` accepts on the wire, from
/// `smithy_query(query="shape", shape="MessagingDataType")`.
const MESSAGING_DATA_TYPES: [&str; 2] = ["Channel", "ChannelMessage"];

/// A Kinesis data stream ARN of this account and Region, written with the `/` separator AWS
/// writes a stream name under.
fn kinesis_stream(name: &str) -> String {
    format!("arn:aws:kinesis:us-east-1:111122223333:stream/{name}")
}

/// One response, reduced to what the wire contract pins here: the status, the
/// `x-amzn-errortype` a restJson1 client resolves the error shape from, and the body.
#[derive(Debug)]
struct Reply {
    status: u16,
    error_type: String,
    body: Value,
}

impl Reply {
    /// The `Message` the error shape carries. A modelled error shape of this service names
    /// the member `Message`; the framework's own `ValidationException` names it `message`,
    /// so both spellings are read.
    fn message(&self) -> &str {
        self.body
            .get("Message")
            .or_else(|| self.body.get("message"))
            .and_then(Value::as_str)
            .unwrap_or("<no Message>")
    }

    /// The error SHAPE `x-amzn-errortype` names, stripped of the optional `namespace#`
    /// prefix and `:sdk-url` suffix the restJson1 protocol allows around it.
    fn error_shape(&self) -> &str {
        let shape = self
            .error_type
            .split('#')
            .next_back()
            .unwrap_or(&self.error_type);
        shape.split(':').next().unwrap_or(shape)
    }

    /// The `StreamingConfigurations` member as `(DataType, ResourceArn)` pairs, in the
    /// order the response reports them. Panics when the member is absent, which is itself
    /// part of the contract: it is always there on a 200.
    fn configurations(&self, case: &str) -> Vec<(String, String)> {
        let listed = self.body["StreamingConfigurations"]
            .as_array()
            .unwrap_or_else(|| {
                panic!(
                    "case {case:?}: the answer carries a StreamingConfigurations list, got {:?}",
                    self.body
                )
            });
        listed
            .iter()
            .map(|configuration| {
                (
                    configuration["DataType"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                    configuration["ResourceArn"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                )
            })
            .collect()
    }
}

/// The emulator under test: this one service mounted in the production router.
struct Emulator {
    router: MultiServiceRouter,
}

impl Emulator {
    fn new() -> Self {
        // ONE shared engine, exactly as `router/src/lib.rs` builds it, so every request in
        // a case observes the same store.
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        // Signature verification is the emulator's own concern and is exercised elsewhere;
        // these cases are about the service's behaviour.
        router
            .set_request_authentication(false)
            .register_service(EmulatedService::new(engine));
        Self { router }
    }

    async fn call(&self, method: &str, uri: &str, body: Option<&Value>) -> Reply {
        let bytes = match body {
            Some(value) => Bytes::from(serde_json::to_vec(value).expect("serialize the request")),
            None => Bytes::new(),
        };
        let request = http::Request::builder()
            .method(method)
            .uri(uri)
            .header("host", "messaging-chime.us-east-1.amazonaws.com")
            .header(
                "authorization",
                "AWS4-HMAC-SHA256 Credential=AKIDTEST/20260101/us-east-1/chime/aws4_request, \
                 SignedHeaders=host, Signature=0000",
            )
            .header("content-type", "application/json")
            .body(bytes)
            .expect("build the request");
        let response = self.router.dispatch(request).await;
        let status = response.status().as_u16();
        let error_type = response
            .headers()
            .get("x-amzn-errortype")
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string();
        let body = if response.body().is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(response.body()).unwrap_or(Value::Null)
        };
        Reply {
            status,
            error_type,
            body,
        }
    }

    /// The path all three operations address the setting of one app instance at.
    fn path(app_instance_arn: &str) -> String {
        format!(
            "/app-instances/{}/streaming-configurations",
            encode(app_instance_arn)
        )
    }

    async fn put(&self, app_instance_arn: &str, configurations: &Value) -> Reply {
        self.call(
            "PUT",
            &Self::path(app_instance_arn),
            Some(&json!({ "StreamingConfigurations": configurations })),
        )
        .await
    }

    async fn get(&self, app_instance_arn: &str) -> Reply {
        self.call("GET", &Self::path(app_instance_arn), None).await
    }

    async fn delete(&self, app_instance_arn: &str) -> Reply {
        self.call("DELETE", &Self::path(app_instance_arn), None).await
    }
}

/// One streaming configuration as the wire carries it.
fn configuration(data_type: &str, resource_arn: &str) -> Value {
    json!({ "DataType": data_type, "ResourceArn": resource_arn })
}

/// The pairs a list of `(DataType, ResourceArn)` rows is read back as.
fn expected(rows: &[(&str, String)]) -> Vec<(String, String)> {
    rows.iter()
        .map(|(data_type, resource_arn)| ((*data_type).to_string(), resource_arn.clone()))
        .collect()
}

#[tokio::test]
async fn a_put_is_the_setting_every_later_read_of_that_app_instance_reports() {
    // (case, the configurations the Put declares)
    let cases: Vec<(&str, Vec<(&str, String)>)> = vec![
        (
            "one configuration, DataType Channel",
            vec![("Channel", kinesis_stream("channel-data"))],
        ),
        (
            "one configuration, DataType ChannelMessage",
            vec![("ChannelMessage", kinesis_stream("message-data"))],
        ),
        (
            "both data types, the modelled maximum of two",
            vec![
                ("Channel", kinesis_stream("channel-data")),
                ("ChannelMessage", kinesis_stream("message-data")),
            ],
        ),
        (
            "both data types in the other order",
            vec![
                ("ChannelMessage", kinesis_stream("message-data")),
                ("Channel", kinesis_stream("channel-data")),
            ],
        ),
        (
            "both data types streaming to ONE stream",
            vec![
                ("Channel", kinesis_stream("all-data")),
                ("ChannelMessage", kinesis_stream("all-data")),
            ],
        ),
        (
            "a stream whose ARN carries the colon separator",
            vec![(
                "Channel",
                "arn:aws:kinesis:us-east-1:111122223333:stream:colon-named".to_string(),
            )],
        ),
        (
            "a stream in another Region and account",
            vec![(
                "ChannelMessage",
                "arn:aws:kinesis:ap-southeast-2:444455556666:stream/elsewhere".to_string(),
            )],
        ),
        (
            "a stream whose name carries dots and dashes",
            vec![("Channel", kinesis_stream("chime.messaging-data_1"))],
        ),
    ];

    for (case, rows) in cases {
        let emulator = Emulator::new();
        let declared: Vec<Value> = rows
            .iter()
            .map(|(data_type, resource_arn)| configuration(data_type, resource_arn))
            .collect();

        let put = emulator.put(APP_INSTANCE, &json!(declared)).await;
        assert_eq!(
            put.status, 200,
            "case {case:?}: PutMessagingStreamingConfigurations must answer 200, got {} {:?}",
            put.status, put.body
        );
        let wanted = expected(&rows);
        let answered = put.configurations(case);
        assert_eq!(
            answered, wanted,
            "case {case:?}: the Put must answer with the configurations it stored, expected \
             {wanted:?}, got {answered:?}"
        );

        // The reader computes its answer from that same stored setting, and twice in a row
        // reports the same thing: reading changes nothing a later caller sees.
        for look in 1..=2 {
            let got = emulator.get(APP_INSTANCE).await;
            assert_eq!(
                got.status, 200,
                "case {case:?}: GetMessagingStreamingConfigurations (read {look}) must answer \
                 200, got {} {:?}",
                got.status, got.body
            );
            let reported = got.configurations(case);
            assert_eq!(
                reported, wanted,
                "case {case:?}: read {look} must report the stored configurations, expected \
                 {wanted:?}, got {reported:?}"
            );
        }

        // The setting belongs to the app instance the write named, and to no other.
        let other = emulator.get(OTHER_APP_INSTANCE).await;
        assert_eq!(
            other.status, 200,
            "case {case:?}: a Get of another app instance must answer 200, got {} {:?}",
            other.status, other.body
        );
        let others = other.configurations(case);
        assert!(
            others.is_empty(),
            "case {case:?}: another app instance must stream under nothing, got {others:?}"
        );

        // And the delete removes exactly it.
        let deleted = emulator.delete(APP_INSTANCE).await;
        assert_eq!(
            deleted.status, 204,
            "case {case:?}: DeleteMessagingStreamingConfigurations must answer 204, got {} {:?}",
            deleted.status, deleted.body
        );
        let after = emulator.get(APP_INSTANCE).await;
        let remaining = after.configurations(case);
        assert!(
            remaining.is_empty(),
            "case {case:?}: after the delete the app instance must stream under nothing, got \
             {remaining:?}"
        );
    }
}

#[tokio::test]
async fn an_app_instance_that_streams_under_nothing_reports_an_empty_list() {
    // (case, what has happened to that app instance's setting before the read)
    let cases = [
        "never written",
        "deleted before it was ever written",
        "written and then deleted",
    ];
    for case in cases {
        let emulator = Emulator::new();
        match case {
            "deleted before it was ever written" => {
                let deleted = emulator.delete(APP_INSTANCE).await;
                assert_eq!(
                    deleted.status, 204,
                    "case {case:?}: a delete of an app instance that streams under nothing must \
                     answer 204, got {} {:?}",
                    deleted.status, deleted.body
                );
            }
            "written and then deleted" => {
                emulator
                    .put(
                        APP_INSTANCE,
                        &json!([configuration("Channel", &kinesis_stream("transient"))]),
                    )
                    .await;
                emulator.delete(APP_INSTANCE).await;
            }
            _ => {}
        }

        let got = emulator.get(APP_INSTANCE).await;
        assert_eq!(
            got.status, 200,
            "case {case:?}: the read must answer 200, got {} {:?}",
            got.status, got.body
        );
        assert_eq!(
            got.body["StreamingConfigurations"],
            json!([]),
            "case {case:?}: the member must be present and empty, got {:?}",
            got.body
        );
    }
}

/// One configuration as a case declares it: the `DataType` and the `ResourceArn` it names.
type Row = (&'static str, String);

#[tokio::test]
async fn a_later_put_replaces_the_whole_setting() {
    // (case, the first Put's configurations, the second Put's configurations)
    let cases: Vec<(&str, Vec<Row>, Vec<Row>)> = vec![
        (
            "one configuration replaced by the other data type",
            vec![("Channel", kinesis_stream("first"))],
            vec![("ChannelMessage", kinesis_stream("second"))],
        ),
        (
            "one configuration repointed at another stream",
            vec![("Channel", kinesis_stream("first"))],
            vec![("Channel", kinesis_stream("second"))],
        ),
        (
            "two configurations narrowed to one",
            vec![
                ("Channel", kinesis_stream("first")),
                ("ChannelMessage", kinesis_stream("second")),
            ],
            vec![("Channel", kinesis_stream("third"))],
        ),
        (
            "one configuration widened to two",
            vec![("ChannelMessage", kinesis_stream("first"))],
            vec![
                ("Channel", kinesis_stream("second")),
                ("ChannelMessage", kinesis_stream("third")),
            ],
        ),
    ];

    for (case, first, second) in cases {
        let emulator = Emulator::new();
        for rows in [&first, &second] {
            let declared: Vec<Value> = rows
                .iter()
                .map(|(data_type, resource_arn)| configuration(data_type, resource_arn))
                .collect();
            let put = emulator.put(APP_INSTANCE, &json!(declared)).await;
            assert_eq!(
                put.status, 200,
                "case {case:?}: the Put must answer 200, got {} {:?}",
                put.status, put.body
            );
        }
        let wanted = expected(&second);
        let reported = emulator.get(APP_INSTANCE).await.configurations(case);
        assert_eq!(
            reported, wanted,
            "case {case:?}: the later Put must be the whole setting, expected {wanted:?}, got \
             {reported:?}"
        );
    }
}

#[tokio::test]
async fn a_refused_put_leaves_the_setting_it_would_have_replaced() {
    // (case, the configurations the refused Put declares, the error SHAPE that refusal
    // names — `ValidationException` where a MODELLED constraint is what the value breaks,
    // so the request boundary refuses it, and the modelled `BadRequestException` where the
    // rule is the service's own)
    let cases: Vec<(&str, Vec<Value>, &str)> = vec![
        (
            "a DataType outside the modelled catalog",
            vec![configuration("Message", &kinesis_stream("target"))],
            "ValidationException",
        ),
        (
            "a DataType differing from a catalog value only in case",
            vec![configuration("CHANNEL", &kinesis_stream("target"))],
            "ValidationException",
        ),
        (
            "an empty DataType",
            vec![configuration("", &kinesis_stream("target"))],
            "ValidationException",
        ),
        (
            "the same DataType twice",
            vec![
                configuration("Channel", &kinesis_stream("one")),
                configuration("Channel", &kinesis_stream("two")),
            ],
            "BadRequestException",
        ),
        (
            "a ResourceArn naming another vendor's stream",
            vec![configuration(
                "Channel",
                "arn:aws:firehose:us-east-1:111122223333:deliverystream/target",
            )],
            "BadRequestException",
        ),
        (
            "a ResourceArn naming another Kinesis resource type",
            vec![configuration(
                "Channel",
                "arn:aws:kinesis:us-east-1:111122223333:consumer/target/1",
            )],
            "BadRequestException",
        ),
        (
            "a ResourceArn naming no Region",
            vec![configuration(
                "ChannelMessage",
                "arn:aws:kinesis::111122223333:stream/target",
            )],
            "BadRequestException",
        ),
        (
            "a ResourceArn whose Region field is not a Region label",
            vec![configuration(
                "Channel",
                "arn:aws:kinesis:us-east-1/evil:111122223333:stream/target",
            )],
            "ValidationException",
        ),
        (
            "a second configuration the service refuses, after an acceptable one",
            vec![
                configuration("Channel", &kinesis_stream("one")),
                configuration("ChannelMessage", "arn:aws:s3:::a-bucket"),
            ],
            "BadRequestException",
        ),
    ];

    // The setting every case starts from, so a refusal has something to leave in place.
    let held: Vec<(&str, String)> = vec![("ChannelMessage", kinesis_stream("already-streaming"))];
    for (case, declared, shape) in cases {
        let emulator = Emulator::new();
        let before: Vec<Value> = held
            .iter()
            .map(|(data_type, resource_arn)| configuration(data_type, resource_arn))
            .collect();
        let stored = emulator.put(APP_INSTANCE, &json!(before)).await;
        assert_eq!(
            stored.status, 200,
            "case {case:?}: the setting to be left in place must store, got {} {:?}",
            stored.status, stored.body
        );

        let refused = emulator.put(APP_INSTANCE, &json!(declared)).await;
        assert_eq!(
            refused.status, 400,
            "case {case:?}: the Put must be refused with 400, got {} {:?}",
            refused.status, refused.body
        );
        assert_eq!(
            refused.error_shape(),
            shape,
            "case {case:?}: the refusal must name {shape}, got {:?} {:?}",
            refused.error_type,
            refused.body
        );
        if shape == "BadRequestException" {
            assert_eq!(
                refused.body["Code"],
                json!("BadRequest"),
                "case {case:?}: a refusal of this service's own names the modelled Code \
                 BadRequest, got {:?}",
                refused.body
            );
        }

        let wanted = expected(&held);
        let reported = emulator.get(APP_INSTANCE).await.configurations(case);
        assert_eq!(
            reported, wanted,
            "case {case:?}: the refused Put must store nothing, expected the app instance to go \
             on streaming under {wanted:?}, got {reported:?}"
        );
    }
}

#[tokio::test]
async fn every_operation_refuses_an_arn_that_names_no_app_instance() {
    // Six shapes of value inside the modelled `ChimeArn` pattern that name no app
    // instance: this service's own child resources, the identity children of an app
    // instance, another vendor's ARN, and an app-instance path with no id under it.
    let unresolvable = [
        (
            "a channel of an app instance",
            "arn:aws:chime:us-east-1:111122223333:app-instance/ai1/channel/c1",
        ),
        (
            "a channel flow of an app instance",
            "arn:aws:chime:us-east-1:111122223333:app-instance/ai1/channel-flow/f1",
        ),
        (
            "an app instance user",
            "arn:aws:chime:us-east-1:111122223333:app-instance/ai1/user/alice",
        ),
        (
            "an app-instance path with no id",
            "arn:aws:chime:us-east-1:111122223333:app-instance/",
        ),
        (
            "another vendor's resource",
            "arn:aws:kinesis:us-east-1:111122223333:stream/not-an-app-instance",
        ),
        (
            "another Chime resource type",
            "arn:aws:chime:us-east-1:111122223333:vc/abcdefghijklmnopqrstu",
        ),
    ];

    let emulator = Emulator::new();
    let body = json!([configuration("Channel", &kinesis_stream("target"))]);
    for (case, arn) in unresolvable {
        let answers = [
            ("GetMessagingStreamingConfigurations", emulator.get(arn).await),
            (
                "PutMessagingStreamingConfigurations",
                emulator.put(arn, &body).await,
            ),
            (
                "DeleteMessagingStreamingConfigurations",
                emulator.delete(arn).await,
            ),
        ];
        for (operation, reply) in answers {
            assert_eq!(
                reply.status, 400,
                "case {case:?}: {operation} must refuse it with 400, got {} {:?}",
                reply.status, reply.body
            );
            assert_eq!(
                reply.message(),
                INVALID_APP_INSTANCE_ARN,
                "case {case:?}: {operation} must state the app-instance sentence, got {:?}",
                reply.message()
            );
            assert_eq!(
                reply.error_shape(),
                "BadRequestException",
                "case {case:?}: {operation} must name the modelled BadRequestException, got {:?}",
                reply.error_type
            );
        }
    }

    // Nothing was stored for any of them: the app instance that DOES resolve is untouched.
    let got = emulator.get(APP_INSTANCE).await;
    assert_eq!(
        got.body["StreamingConfigurations"],
        json!([]),
        "a refused write must store nothing, got {:?}",
        got.body
    );
}

#[tokio::test]
async fn each_data_type_can_be_the_only_one_an_app_instance_streams() {
    // The catalog is walked here rather than spot-checked: every value the modelled enum
    // declares has to be storable on its own.
    for data_type in MESSAGING_DATA_TYPES {
        let emulator = Emulator::new();
        let resource_arn = kinesis_stream("per-type");
        let put = emulator
            .put(
                APP_INSTANCE,
                &json!([configuration(data_type, &resource_arn)]),
            )
            .await;
        assert_eq!(
            put.status, 200,
            "case {data_type:?}: the Put must answer 200, got {} {:?}",
            put.status, put.body
        );
        let reported = emulator.get(APP_INSTANCE).await.configurations(data_type);
        assert_eq!(
            reported,
            vec![(data_type.to_string(), resource_arn)],
            "case {data_type:?}: the read must report that one configuration, got {reported:?}"
        );
    }
}
