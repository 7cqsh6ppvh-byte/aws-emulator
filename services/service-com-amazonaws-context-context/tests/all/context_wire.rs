// SPDX-License-Identifier: CC0-1.0

//! The rpcv2Cbor request/response harness the AWS Context suites drive the service
//! with.
//!
//! One copy, so two suites cannot drift apart over how a request reaches the
//! service, how a success is decoded, how a refusal's code and message are read, or
//! what ARN a resource of this account carries. A suite adds only the cases that are
//! its own.

use std::sync::Arc;

use aws_smithy_schema::codec::{Codec, FinishSerializer};
use aws_smithy_schema::serde::{SerializableStruct, ShapeSerializer};
use aws_smithy_schema::Schema;
use aws_smithy_schema_server::{CborCodec, DeserializableStruct};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_context_context as context;

use context::ops::types::{
    ConnectionMapping, CreateConnectionInput, CreateConnectionOutput, DataSourceLocation,
    DataSourceReference, GetAgentContextInput, GetAgentContextOutput, IngestionConfig,
    ListAgentContextsInput, ListAgentContextsOutput, OntologyMapping,
    CREATE_CONNECTION_INPUT_SCHEMA, GET_AGENT_CONTEXT_INPUT_SCHEMA,
    LIST_AGENT_CONTEXTS_INPUT_SCHEMA,
};

/// The region every call below is signed for, which the handlers record on the
/// resources they create — so a read is expected to report it back.
pub const REGION: &str = "us-west-2";

/// The account id every emulated ARN carries (`engine::emulator_account_id`).
pub const ACCOUNT: &str = "000000000000";

/// The first path segment of this service's rpcv2Cbor surface, built from the
/// service shape's LOCAL name (`smithy_query(query="service_info")` reports
/// `Context`).
const RPC_SERVICE: &str = "Context";

/// A role ARN satisfying `RoleArn`'s modelled pattern, which `IngestionConfig`
/// requires.
pub const INGESTION_ROLE_ARN: &str = "arn:aws:iam::000000000000:role/ContextIngestion";

/// An AWS Glue Data Catalog ARN, for the `dataSource.location` of a
/// `GLUE_DATA_CATALOG` connection.
pub const GLUE_CATALOG_ARN: &str = "arn:aws:glue:us-west-2:000000000000:catalog";

/// An ontology id satisfying `OntologyMapping.ontologyId`'s pattern. A connection
/// mapping needs at least one (`ontologyMappings` is `@required` with
/// `@length(1..10)`).
pub const ONTOLOGY_ID: &str = "ont-sales";

/// One emulator: one shared engine behind the router every call below goes through,
/// which is also what applies the modelled input constraints before a handler runs.
pub struct Wire {
    router: MultiServiceRouter,
}

impl Wire {
    pub fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(context::EmulatedService::new(engine));
        Self { router }
    }

    /// Dispatch one rpcv2Cbor request the way the emulator does, and return its
    /// status and body bytes.
    pub async fn call<I: SerializableStruct>(
        &self,
        operation: &str,
        input_schema: &Schema,
        input: &I,
    ) -> (u16, bytes::Bytes) {
        let codec = CborCodec::default();
        let mut serializer = codec.create_serializer();
        serializer
            .write_struct(input_schema, input)
            .expect("the input shape serializes");
        let request = http::Request::builder()
            .method("POST")
            .uri(format!("/service/{RPC_SERVICE}/operation/{operation}"))
            .header("content-type", "application/cbor")
            .header("smithy-protocol", "rpc-v2-cbor")
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDEMULATOR/20260101/{REGION}/context/\
                     aws4_request, SignedHeaders=host, Signature=emulator"
                ),
            )
            .body(bytes::Bytes::from(serializer.finish()))
            .expect("a well-formed rpcv2Cbor request");
        let response = self.router.dispatch(request).await;
        (response.status().as_u16(), response.body().clone())
    }

    /// Require that `operation` SERVES `input` with `expected_status`, and decode its
    /// output.
    pub async fn served<I: SerializableStruct, O: DeserializableStruct>(
        &self,
        case: &str,
        operation: &str,
        input_schema: &Schema,
        input: &I,
        expected_status: u16,
    ) -> O {
        let (status, body) = self.call(operation, input_schema, input).await;
        assert_eq!(
            status, expected_status,
            "case {case:?}: expected {operation} to answer {expected_status}, got {status}: {:?}",
            String::from_utf8_lossy(&body)
        );
        let codec = CborCodec::default();
        let mut deserializer = codec.create_deserializer(&body);
        O::deserialize(&mut deserializer)
            .unwrap_or_else(|error| panic!("case {case:?}: {operation}'s output: {error}"))
    }

    /// Require that `operation` REFUSES `input`, and return the status, error code
    /// and message it stated.
    pub async fn refused<I: SerializableStruct>(
        &self,
        case: &str,
        operation: &str,
        input_schema: &Schema,
        input: &I,
    ) -> (u16, String, String) {
        let (status, body) = self.call(operation, input_schema, input).await;
        assert!(
            status >= 400,
            "case {case:?}: expected {operation} to refuse the request, got {status}: {:?}",
            String::from_utf8_lossy(&body)
        );
        let (code, message) = error_envelope(case, &body);
        (status, code, message)
    }

    /// A connection this account holds, created over the same wire: the happy path
    /// every agent-context case starts from.
    pub async fn create_connection(&self, case: &str, name: &str) -> CreateConnectionOutput {
        self.served(
            case,
            "CreateConnection",
            CREATE_CONNECTION_INPUT_SCHEMA,
            &glue_connection_input(name),
            201,
        )
        .await
    }

    /// `GetAgentContext` on `identifier`, which must be served: the read every suite
    /// proves a write through.
    pub async fn get_agent_context(&self, case: &str, identifier: &str) -> GetAgentContextOutput {
        self.served(
            case,
            "GetAgentContext",
            GET_AGENT_CONTEXT_INPUT_SCHEMA,
            &GetAgentContextInput {
                agent_context_id: identifier.to_string(),
            },
            200,
        )
        .await
    }

    /// One `ListAgentContexts` page, which must be served.
    pub async fn list_agent_contexts(
        &self,
        case: &str,
        max_results: Option<i32>,
        next_token: Option<String>,
    ) -> ListAgentContextsOutput {
        self.served(
            case,
            "ListAgentContexts",
            LIST_AGENT_CONTEXTS_INPUT_SCHEMA,
            &ListAgentContextsInput {
                max_results,
                next_token,
            },
            200,
        )
        .await
    }
}

/// A `CreateConnection` request for a `GLUE_DATA_CATALOG` source: the smallest
/// well-formed one, with only the two `@required` members beyond the name.
pub fn glue_connection_input(name: &str) -> CreateConnectionInput {
    CreateConnectionInput {
        name: name.to_string(),
        data_source: DataSourceReference {
            r#type: "GLUE_DATA_CATALOG".to_string(),
            location: DataSourceLocation {
                arn: GLUE_CATALOG_ARN.to_string(),
            },
        },
        ingestion_config: IngestionConfig {
            role_arn: INGESTION_ROLE_ARN.to_string(),
        },
        ..Default::default()
    }
}

/// One well-formed `ConnectionMapping` over `connection_id`.
pub fn mapping(connection_id: &str) -> ConnectionMapping {
    ConnectionMapping {
        connection_id: connection_id.to_string(),
        ontology_mappings: vec![OntologyMapping {
            ontology_id: ONTOLOGY_ID.to_string(),
        }],
        ..Default::default()
    }
}

/// The ARN an agent context of this account carries.
pub fn expected_agent_context_arn(id: &str) -> String {
    format!("arn:aws:context:{REGION}:{ACCOUNT}:agent-context/{id}")
}

/// The ARN a connection of this account carries.
pub fn expected_connection_arn(id: &str) -> String {
    format!("arn:aws:context:{REGION}:{ACCOUNT}:connection/{id}")
}

/// The epoch-seconds value of a modelled `Timestamp` the wire carried.
pub fn seconds(at: ::aws_smithy_types::DateTime) -> f64 {
    at.as_secs_f64()
}

/// The `__type` and `message` of an rpcv2Cbor error envelope, decoded as CBOR
/// rather than scanned as text, so the message asserted on is the WHOLE message.
///
/// An envelope arrives written either with its member count or indefinitely,
/// terminated by a break, and a member a suite does not read is skipped whatever it
/// carries — both are valid CBOR and an encoder picks.
pub fn error_envelope(case: &str, body: &[u8]) -> (String, String) {
    let mut decoder = aws_smithy_cbor::Decoder::new(body);
    let declared = decoder.map().unwrap_or_else(|error| {
        panic!("case {case:?}: the error envelope is not a CBOR map: {error}")
    });
    let mut code = None;
    let mut message = None;
    let mut read = 0_u64;
    while !at_end(&mut decoder, declared, read, case) {
        let key = decoder
            .str()
            .unwrap_or_else(|error| panic!("case {case:?}: an envelope key is not text: {error}"))
            .into_owned();
        let datatype = decoder.datatype().unwrap_or_else(|error| {
            panic!("case {case:?}: the envelope ends at the value of {key:?}: {error}")
        });
        if matches!(
            datatype,
            ::aws_smithy_cbor::data::Type::String | ::aws_smithy_cbor::data::Type::StringIndef
        ) {
            let value = decoder
                .str()
                .unwrap_or_else(|error| {
                    panic!("case {case:?}: the value of {key:?} does not read: {error}")
                })
                .into_owned();
            match key.as_str() {
                "__type" => code = Some(value),
                "message" => message = Some(value),
                _ => {}
            }
        } else {
            decoder.skip().unwrap_or_else(|error| {
                panic!("case {case:?}: the value of {key:?} does not read: {error}")
            });
        }
        read += 1;
    }
    (
        code.unwrap_or_else(|| panic!("case {case:?}: the envelope names no error type"))
            .rsplit('#')
            .next()
            .unwrap_or_default()
            .to_string(),
        message.unwrap_or_else(|| panic!("case {case:?}: the envelope carries no message")),
    )
}

/// Whether a map that declared `declared` members (or none, for an indefinite one)
/// ends here, `read` members in.
fn at_end(
    decoder: &mut aws_smithy_cbor::Decoder<'_>,
    declared: Option<u64>,
    read: u64,
    case: &str,
) -> bool {
    match declared {
        Some(members) => read >= members,
        None => matches!(
            decoder.datatype().unwrap_or_else(|error| panic!(
                "case {case:?}: the envelope ends mid-member: {error}"
            )),
            ::aws_smithy_cbor::data::Type::Break
        ),
    }
}
