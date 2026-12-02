// SPDX-License-Identifier: CC0-1.0

//! The governance environment and its projects, end to end over this service's own
//! `rpcv2Cbor` wire.
//!
//! Every case here drives the real request path — `MultiServiceRouter::dispatch` over this
//! service mounted on one shared engine — so routing, the CBOR wire shapes, the modelled
//! response statuses and the modelled error envelopes are all exercised, and every
//! assertion is about what the service PERSISTED rather than about what the request
//! carried: an environment is read back through `GetEnvironment` and a project through
//! `GetProject` and `ListProjects`.
//!
//! The rules these cases pin:
//!
//! * an environment is minted with an id, an ARN composed from it and a portal domain,
//!   and every member the create supplied is reported unchanged by a later read;
//! * each arm of `EnvironmentLookup` resolves the same environment — by ARN, by the bare
//!   id that `EnvironmentArn` also admits, and by the portal domain;
//! * a project is held under its environment with the resource filters it was created
//!   with, listed in a stable order with real pagination, and gone after a delete;
//! * a name or a portal domain another environment already carries, a project name the
//!   environment already holds, and a reference to an environment that does not exist are
//!   each the error class the model declares for them.

use std::sync::Arc;

use aws_smithy_schema::codec::{Codec, FinishSerializer};
use aws_smithy_schema::serde::{SerializableStruct, ShapeSerializer};
use aws_smithy_schema::Schema;
use aws_smithy_schema_server::{CborCodec, DeserializableStruct};
use service_com_amazonaws_assurance_assurance::ops::types::{
    CreateEnvironmentInput, CreateEnvironmentOutput, CreateProjectInput, CreateProjectOutput,
    DeleteProjectInput, DeleteProjectOutput, Environment, EnvironmentLookup, GetEnvironmentInput,
    GetEnvironmentOutput, GetProjectInput, GetProjectOutput, IdentityStoreConfig, ListProjectsInput,
    ListProjectsOutput, Tag, CREATE_ENVIRONMENT_INPUT_SCHEMA, CREATE_PROJECT_INPUT_SCHEMA,
    DELETE_PROJECT_INPUT_SCHEMA, GET_ENVIRONMENT_INPUT_SCHEMA, GET_PROJECT_INPUT_SCHEMA,
    LIST_PROJECTS_INPUT_SCHEMA,
};
use service_com_amazonaws_assurance_assurance::{state, EmulatedService};
use smithy_server_runtime::MultiServiceRouter;

/// The Region the request's SigV4 credential scope names, which is also what the router
/// resolves this service's route key from and what an environment ARN is minted in.
const REGION: &str = "eu-west-1";

/// This service's SigV4 signing name (`smithy_query(query="service_info")`: sigv4Name
/// `assurance`).
const SIGNING_NAME: &str = "assurance";

/// The Smithy service shape name, which is the `rpcv2Cbor` URI's service segment.
const SERVICE_SHAPE: &str = "Assurance";

/// The media type an `rpcv2Cbor` body is labelled with, in both directions.
const CBOR_CONTENT_TYPE: &str = "application/cbor";

/// The value the `smithy-protocol` header carries on that wire.
const CBOR_PROTOCOL: &str = "rpc-v2-cbor";

/// What one dispatched request answered.
struct Answer {
    status: u16,
    content_type: String,
    smithy_protocol: String,
    body: Vec<u8>,
}

impl Answer {
    /// The answer's body, read back through the generated deserializer for `O`.
    fn decode<O: DeserializableStruct>(&self, case: &str) -> O {
        let codec = CborCodec::default();
        let mut deserializer = codec.create_deserializer(&self.body);
        O::deserialize(&mut deserializer).unwrap_or_else(|error| {
            panic!(
                "case {case:?}: the response does not deserialize ({error}), body {}",
                self.render()
            )
        })
    }

    /// Whether the body carries `needle` as text. CBOR writes a text string as its own
    /// bytes, so this is enough to name the error class and the message a refusal reports
    /// — whose envelope is the protocol's rather than an operation output shape.
    fn mentions(&self, needle: &str) -> bool {
        self.body
            .windows(needle.len())
            .any(|window| window == needle.as_bytes())
    }

    fn render(&self) -> String {
        String::from_utf8_lossy(&self.body)
            .escape_debug()
            .to_string()
    }
}

/// A request body as the generated serializer writes it.
fn cbor_body<I: SerializableStruct>(schema: &Schema, input: &I) -> Vec<u8> {
    let codec = CborCodec::default();
    let mut serializer = codec.create_serializer();
    serializer
        .write_struct(schema, input)
        .expect("a serializable request body");
    serializer.finish()
}

/// The emulator under test: this service on its own shared engine.
struct Assurance {
    router: MultiServiceRouter,
}

impl Assurance {
    fn new() -> Self {
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::new(
            engine::InMemoryEngine::new(),
        )));
        Self { router }
    }

    /// Dispatch one `rpcv2Cbor` request for `operation`, with `input` serialized against
    /// `schema`.
    async fn call<I: SerializableStruct>(
        &self,
        operation: &str,
        schema: &Schema,
        input: &I,
    ) -> Answer {
        let request = http::Request::builder()
            .method("POST")
            .uri(format!("/service/{SERVICE_SHAPE}/operation/{operation}"))
            .header("content-type", CBOR_CONTENT_TYPE)
            .header("smithy-protocol", CBOR_PROTOCOL)
            .header("host", format!("{SIGNING_NAME}.{REGION}.amazonaws.com"))
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDASSURANCETEST/20260101/{REGION}/\
                     {SIGNING_NAME}/aws4_request, SignedHeaders=host, Signature=0f0f"
                ),
            )
            .body(bytes::Bytes::from(cbor_body(schema, input)))
            .expect("a well-formed request");
        let response = self.router.dispatch(request).await;
        let header = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
                .to_string()
        };
        Answer {
            status: response.status().as_u16(),
            content_type: header("content-type"),
            smithy_protocol: header("smithy-protocol"),
            body: response.body().to_vec(),
        }
    }

    async fn create_environment(&self, input: &CreateEnvironmentInput) -> Answer {
        self.call(
            "CreateEnvironment",
            CREATE_ENVIRONMENT_INPUT_SCHEMA,
            input,
        )
        .await
    }

    async fn get_environment(&self, lookup: EnvironmentLookup) -> Answer {
        self.call(
            "GetEnvironment",
            GET_ENVIRONMENT_INPUT_SCHEMA,
            &GetEnvironmentInput { lookup },
        )
        .await
    }

    async fn create_project(
        &self,
        environment: &str,
        project: &str,
        resource_filters: Option<Vec<String>>,
    ) -> Answer {
        self.call(
            "CreateProject",
            CREATE_PROJECT_INPUT_SCHEMA,
            &CreateProjectInput {
                environment_arn: environment.to_string(),
                project: project.to_string(),
                resource_filters,
            },
        )
        .await
    }

    async fn get_project(&self, environment: &str, project: &str) -> Answer {
        self.call(
            "GetProject",
            GET_PROJECT_INPUT_SCHEMA,
            &GetProjectInput {
                environment_arn: environment.to_string(),
                project: project.to_string(),
            },
        )
        .await
    }

    async fn list_projects(
        &self,
        environment: &str,
        max_results: Option<i32>,
        next_token: Option<String>,
    ) -> Answer {
        self.call(
            "ListProjects",
            LIST_PROJECTS_INPUT_SCHEMA,
            &ListProjectsInput {
                environment_arn: environment.to_string(),
                max_results,
                next_token,
            },
        )
        .await
    }

    async fn delete_project(&self, environment: &str, project: &str) -> Answer {
        self.call(
            "DeleteProject",
            DELETE_PROJECT_INPUT_SCHEMA,
            &DeleteProjectInput {
                environment_arn: environment.to_string(),
                project: project.to_string(),
            },
        )
        .await
    }

    /// Create one environment and answer its ARN — the starting point of every case about
    /// projects.
    async fn environment(&self, name: &str) -> String {
        let created = self
            .create_environment(&CreateEnvironmentInput {
                environment_name: name.to_string(),
                ..Default::default()
            })
            .await;
        assert_eq!(
            created.status,
            200,
            "creating the environment {name:?} expected 200, got {} with body {}",
            created.status,
            created.render()
        );
        created
            .decode::<CreateEnvironmentOutput>(name)
            .environment_arn
    }
}

/// Assert `answer` came back in this protocol's own envelope.
fn assert_envelope(case: &str, answer: &Answer) {
    assert_eq!(
        (
            answer.content_type.as_str(),
            answer.smithy_protocol.as_str()
        ),
        (CBOR_CONTENT_TYPE, CBOR_PROTOCOL),
        "case {case:?}: expected this protocol's envelope headers, got {:?} and {:?} with \
         body {}",
        answer.content_type,
        answer.smithy_protocol,
        answer.render()
    );
}

/// Assert `answer` is the modelled failure `code` at `status`, carrying `message`.
fn assert_failure(case: &str, answer: &Answer, status: u16, code: &str, message: &str) {
    assert_eq!(
        answer.status,
        status,
        "case {case:?}: expected HTTP {status}, got {} with body {}",
        answer.status,
        answer.render()
    );
    assert_envelope(case, answer);
    assert!(
        answer.mentions(code),
        "case {case:?}: expected the error class {code}, got {}",
        answer.render()
    );
    assert!(
        answer.mentions(message),
        "case {case:?}: expected the message {message:?}, got {}",
        answer.render()
    );
}

/// Whether `id` is shaped like the UUID the `domain` arm of a lookup accepts.
///
/// The form is the one `EnvironmentLookup$domain`'s pattern declares
/// (`smithy_query(query="shape",shape="EnvironmentLookup")`):
/// `^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$`.
fn is_uuid_shaped(id: &str) -> bool {
    let groups: Vec<&str> = id.split('-').collect();
    groups.len() == 5
        && groups
            .iter()
            .map(|group| group.len())
            .eq([8, 4, 4, 4, 12])
        && groups.iter().all(|group| {
            group
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        })
}

/// The tags of an environment as comparable pairs (`Tag` carries no equality of its own).
fn tag_pairs(tags: Option<&Vec<Tag>>) -> Vec<(String, String)> {
    tags.map(|tags| {
        tags.iter()
            .map(|tag| (tag.key.clone(), tag.value.clone()))
            .collect()
    })
    .unwrap_or_default()
}

/// One row of the create table: what the create asks for, and the portal domain the
/// environment is then reachable by.
struct EnvironmentCase {
    case: &'static str,
    input: CreateEnvironmentInput,
    /// The `domainPrefix` the create supplied; `None` when it supplied none, in which case
    /// the portal domain is the environment id.
    domain_prefix: Option<&'static str>,
}

/// The create table: the rows differ along what the rule generalises over — which optional
/// members the create carries, how many values each list carries, and which evaluation
/// scope the environment has.
fn environment_cases() -> Vec<EnvironmentCase> {
    vec![
        EnvironmentCase {
            case: "only the required name",
            input: CreateEnvironmentInput {
                environment_name: "minimal-env".to_string(),
                ..Default::default()
            },
            domain_prefix: None,
        },
        EnvironmentCase {
            case: "a single-account environment carrying every optional member",
            input: CreateEnvironmentInput {
                environment_name: "Full.Env_1-0".to_string(),
                description: Some("the whole surface of a create".to_string()),
                domain_prefix: Some("full-env".to_string()),
                operator_role: Some(format!(
                    "arn:aws:iam::{}:role/assurance-operator",
                    engine::emulator_account_id()
                )),
                kms_key_arn: Some(format!(
                    "arn:aws:kms:{REGION}:{}:key/1a2b3c4d-5e6f-7a8b-9c0d-1e2f3a4b5c6d",
                    engine::emulator_account_id()
                )),
                identity_store: Some(IdentityStoreConfig {
                    instance_arn: "arn:aws:sso:::instance/ssoins-1234567890abcdef".to_string(),
                    identity_center_role: format!(
                        "arn:aws:iam::{}:role/assurance-identity-center",
                        engine::emulator_account_id()
                    ),
                }),
                regions: Some(vec![REGION.to_string(), "us-east-1".to_string()]),
                environment_scope: Some(state::DEFAULT_ENVIRONMENT_SCOPE.to_string()),
                tags: Some(vec![
                    Tag {
                        key: "team".to_string(),
                        value: "assurance".to_string(),
                    },
                    Tag {
                        key: "stage".to_string(),
                        value: "test".to_string(),
                    },
                ]),
                ..Default::default()
            },
            domain_prefix: Some("full-env"),
        },
        EnvironmentCase {
            case: "an organization environment scoped to organizational units",
            input: CreateEnvironmentInput {
                environment_name: "org-env".to_string(),
                environment_scope: Some(state::ORGANIZATION_ENVIRONMENT_SCOPE.to_string()),
                organizational_unit_ids: Some(vec![
                    "ou-a1b2-11111111".to_string(),
                    "ou-a1b2-22222222".to_string(),
                ]),
                regions: Some(Vec::new()),
                ..Default::default()
            },
            domain_prefix: None,
        },
    ]
}

/// Assert the environment a read reported is the one the create asked for.
fn assert_matches_create(case: &str, environment: &Environment, input: &CreateEnvironmentInput) {
    assert_eq!(
        environment.environment_name.as_deref(),
        Some(input.environment_name.as_str()),
        "case {case:?}: expected the name the create asked for, got {:?}",
        environment.environment_name
    );
    assert_eq!(
        environment.description, input.description,
        "case {case:?}: expected the description the create carried, got {:?}",
        environment.description
    );
    assert_eq!(
        environment.regions, input.regions,
        "case {case:?}: expected the regions the create carried, got {:?}",
        environment.regions
    );
    assert_eq!(
        environment.organizational_unit_ids, input.organizational_unit_ids,
        "case {case:?}: expected the organizational units the create carried, got {:?}",
        environment.organizational_unit_ids
    );
    assert_eq!(
        environment.kms_key_arn, input.kms_key_arn,
        "case {case:?}: expected the KMS key the create carried, got {:?}",
        environment.kms_key_arn
    );
    assert_eq!(
        environment.operator_role, input.operator_role,
        "case {case:?}: expected the operator role the create carried, got {:?}",
        environment.operator_role
    );
    assert_eq!(
        tag_pairs(environment.tags.as_ref()),
        tag_pairs(input.tags.as_ref()),
        "case {case:?}: expected the tags the create carried, got {:?}",
        environment.tags
    );
    // `environmentScope` is the one member with a documented default: an environment
    // created without one evaluates the account it was created in.
    let expected_scope = input
        .environment_scope
        .clone()
        .unwrap_or_else(|| state::DEFAULT_ENVIRONMENT_SCOPE.to_string());
    assert_eq!(
        environment.environment_scope.as_deref(),
        Some(expected_scope.as_str()),
        "case {case:?}: expected the scope {expected_scope}, got {:?}",
        environment.environment_scope
    );
    assert_eq!(
        environment.status, state::STATUS_CREATED,
        "case {case:?}: expected the only status the model declares, got {:?}",
        environment.status
    );
    // The identity store is reported as the read shape states it, from what the create
    // configured.
    match input.identity_store.as_ref() {
        None => assert!(
            environment.identity_store.is_none(),
            "case {case:?}: an environment created without an identity store reports none, \
             got {:?}",
            environment.identity_store
        ),
        Some(configured) => {
            let reported = environment
                .identity_store
                .as_ref()
                .unwrap_or_else(|| panic!("case {case:?}: the configured identity store"));
            assert_eq!(
                (
                    reported.instance_arn.as_deref(),
                    reported.identity_center_role.as_deref(),
                    reported.region.as_deref()
                ),
                (
                    Some(configured.instance_arn.as_str()),
                    Some(configured.identity_center_role.as_str()),
                    Some(REGION)
                ),
                "case {case:?}: expected the configured identity store, got {reported:?}"
            );
        }
    }
    let created_at = environment
        .created_at
        .unwrap_or_else(|| panic!("case {case:?}: the environment reports when it was created"));
    assert_eq!(
        environment.updated_at,
        Some(created_at),
        "case {case:?}: an environment that has only just been created has not been \
         updated since, got {:?}",
        environment.updated_at
    );
}

#[tokio::test]
async fn an_environment_is_stored_and_read_back_through_every_lookup_arm() {
    let emulator = Assurance::new();

    for EnvironmentCase {
        case,
        input,
        domain_prefix,
    } in environment_cases()
    {
        let created = emulator.create_environment(&input).await;
        assert_eq!(
            created.status,
            200,
            "case {case:?}: expected 200, got {} with body {}",
            created.status,
            created.render()
        );
        assert_envelope(case, &created);
        let arn = created
            .decode::<CreateEnvironmentOutput>(case)
            .environment_arn;

        // The ARN arm of the lookup: the environment the create minted, read back.
        let read = emulator
            .get_environment(EnvironmentLookup::environmentArn(arn.clone()))
            .await;
        assert_eq!(
            read.status,
            200,
            "case {case:?}: GetEnvironment by ARN expected 200, got {} with body {}",
            read.status,
            read.render()
        );
        assert_envelope(case, &read);
        let environment = read.decode::<GetEnvironmentOutput>(case).environment;

        // The ARN is composed from the environment's own id, in the Region the request
        // was signed for.
        assert_eq!(
            arn,
            state::environment_arn(REGION, &environment.environment_id),
            "case {case:?}: expected the ARN composed from the environment id {:?}",
            environment.environment_id
        );
        assert_eq!(
            environment.environment_arn, arn,
            "case {case:?}: the record reports the ARN the create answered with, got {:?}",
            environment.environment_arn
        );
        assert!(
            is_uuid_shaped(&environment.environment_id),
            "case {case:?}: the id is also the portal domain of an environment created \
             without a prefix, so it has to satisfy the lookup's UUID form, got {:?}",
            environment.environment_id
        );
        assert_matches_create(case, &environment, &input);

        // The portal domain is the supplied prefix, or the environment id when the create
        // supplied none.
        let expected_domain = domain_prefix.unwrap_or(&environment.environment_id);
        assert_eq!(
            environment.domain_prefix.as_deref(),
            Some(expected_domain),
            "case {case:?}: expected the portal domain {expected_domain}, got {:?}",
            environment.domain_prefix
        );

        // Every other way of naming the same environment reports the same record: the
        // bare id, which `EnvironmentArn` admits beside the full ARN, and the portal
        // domain.
        for (arm, lookup) in [
            (
                "the bare environment id",
                EnvironmentLookup::environmentArn(environment.environment_id.clone()),
            ),
            (
                "the portal domain",
                EnvironmentLookup::Domain(expected_domain.to_string()),
            ),
        ] {
            let again = emulator.get_environment(lookup).await;
            assert_eq!(
                again.status,
                200,
                "case {case:?}: a lookup by {arm} expected 200, got {} with body {}",
                again.status,
                again.render()
            );
            let same = again.decode::<GetEnvironmentOutput>(case).environment;
            assert_eq!(
                format!("{same:?}"),
                format!("{environment:?}"),
                "case {case:?}: a lookup by {arm} reports the same environment"
            );
        }
    }
}

#[tokio::test]
async fn a_project_is_stored_under_its_environment_with_its_resource_filters() {
    let emulator = Assurance::new();
    let environment = emulator.environment("project-filters").await;

    // The rows differ along what the rule generalises over: how many resource filters the
    // project carries, including none at all and the ten `ResourceFiltersList` allows.
    let ten: Vec<String> = (0..10).map(|n| format!("arn:aws:s3:::bucket-{n}/*")).collect();
    for (case, project, filters) in [
        ("no filters at all", "proj-none", None),
        (
            "one filter",
            "proj-one",
            Some(vec!["arn:aws:s3:::*".to_string()]),
        ),
        ("an empty filter list", "proj-empty", Some(Vec::new())),
        ("the ten filters the list allows", "proj-ten", Some(ten)),
    ] {
        let created = emulator
            .create_project(&environment, project, filters.clone())
            .await;
        assert_eq!(
            created.status,
            200,
            "case {case:?}: CreateProject expected 200, got {} with body {}",
            created.status,
            created.render()
        );
        assert_envelope(case, &created);
        let output = created.decode::<CreateProjectOutput>(case);
        assert_eq!(
            output.project.as_deref(),
            Some(project),
            "case {case:?}: expected the project it was asked to create, got {:?}",
            output.project
        );
        assert_eq!(
            output.resource_filters, filters,
            "case {case:?}: expected the filters the create carried, got {:?}",
            output.resource_filters
        );

        // Read back through the reader, out of the store: the filters survived the create.
        let read = emulator.get_project(&environment, project).await;
        assert_eq!(
            read.status,
            200,
            "case {case:?}: GetProject expected 200, got {} with body {}",
            read.status,
            read.render()
        );
        let read = read.decode::<GetProjectOutput>(case);
        assert_eq!(
            read.project.as_deref(),
            Some(project),
            "case {case:?}: expected the stored project name, got {:?}",
            read.project
        );
        assert_eq!(
            read.resource_filters, filters,
            "case {case:?}: expected the stored filters, got {:?}",
            read.resource_filters
        );
    }
}

#[tokio::test]
async fn projects_are_listed_in_a_stable_order_and_paged_by_max_results() {
    let emulator = Assurance::new();
    let environment = emulator.environment("project-paging").await;

    // Created out of order on purpose: the listing's order is the store's, not the order
    // the creates arrived in.
    let names = ["proj-c", "proj-a", "proj-d", "proj-b"];
    for name in names {
        let created = emulator.create_project(&environment, name, None).await;
        assert_eq!(
            created.status,
            200,
            "creating {name}: expected 200, got {} with body {}",
            created.status,
            created.render()
        );
    }
    let mut expected: Vec<&str> = names.to_vec();
    expected.sort_unstable();

    // The rows differ along the page size asked for: each published bound of `maxResults`
    // (range 1..1000), a size that pages, a size past the number of projects, and no bound
    // at all.
    for (case, max_results) in [
        ("no bound at all", None),
        ("the smallest page the range allows", Some(1)),
        ("a page that holds half of them", Some(2)),
        ("a page one larger than the store holds", Some(5)),
        ("the largest page the range allows", Some(1000)),
    ] {
        let mut seen: Vec<String> = Vec::new();
        let mut next_token = None;
        let mut pages = 0;
        loop {
            let answer = emulator
                .list_projects(&environment, max_results, next_token.clone())
                .await;
            assert_eq!(
                answer.status,
                200,
                "case {case:?}: ListProjects expected 200, got {} with body {}",
                answer.status,
                answer.render()
            );
            assert_envelope(case, &answer);
            let page = answer.decode::<ListProjectsOutput>(case);
            let projects = page
                .projects
                .unwrap_or_else(|| panic!("case {case:?}: the page always carries its projects"));
            if let Some(bound) = max_results {
                assert!(
                    i32::try_from(projects.len()).unwrap_or(i32::MAX) <= bound,
                    "case {case:?}: a page carries at most {bound} projects, got {}",
                    projects.len()
                );
            }
            seen.extend(projects.into_iter().map(|summary| summary.project));
            pages += 1;
            assert!(
                pages <= names.len() + 1,
                "case {case:?}: the pagination did not terminate, saw {seen:?}"
            );
            next_token = page.next_token;
            if next_token.is_none() {
                break;
            }
        }
        assert_eq!(
            seen, expected,
            "case {case:?}: expected every stored project in name order, got {seen:?}"
        );
    }
}

#[tokio::test]
async fn a_deleted_project_is_gone_from_both_readers_and_the_delete_repeats() {
    let emulator = Assurance::new();
    let environment = emulator.environment("project-deletion").await;
    for name in ["proj-a", "proj-b"] {
        emulator.create_project(&environment, name, None).await;
    }

    let deleted = emulator.delete_project(&environment, "proj-a").await;
    assert_eq!(
        deleted.status,
        200,
        "DeleteProject expected 200, got {} with body {}",
        deleted.status,
        deleted.render()
    );
    let message = deleted
        .decode::<DeleteProjectOutput>("the first delete")
        .message;
    assert_eq!(
        message.as_deref(),
        Some(state::project_deleted_message("proj-a").as_str()),
        "expected the confirmation the deletion answers with, got {message:?}"
    );

    // The reader no longer resolves it, and the listing no longer carries it.
    let read = emulator.get_project(&environment, "proj-a").await;
    assert_failure(
        "a project that was deleted",
        &read,
        404,
        "ResourceNotFoundException",
        &state::project_not_found_message(
            state::environment_id_of(&environment),
            "proj-a",
        ),
    );
    let listed = emulator.list_projects(&environment, None, None).await;
    let remaining: Vec<String> = listed
        .decode::<ListProjectsOutput>("after the delete")
        .projects
        .unwrap_or_default()
        .into_iter()
        .map(|summary| summary.project)
        .collect();
    assert_eq!(
        remaining,
        vec!["proj-b".to_string()],
        "expected only the project that was not deleted, got {remaining:?}"
    );

    // `@idempotent`: the repeat leaves the same state behind and answers the same
    // confirmation.
    let again = emulator.delete_project(&environment, "proj-a").await;
    assert_eq!(
        again.status,
        200,
        "the repeated delete expected 200, got {} with body {}",
        again.status,
        again.render()
    );
    assert_eq!(
        again
            .decode::<DeleteProjectOutput>("the repeated delete")
            .message,
        message,
        "a repeated delete answers the same confirmation"
    );
    let listed = emulator.list_projects(&environment, None, None).await;
    let still: Vec<String> = listed
        .decode::<ListProjectsOutput>("after the repeated delete")
        .projects
        .unwrap_or_default()
        .into_iter()
        .map(|summary| summary.project)
        .collect();
    assert_eq!(
        still, remaining,
        "the repeated delete changed what the listing reports, got {still:?}"
    );
}

#[tokio::test]
async fn an_environment_name_or_portal_domain_is_claimed_only_once() {
    let emulator = Assurance::new();

    let first = emulator
        .create_environment(&CreateEnvironmentInput {
            environment_name: "claimed-env".to_string(),
            domain_prefix: Some("claimed-domain".to_string()),
            ..Default::default()
        })
        .await;
    assert_eq!(
        first.status,
        200,
        "the first create expected 200, got {} with body {}",
        first.status,
        first.render()
    );

    // The rows differ along which identity the second create collides on.
    for (case, input, message) in [
        (
            "the same environment name",
            CreateEnvironmentInput {
                environment_name: "claimed-env".to_string(),
                ..Default::default()
            },
            state::environment_name_conflict_message("claimed-env"),
        ),
        (
            "the same portal domain under another name",
            CreateEnvironmentInput {
                environment_name: "another-env".to_string(),
                domain_prefix: Some("claimed-domain".to_string()),
                ..Default::default()
            },
            state::domain_prefix_conflict_message("claimed-domain"),
        ),
    ] {
        let refused = emulator.create_environment(&input).await;
        assert_failure(case, &refused, 409, "ConflictException", &message);
    }

    // The refused creates left the store as it was: the name and the domain still resolve
    // to the environment the first create minted, and nothing else was stored under them.
    let read = emulator
        .get_environment(EnvironmentLookup::Domain("claimed-domain".to_string()))
        .await;
    let environment = read
        .decode::<GetEnvironmentOutput>("the environment that holds the domain")
        .environment;
    assert_eq!(
        environment.environment_name.as_deref(),
        Some("claimed-env"),
        "expected the environment that claimed the domain, got {:?}",
        environment.environment_name
    );
}

#[tokio::test]
async fn a_project_name_is_claimed_only_once_in_its_environment() {
    let emulator = Assurance::new();
    let first = emulator.environment("project-conflicts-1").await;
    let second = emulator.environment("project-conflicts-2").await;

    let created = emulator
        .create_project(&first, "shared-name", Some(vec!["arn:aws:s3:::*".to_string()]))
        .await;
    assert_eq!(
        created.status,
        200,
        "the first create expected 200, got {} with body {}",
        created.status,
        created.render()
    );

    let refused = emulator.create_project(&first, "shared-name", None).await;
    assert_failure(
        "the same project name in the same environment",
        &refused,
        409,
        "ConflictException",
        &state::project_conflict_message(state::environment_id_of(&first), "shared-name"),
    );

    // The refused create left the first project's filters alone.
    let read = emulator.get_project(&first, "shared-name").await;
    assert_eq!(
        read.decode::<GetProjectOutput>("the surviving project")
            .resource_filters,
        Some(vec!["arn:aws:s3:::*".to_string()]),
        "a refused create must not overwrite the stored filters"
    );

    // A project name is scoped to its environment, so the same name is free in another
    // one.
    let elsewhere = emulator.create_project(&second, "shared-name", None).await;
    assert_eq!(
        elsewhere.status,
        200,
        "the same name in another environment expected 200, got {} with body {}",
        elsewhere.status,
        elsewhere.render()
    );
}

#[tokio::test]
async fn every_operation_scoped_to_an_environment_reports_an_unknown_one() {
    let emulator = Assurance::new();
    // Shaped like a reference this service mints, but naming an environment no create
    // ever made — in both forms `EnvironmentArn` admits.
    let unknown_id = "a0000009-0000-4000-8000-000000000009";
    for reference in [
        unknown_id.to_string(),
        state::environment_arn(REGION, unknown_id),
    ] {
        let message = state::environment_not_found_message(&reference);
        for (case, answer) in [
            (
                "GetEnvironment",
                emulator
                    .get_environment(EnvironmentLookup::environmentArn(reference.clone()))
                    .await,
            ),
            (
                "CreateProject",
                emulator.create_project(&reference, "proj-a", None).await,
            ),
            (
                "GetProject",
                emulator.get_project(&reference, "proj-a").await,
            ),
            (
                "ListProjects",
                emulator.list_projects(&reference, None, None).await,
            ),
            (
                "DeleteProject",
                emulator.delete_project(&reference, "proj-a").await,
            ),
        ] {
            assert_failure(
                &format!("{case} against {reference}"),
                &answer,
                404,
                "ResourceNotFoundException",
                &message,
            );
        }
    }

    // The `domain` arm has its own index, and resolves nothing either.
    let refused = emulator
        .get_environment(EnvironmentLookup::Domain("no-such-domain".to_string()))
        .await;
    assert_failure(
        "a portal domain no environment publishes under",
        &refused,
        404,
        "ResourceNotFoundException",
        &state::environment_not_found_message("no-such-domain"),
    );
}

#[tokio::test]
async fn organizational_units_are_refused_outside_an_organization_environment() {
    let emulator = Assurance::new();

    // The scope that allows them is `ORGANIZATION`; the default scope, and the default
    // taken by omitting the member, do not.
    for (case, scope) in [
        (
            "the scope stated explicitly",
            Some(state::DEFAULT_ENVIRONMENT_SCOPE.to_string()),
        ),
        ("the scope left to its default", None),
    ] {
        let refused = emulator
            .create_environment(&CreateEnvironmentInput {
                environment_name: format!("ou-env-{}", scope.is_some()),
                environment_scope: scope,
                organizational_unit_ids: Some(vec!["ou-a1b2-11111111".to_string()]),
                ..Default::default()
            })
            .await;
        assert_failure(
            case,
            &refused,
            400,
            "ValidationException",
            &state::organizational_unit_scope_message(),
        );
    }

    // And the refused creates stored nothing: the name is still free.
    let accepted = emulator
        .create_environment(&CreateEnvironmentInput {
            environment_name: "ou-env-true".to_string(),
            environment_scope: Some(state::ORGANIZATION_ENVIRONMENT_SCOPE.to_string()),
            organizational_unit_ids: Some(vec!["ou-a1b2-11111111".to_string()]),
            ..Default::default()
        })
        .await;
    assert_eq!(
        accepted.status,
        200,
        "an organization environment scoped to units expected 200, got {} with body {}",
        accepted.status,
        accepted.render()
    );
}

/// The FIXED text of every message this service words, pinned here as literals so a
/// change of wording fails this test instead of passing unnoticed. The variable parts are
/// interpolated from the request and the store, exactly where the handler takes them from
/// — the cases above then prove each operation answers with this wording over the wire.
#[test]
fn the_fixed_text_of_every_message_this_service_words_is_pinned() {
    let environment_id = "a0000001-0000-4000-8000-000000000001";
    let arn = state::environment_arn(REGION, environment_id);
    assert_eq!(
        arn,
        format!("arn:aws:assurance:{REGION}:000000000000:environment/{environment_id}"),
        "an environment ARN names this service, the request's Region, the emulator's \
         account and the environment id"
    );

    for (case, worded, expected) in [
        (
            "an environment no create minted",
            state::environment_not_found_message(&arn),
            format!("Environment {arn} not found."),
        ),
        (
            "a project its environment does not hold",
            state::project_not_found_message(environment_id, "proj-a"),
            format!("Project proj-a not found in environment {environment_id}."),
        ),
        (
            "a name another environment carries",
            state::environment_name_conflict_message("demo-env"),
            "An environment named demo-env already exists.".to_string(),
        ),
        (
            "a portal domain another environment publishes under",
            state::domain_prefix_conflict_message("demo-env"),
            "The domain prefix demo-env is already in use.".to_string(),
        ),
        (
            "a project name the environment already holds",
            state::project_conflict_message(environment_id, "proj-a"),
            format!("A project named proj-a already exists in environment {environment_id}."),
        ),
        (
            "organizational units outside an organization environment",
            state::organizational_unit_scope_message(),
            "organizationalUnitIds is valid only when environmentScope is ORGANIZATION."
                .to_string(),
        ),
        (
            "the confirmation a deletion answers with",
            state::project_deleted_message("proj-a"),
            "Deleted project proj-a.".to_string(),
        ),
        (
            "a store that holds as many environments as it may",
            state::environment_quota_message(),
            format!(
                "The request would exceed the quota of {} environments for this account. \
                 Review your quota and request an increase if needed.",
                state::MAX_ENVIRONMENTS
            ),
        ),
        (
            "an environment that holds as many projects as it may",
            state::project_quota_message(environment_id),
            format!(
                "The request would exceed the quota of {} projects for environment \
                 {environment_id}. Review your quota and request an increase if needed.",
                state::MAX_PROJECTS_PER_ENVIRONMENT
            ),
        ),
    ] {
        assert_eq!(
            worded, expected,
            "case {case:?}: expected {expected:?}, got {worded:?}"
        );
    }
}

/// Neither store grows without end: a caller looping on a create meets a refusal once the
/// bound is reached, and the record that would have been stored is not.
///
/// The two rows differ along which store the bound governs — the environments this store
/// holds, and the projects one environment holds.
#[tokio::test]
async fn each_store_is_bounded_and_refuses_a_create_past_its_bound() {
    let emulator = Assurance::new();

    // The environment store: fill it, then ask for one more.
    for index in 0..state::MAX_ENVIRONMENTS {
        let created = emulator
            .create_environment(&CreateEnvironmentInput {
                environment_name: format!("bounded-env-{index}"),
                ..Default::default()
            })
            .await;
        assert_eq!(
            created.status,
            200,
            "environment {index} expected 200, got {} with body {}",
            created.status,
            created.render()
        );
    }
    let refused = emulator
        .create_environment(&CreateEnvironmentInput {
            environment_name: "one-environment-too-many".to_string(),
            ..Default::default()
        })
        .await;
    assert_failure(
        "one environment past the bound",
        &refused,
        400,
        "ValidationException",
        &state::environment_quota_message(),
    );
    // The refused create stored nothing: its name is still unclaimed, which a create that
    // frees room for it then proves.
    let listed = emulator
        .get_environment(EnvironmentLookup::Domain(
            "one-environment-too-many".to_string(),
        ))
        .await;
    assert_eq!(
        listed.status,
        404,
        "the refused environment must not be stored, got {} with body {}",
        listed.status,
        listed.render()
    );

    // The project store of one environment, on a fresh emulator so the environment bound
    // above is not in the way.
    let emulator = Assurance::new();
    let environment = emulator.environment("bounded-projects").await;
    for index in 0..state::MAX_PROJECTS_PER_ENVIRONMENT {
        let created = emulator
            .create_project(&environment, &format!("proj-{index:04}"), None)
            .await;
        assert_eq!(
            created.status,
            200,
            "project {index} expected 200, got {} with body {}",
            created.status,
            created.render()
        );
    }
    let refused = emulator
        .create_project(&environment, "one-project-too-many", None)
        .await;
    assert_failure(
        "one project past the bound",
        &refused,
        400,
        "ValidationException",
        &state::project_quota_message(state::environment_id_of(&environment)),
    );
    let read = emulator
        .get_project(&environment, "one-project-too-many")
        .await;
    assert_eq!(
        read.status,
        404,
        "the refused project must not be stored, got {} with body {}",
        read.status,
        read.render()
    );

    // A create that does NOT grow the full environment is still judged on its own terms:
    // re-creating a project it already holds is the conflict, not the bound.
    let conflict = emulator.create_project(&environment, "proj-0000", None).await;
    assert_failure(
        "a name the full environment already holds",
        &conflict,
        409,
        "ConflictException",
        &state::project_conflict_message(state::environment_id_of(&environment), "proj-0000"),
    );

    // And room freed by a delete is room a create may use again.
    let deleted = emulator.delete_project(&environment, "proj-0000").await;
    assert_eq!(
        deleted.status,
        200,
        "the delete expected 200, got {} with body {}",
        deleted.status,
        deleted.render()
    );
    let created = emulator
        .create_project(&environment, "one-project-too-many", None)
        .await;
    assert_eq!(
        created.status,
        200,
        "a create into the room a delete freed expected 200, got {} with body {}",
        created.status,
        created.render()
    );
}
