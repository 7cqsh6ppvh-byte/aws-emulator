// SPDX-License-Identifier: CC0-1.0

//! A proxy's whole life, over this service's own `rpcv2Cbor` wire.
//!
//! Every assertion here goes through `MultiServiceRouter::dispatch`, so it exercises the
//! same path a real SDK client takes: routing, deserialization, boundary constraint
//! validation, the handler, and error rendering. Request and response bodies go through the
//! generated schema codec, so what is asserted is what a client reads.
//!
//! Amazon EC2 is mounted BESIDE this service on one engine — the way the assembled emulator
//! mounts them — because the VPC a proxy's subnets belong to and the Availability Zone each
//! of them lies in are EC2's facts, not this service's.
//!
//! The rules under test, each over a SET of inputs rather than one request:
//!
//! * `CreateProxy` persists a proxy built from the members the request names, mints an id of
//!   the modelled form into the ARN and the DNS name it publishes, hashes the configuration
//!   bytes it stored, and reports that stored record;
//! * `GetProxy`, `GetProxyConfigurationContents` and `ListProxies` report the SAME stored
//!   record — the configuration bytes come back as submitted, selected by the flags the
//!   request sets;
//! * a proxy is placed in the subnets EC2 resolves, and a create naming an id EC2 holds no
//!   subnet for is refused instead of placed;
//! * a proxy is handed over `create-in-progress` and the clock owes it `active`;
//! * a name is unique within the account, and a replayed `clientToken` answers with the
//!   proxy the first call made rather than a second proxy;
//! * a page carries at most `maxResults` proxies and a `nextToken` that resumes exactly
//!   where it stopped, and the last page carries none;
//! * `DeleteProxy` removes the proxy from every read, and a repeat of it answers the same
//!   identity instead of failing;
//! * the store is bounded: past the proxies-per-account ceiling a create is refused rather
//!   than stored.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::{Duration, Instant};

use aws_smithy_schema::codec::{Codec, FinishSerializer};
use aws_smithy_schema::serde::{SerializableStruct, ShapeSerializer};
use aws_smithy_schema::Schema;
use aws_smithy_schema_server::{CborCodec, DeserializableStruct};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_ec2_amazonec2::state as ec2;
use service_com_amazonaws_elbproxy_elbproxy::ops::types::{
    Attribute, ConfigurationArchive, ConfigurationFile, CreateProxyInput, CreateProxyOutput,
    DeleteProxyInput, DeleteProxyOutput, GetProxyConfigurationContentsInput,
    GetProxyConfigurationContentsOutput, GetProxyInput, GetProxyOutput, ListProxiesInput,
    ListProxiesOutput, ProxyConfiguration, ProxyIpAddressingConfiguration, ProxyIpConfiguration,
    ProxyNetworkUserConfiguration, ProxyVpcUserConfiguration, SecurityGroupDetails, SubnetDetails,
    CREATE_PROXY_INPUT_SCHEMA, DELETE_PROXY_INPUT_SCHEMA,
    GET_PROXY_CONFIGURATION_CONTENTS_INPUT_SCHEMA, GET_PROXY_INPUT_SCHEMA,
    LIST_PROXIES_INPUT_SCHEMA,
};
use service_com_amazonaws_elbproxy_elbproxy::{state, EmulatedService};

/// The Region every request below is signed for, and the Region the minted ARNs and DNS
/// names are built over. Deliberately NOT the emulator's fallback (`us-east-1`), so a value
/// built from the request's own credential scope is distinguishable from one built from the
/// default.
const REGION: &str = "us-west-2";

/// This service's SigV4 signing name, from the model (`OPERATIONS.md`, "Wire protocol") —
/// the name it shares with the two Elastic Load Balancing APIs.
const SIGNING_NAME: &str = "elasticloadbalancing";

/// The Smithy service shape name, which is the `rpcv2Cbor` URI's service segment
/// (`smithy_query(query="service_info")` reports the service as `ELBProxy`).
const SERVICE_SHAPE: &str = "ELBProxy";

/// The media type an `rpcv2Cbor` body is labelled with, in both directions.
const CBOR_CONTENT_TYPE: &str = "application/cbor";

/// The value the `smithy-protocol` header carries on that wire.
const CBOR_PROTOCOL: &str = "rpc-v2-cbor";

/// The IAM role every proxy below runs its configuration under, of the form
/// `IamRoleArn`'s pattern requires.
const ROLE_ARN: &str = "arn:aws:iam::123456789012:role/elb-proxy";

/// A customer managed KMS key, of the form `CustomerKmsKeyArn`'s pattern requires.
const KMS_KEY_ARN: &str =
    "arn:aws:kms:us-west-2:123456789012:key/12345678-1234-1234-1234-123456789012";

/// The only value `ProxyType` admits.
const PROXY_TYPE: &str = "envoy";

/// How long a case waits for a status change the CLOCK owes before it gives up, and how
/// often it looks again while it waits.
///
/// Generous on purpose: a case waits for the CONDITION it needs rather than for a fixed
/// time, so what it asserts does not depend on how fast or how loaded the host is.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);
/// See [`SETTLE_DEADLINE`].
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(25);

/// What one dispatched request answered.
struct Answer {
    status: u16,
    content_type: String,
    smithy_protocol: String,
    body: Vec<u8>,
}

impl Answer {
    /// The body as printable text, for an assertion message.
    fn render(&self) -> String {
        String::from_utf8_lossy(&self.body).escape_debug().to_string()
    }

    /// Whether the body carries `needle` as text. A CBOR text string is its UTF-8 bytes
    /// behind a length prefix, so this is how an error envelope's own code and message —
    /// which belong to no operation shape — are read.
    fn mentions(&self, needle: &str) -> bool {
        self.body
            .windows(needle.len())
            .any(|window| window == needle.as_bytes())
    }

    /// The modelled output this answer carries, read back through the generated
    /// deserializer.
    fn output<O: DeserializableStruct>(&self, case: &str) -> O {
        let codec = CborCodec::default();
        let mut deserializer = codec.create_deserializer(&self.body);
        O::deserialize(&mut deserializer).unwrap_or_else(|error| {
            panic!(
                "case {case:?}: the response does not deserialize ({error}), body {}",
                self.render()
            )
        })
    }
}

/// One emulator over one shared engine: every call sees the same store, and this service's
/// placement resolution sees the same account network a test sets up.
struct Emulator {
    router: MultiServiceRouter,
    engine: Arc<engine::InMemoryEngine>,
}

impl Emulator {
    fn new() -> Self {
        Self::built(true)
    }

    /// An emulator with this service mounted, and Amazon EC2 beside it only when
    /// `with_ec2`: a suite that asserts what a create reports when there is no EC2 to ask
    /// mounts this service alone.
    fn built(with_ec2: bool) -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let mut router = MultiServiceRouter::new();
        router.set_request_authentication(false);
        router.register_service(EmulatedService::new(Arc::clone(&engine)));
        if with_ec2 {
            router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
                Arc::clone(&engine),
            ));
        }
        Self { router, engine }
    }

    /// Dispatch one `rpcv2Cbor` request for `operation`, with `input` serialized against
    /// `schema`.
    async fn call<I: SerializableStruct>(
        &self,
        operation: &str,
        schema: &Schema,
        input: &I,
    ) -> Answer {
        let codec = CborCodec::default();
        let mut serializer = codec.create_serializer();
        serializer
            .write_struct(schema, input)
            .expect("a serializable request body");
        let request = http::Request::builder()
            .method("POST")
            .uri(format!("/service/{SERVICE_SHAPE}/operation/{operation}"))
            .header("host", format!("elb-proxy.{REGION}.amazonaws.com"))
            .header("content-type", CBOR_CONTENT_TYPE)
            .header("smithy-protocol", CBOR_PROTOCOL)
            .header(
                "authorization",
                format!(
                    "AWS4-HMAC-SHA256 Credential=AKIDELBPROXYTEST/20260101/{REGION}/\
                     {SIGNING_NAME}/aws4_request, SignedHeaders=host, Signature=0f0f"
                ),
            )
            .body(bytes::Bytes::from(serializer.finish()))
            .expect("a well-formed test request");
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

    async fn create(&self, input: &CreateProxyInput) -> Answer {
        self.call("CreateProxy", CREATE_PROXY_INPUT_SCHEMA, input)
            .await
    }

    async fn get(&self, identifier: &str) -> Answer {
        self.call(
            "GetProxy",
            GET_PROXY_INPUT_SCHEMA,
            &GetProxyInput {
                proxy_identifier: identifier.to_string(),
            },
        )
        .await
    }

    async fn configuration_contents(
        &self,
        identifier: &str,
        include_config_file: Option<bool>,
        include_config_archive: Option<bool>,
    ) -> Answer {
        self.call(
            "GetProxyConfigurationContents",
            GET_PROXY_CONFIGURATION_CONTENTS_INPUT_SCHEMA,
            &GetProxyConfigurationContentsInput {
                proxy_identifier: identifier.to_string(),
                include_config_file,
                include_config_archive,
            },
        )
        .await
    }

    async fn list(&self, max_results: Option<i32>, next_token: Option<String>) -> Answer {
        self.call(
            "ListProxies",
            LIST_PROXIES_INPUT_SCHEMA,
            &ListProxiesInput {
                max_results,
                next_token,
            },
        )
        .await
    }

    async fn delete(&self, identifier: &str) -> Answer {
        self.call(
            "DeleteProxy",
            DELETE_PROXY_INPUT_SCHEMA,
            &DeleteProxyInput {
                proxy_identifier: identifier.to_string(),
            },
        )
        .await
    }

    /// The proxy `identifier` names, failing the case when the read is refused.
    async fn read_proxy(&self, case: &str, identifier: &str) -> GetProxyOutput {
        let answered = self.get(identifier).await;
        assert_eq!(
            answered.status,
            200,
            "case {case:?}: GetProxy({identifier}) expected 200, got {} with body {}",
            answered.status,
            answered.render()
        );
        answered.output::<GetProxyOutput>(case)
    }

    /// Every proxy `ListProxies` reports, following its `nextToken` to the end.
    async fn listed(&self, case: &str, max_results: Option<i32>) -> Vec<String> {
        let mut arns = Vec::new();
        let mut token = None;
        loop {
            let answered = self.list(max_results, token.clone()).await;
            assert_eq!(
                answered.status,
                200,
                "case {case:?}: ListProxies expected 200, got {} with body {}",
                answered.status,
                answered.render()
            );
            let page = answered.output::<ListProxiesOutput>(case);
            if let Some(requested) = max_results {
                assert!(
                    i32::try_from(page.items.len()).unwrap_or(i32::MAX) <= requested,
                    "case {case:?}: a page of maxResults {requested} carried {} items",
                    page.items.len()
                );
            }
            arns.extend(
                page.items
                    .iter()
                    .map(|summary| summary.arn.clone().unwrap_or_default()),
            );
            match page.next_token {
                Some(next) => token = Some(next),
                None => return arns,
            }
        }
    }
}

/// One subnet of the account, as EC2 reports it.
#[derive(Debug, Clone)]
struct AccountSubnet {
    id: String,
    vpc_id: String,
    zone_name: String,
    zone_id: String,
}

/// The subnets the account has in [`REGION`], as the service that OWNS subnets reports
/// them: the default VPC's own subnets, one per Availability Zone of the Region.
///
/// Read through EC2's own store on the shared engine, which is where this service's
/// placement resolution reads them too, so a case asserts against the network the account
/// really has rather than against a value written here.
fn account_subnets(emulator: &Emulator) -> Vec<AccountSubnet> {
    let network = ec2::service_state(&*emulator.engine).expect("the EC2 store is mounted");
    let mut store = network.lock();
    store.ensure_default_network(REGION);
    store
        .subnets
        .values()
        .filter(|subnet| {
            subnet.availability_zone.as_deref().is_some_and(|zone| {
                ::service_common::aws_availability_zones::region_of_zone(zone) == Some(REGION)
            })
        })
        .filter_map(|subnet| {
            Some(AccountSubnet {
                id: subnet.subnet_id.clone()?,
                vpc_id: subnet.vpc_id.clone()?,
                zone_name: subnet.availability_zone.clone()?,
                zone_id: subnet.availability_zone_id.clone()?,
            })
        })
        .collect()
}

/// The network configuration a request places a proxy in `subnets` with, with one security
/// group and the IP addressability every case below asks for.
fn network_configuration(subnets: &[String]) -> ProxyNetworkUserConfiguration {
    ProxyNetworkUserConfiguration {
        ip_configuration: ProxyIpConfiguration {
            ip_addressing_configuration: ProxyIpAddressingConfiguration {
                // `ProxyIpv4Addressability` / `ProxyIpv6Addressability`, whose values are
                // `internal`, `internet-facing` and `off`
                // (`smithy_query(query="shape",shape="ProxyIpv4Addressability")`).
                ipv4_addressability: "internal".to_string(),
                ipv6_addressability: "off".to_string(),
            },
        },
        vpc_configuration: ProxyVpcUserConfiguration {
            subnets: subnets
                .iter()
                .map(|subnet_id| SubnetDetails {
                    subnet_id: subnet_id.clone(),
                })
                .collect(),
            security_groups: vec![SecurityGroupDetails {
                security_group_id: "sg-0123456789abcdef0".to_string(),
            }],
        },
    }
}

/// The smallest `CreateProxy` this service accepts: a name, a configuration file and a
/// placement.
fn create_input(name: &str, subnets: &[String], config_file: &[u8]) -> CreateProxyInput {
    CreateProxyInput {
        name: name.to_string(),
        r#type: PROXY_TYPE.to_string(),
        proxy_version: "1.0".to_string(),
        role_arn: ROLE_ARN.to_string(),
        configuration: ProxyConfiguration {
            configuration_file: Some(ConfigurationFile {
                configuration_bytes: config_file.to_vec(),
            }),
            configuration_archive: None,
        },
        network_configuration: network_configuration(subnets),
        ..Default::default()
    }
}

/// The SHA-256 of `bytes` as the hexadecimal string `ConfigurationMetadata`'s hash members
/// carry, computed here rather than read off the response.
fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};

    hex::encode(Sha256::digest(bytes))
}

/// Whether `id` is a proxy id of the form `ProxyIdentifier`'s pattern requires of the part
/// after the name — 16 hexadecimal characters, as the id in the model's own examples is.
fn is_proxy_id(id: &str) -> bool {
    id.chars().count() == 16 && id.chars().all(|character| character.is_ascii_hexdigit())
}

/// The id of the proxy `arn` names: the part of `proxy/<name>:<id>` after the name.
fn id_of(arn: &str) -> String {
    arn.rsplit(':').next().unwrap_or_default().to_string()
}

/// Assert `answer` came back in this protocol's own envelope.
fn assert_envelope(case: &str, answer: &Answer) {
    assert_eq!(
        (
            answer.content_type.as_str(),
            answer.smithy_protocol.as_str()
        ),
        (CBOR_CONTENT_TYPE, CBOR_PROTOCOL),
        "case {case:?}: expected this protocol's envelope headers, got {:?} and {:?} with body {}",
        answer.content_type,
        answer.smithy_protocol,
        answer.render()
    );
}

/// Assert `answer` is the modelled refusal `code` with `status`, carrying `message`.
fn assert_refusal(case: &str, answer: &Answer, status: u16, code: &str, message: &str) {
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

/// The status code a proxy read reports, for an assertion message.
fn status_code(status: &Option<service_com_amazonaws_elbproxy_elbproxy::ops::types::ProxyStatus>) -> String {
    status
        .as_ref()
        .map(|status| status.code.clone())
        .unwrap_or_default()
}

/// One row of the lifecycle table: a proxy to create, and what its reads must report.
struct LifecycleCase {
    case: &'static str,
    name: &'static str,
    /// How many of the account's subnets to place the proxy in.
    subnets: usize,
    config_file: Option<&'static [u8]>,
    config_archive: Option<&'static [u8]>,
    customer_kms_key_arn: Option<&'static str>,
    tags: &'static [(&'static str, &'static str)],
    attributes: &'static [(&'static str, &'static str)],
    client_token: Option<&'static str>,
}

#[tokio::test]
async fn a_created_proxy_is_reported_by_every_read_from_the_record_it_stored() {
    // The rows differ along what the rule generalises over: which halves of the
    // configuration the create submits (file, archive, both), whether it names a customer
    // KMS key, tags, attributes and an idempotency token, how many subnets it places the
    // proxy in, and the shape of the proxy's name (one character, hyphenated, the longest
    // the model allows).
    let cases = [
        LifecycleCase {
            case: "a configuration file, tags, attributes and a token",
            name: "demo-proxy",
            subnets: 1,
            config_file: Some(b"static_resources:\n  listeners: []\n"),
            config_archive: None,
            customer_kms_key_arn: None,
            tags: &[("env", "dev"), ("owner", "platform")],
            attributes: &[("access_logs.s3.enabled", "false")],
            client_token: Some("tok-1"),
        },
        LifecycleCase {
            case: "a configuration archive only, in two subnets",
            name: "a",
            subnets: 2,
            config_file: None,
            config_archive: Some(b"PK\x03\x04archive-bytes"),
            customer_kms_key_arn: None,
            tags: &[],
            attributes: &[],
            client_token: None,
        },
        LifecycleCase {
            case: "both halves of the configuration and a customer KMS key",
            name: "both-halves-proxy",
            subnets: 1,
            config_file: Some(b"admin:\n  address: {}\n"),
            config_archive: Some(b"PK\x03\x04second-archive"),
            customer_kms_key_arn: Some(KMS_KEY_ARN),
            tags: &[("env", "prod")],
            attributes: &[],
            client_token: Some("tok-3"),
        },
        LifecycleCase {
            case: "the longest name the model allows",
            name: "abcdefghij-klmnopqrst-uvwxyz0123",
            subnets: 3,
            config_file: Some(b"x"),
            config_archive: None,
            customer_kms_key_arn: None,
            tags: &[],
            attributes: &[("deletion_protection.enabled", "true")],
            client_token: None,
        },
    ];

    let emulator = Emulator::new();
    let account = account_subnets(&emulator);
    assert!(
        account.len() >= 3,
        "the account's default VPC has a subnet in each zone of {REGION}, got {}",
        account.len()
    );

    for row in &cases {
        let case = row.case;
        let placed: Vec<AccountSubnet> = account.iter().take(row.subnets).cloned().collect();
        let subnet_ids: Vec<String> = placed.iter().map(|subnet| subnet.id.clone()).collect();
        let input = CreateProxyInput {
            name: row.name.to_string(),
            r#type: PROXY_TYPE.to_string(),
            proxy_version: "1.27".to_string(),
            role_arn: ROLE_ARN.to_string(),
            configuration: ProxyConfiguration {
                configuration_file: row.config_file.map(|bytes| ConfigurationFile {
                    configuration_bytes: bytes.to_vec(),
                }),
                configuration_archive: row.config_archive.map(|bytes| ConfigurationArchive {
                    configuration_bytes: bytes.to_vec(),
                }),
            },
            network_configuration: network_configuration(&subnet_ids),
            attributes: Some(
                row.attributes
                    .iter()
                    .map(|(key, value)| Attribute {
                        key: (*key).to_string(),
                        value: (*value).to_string(),
                    })
                    .collect(),
            ),
            customer_kms_key_arn: row.customer_kms_key_arn.map(str::to_string),
            tags: Some(
                row.tags
                    .iter()
                    .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
                    .collect::<HashMap<String, String>>(),
            ),
            client_token: row.client_token.map(str::to_string),
        };

        let answered = emulator.create(&input).await;
        assert_eq!(
            answered.status,
            200,
            "case {case:?}: CreateProxy expected 200, got {} with body {}",
            answered.status,
            answered.render()
        );
        assert_envelope(case, &answered);
        let created = answered.output::<CreateProxyOutput>(case);

        // The identity: an ARN of the modelled form over the request's own Region and the
        // emulator's account, carrying a generated id, and a DNS name that names the same
        // proxy.
        let arn = created.arn.clone().unwrap_or_default();
        let expected_prefix = format!(
            "arn:aws:elasticloadbalancing:{REGION}:{}:proxy/{}:",
            engine::EMULATOR_ACCOUNT_ID, row.name
        );
        assert!(
            arn.starts_with(&expected_prefix),
            "case {case:?}: expected an ARN under {expected_prefix:?}, got {arn:?}"
        );
        let id = id_of(&arn);
        assert!(
            is_proxy_id(&id),
            "case {case:?}: expected a generated proxy id, got {id:?} from {arn:?}"
        );
        let dns_name = created.dns_name.clone().unwrap_or_default();
        assert!(
            dns_name.contains(&id)
                && dns_name.ends_with(&format!(".elb-proxy.{REGION}.localhost")),
            "case {case:?}: expected a DNS name of the modelled form naming this proxy in a \
             zone this emulator may announce in, got {dns_name:?}"
        );

        // The members the request named, reported back.
        assert_eq!(
            (
                created.name.clone().unwrap_or_default(),
                created.r#type.clone().unwrap_or_default(),
                created.proxy_version.clone().unwrap_or_default(),
                created.role_arn.clone().unwrap_or_default(),
                created.customer_kms_key_arn.clone(),
            ),
            (
                row.name.to_string(),
                PROXY_TYPE.to_string(),
                "1.27".to_string(),
                ROLE_ARN.to_string(),
                row.customer_kms_key_arn.map(str::to_string),
            ),
            "case {case:?}: the create must report what it stored, got {created:?}"
        );
        assert!(
            created.created_at.is_some(),
            "case {case:?}: a created proxy carries the instant it was created, got {created:?}"
        );

        // A proxy is handed over while it is still being built.
        assert_eq!(
            status_code(&created.status),
            state::STATUS_CREATE_IN_PROGRESS,
            "case {case:?}: expected a proxy that is still being created, got {:?}",
            created.status
        );

        // The configuration metadata is taken over the bytes that were STORED.
        let metadata = created
            .configuration_metadata
            .clone()
            .unwrap_or_else(|| panic!("case {case:?}: a created proxy carries its metadata"));
        assert_eq!(
            (
                metadata.config_file_hash.clone(),
                metadata.config_archive_hash.clone()
            ),
            (
                row.config_file.map(sha256_hex),
                row.config_archive.map(sha256_hex)
            ),
            "case {case:?}: expected the SHA-256 of the submitted bytes, got {metadata:?}"
        );
        assert_eq!(
            (
                metadata.config_file_last_updated_at.is_some(),
                metadata.config_archive_last_updated_at.is_some()
            ),
            (row.config_file.is_some(), row.config_archive.is_some()),
            "case {case:?}: each half carries the instant it was stored exactly when it \
             exists, got {metadata:?}"
        );

        // The placement: one zone per subnet, as the owner of subnets reports it, in the
        // one VPC they all belong to.
        let vpc = created
            .network_configuration
            .clone()
            .unwrap_or_else(|| panic!("case {case:?}: a created proxy carries its network"))
            .vpc_configuration;
        assert_eq!(
            vpc.vpc_id.clone(),
            placed.first().map(|subnet| subnet.vpc_id.clone()),
            "case {case:?}: expected the VPC EC2 holds these subnets in, got {:?}",
            vpc.vpc_id
        );
        let reported: Vec<(String, String, Option<String>)> = vpc
            .availability_zones
            .iter()
            .map(|zone| {
                (
                    zone.subnet_id.clone(),
                    zone.zone_id.clone(),
                    zone.zone_name.clone(),
                )
            })
            .collect();
        let expected: Vec<(String, String, Option<String>)> = placed
            .iter()
            .map(|subnet| {
                (
                    subnet.id.clone(),
                    subnet.zone_id.clone(),
                    Some(subnet.zone_name.clone()),
                )
            })
            .collect();
        assert_eq!(
            reported, expected,
            "case {case:?}: expected the zones EC2 holds for these subnets, got {reported:?}"
        );
        assert_eq!(
            vpc.security_groups
                .iter()
                .map(|group| group.security_group_id.clone())
                .collect::<Vec<String>>(),
            vec!["sg-0123456789abcdef0".to_string()],
            "case {case:?}: the security groups the request named are the ones stored"
        );

        // GetProxy reports the same record, member for member.
        let read = emulator.read_proxy(case, &arn).await;
        assert_eq!(
            (
                read.arn.clone(),
                read.name.clone(),
                read.r#type.clone(),
                read.proxy_version.clone(),
                read.dns_name.clone(),
                read.role_arn.clone(),
                read.customer_kms_key_arn.clone(),
                read.created_at,
                format!("{:?}", read.network_configuration),
                format!("{:?}", read.configuration_metadata),
            ),
            (
                created.arn.clone(),
                created.name.clone(),
                created.r#type.clone(),
                created.proxy_version.clone(),
                created.dns_name.clone(),
                created.role_arn.clone(),
                created.customer_kms_key_arn.clone(),
                created.created_at,
                format!("{:?}", created.network_configuration),
                format!("{:?}", created.configuration_metadata),
            ),
            "case {case:?}: GetProxy must report the record the create stored, got {read:?}"
        );

        // The configuration contents come back as submitted, selected by the flags.
        for (flags, expect_file, expect_archive) in [
            ((Some(true), Some(true)), row.config_file, row.config_archive),
            ((Some(true), Some(false)), row.config_file, None),
            ((Some(false), Some(true)), None, row.config_archive),
            ((None, None), None, None),
        ] {
            let flag_case = format!("{case}: includeConfigFile/Archive {flags:?}");
            let answered = emulator.configuration_contents(&arn, flags.0, flags.1).await;
            assert_eq!(
                answered.status,
                200,
                "case {flag_case:?}: expected 200, got {} with body {}",
                answered.status,
                answered.render()
            );
            let contents = answered.output::<GetProxyConfigurationContentsOutput>(&flag_case);
            assert_eq!(
                (
                    contents.configuration_file_contents.clone(),
                    contents.configuration_archive_contents.clone(),
                ),
                (
                    expect_file.map(<[u8]>::to_vec),
                    expect_archive.map(<[u8]>::to_vec),
                ),
                "case {flag_case:?}: expected the stored bytes the flags asked for"
            );
            assert_eq!(
                format!("{:?}", contents.configuration_metadata),
                format!("{:?}", created.configuration_metadata),
                "case {flag_case:?}: the metadata is the proxy's own, whichever contents \
                 were asked for"
            );
            assert_eq!(
                contents.customer_kms_key_arn, created.customer_kms_key_arn,
                "case {flag_case:?}: the key the configuration is encrypted under is the \
                 proxy's own"
            );
        }

        // And the list reports the same proxy.
        let listed = emulator.listed(case, None).await;
        assert!(
            listed.contains(&arn),
            "case {case:?}: expected ListProxies to report {arn:?}, got {listed:?}"
        );
    }

    // Every row created its own proxy, and the list reports all of them in ARN order.
    let listed = emulator.listed("the whole account", None).await;
    let mut sorted = listed.clone();
    sorted.sort();
    assert_eq!(
        (listed.len(), listed.clone()),
        (cases.len(), sorted),
        "case \"the whole account\": expected one proxy per row, in ARN order, got {listed:?}"
    );
}

#[tokio::test]
async fn a_create_naming_a_subnet_no_one_holds_is_refused() {
    // A placement EC2 can speak for and rejects: the ids name no subnet of the account, so
    // there is no placement to store and nothing is created. The rows span what the rule
    // generalises over — one unresolvable id, several of them (the sentence agrees in
    // number), and a mix of one the account does hold with one it does not.
    let emulator = Emulator::new();
    let held: Vec<String> = account_subnets(&emulator)
        .into_iter()
        .take(1)
        .map(|subnet| subnet.id)
        .collect();
    let first_held = held.first().cloned().unwrap_or_default();
    let cases: Vec<(&str, Vec<String>, String)> = vec![
        (
            "one subnet no one holds",
            vec!["subnet-0000000000000dead".to_string()],
            "The subnet ID 'subnet-0000000000000dead' does not exist".to_string(),
        ),
        (
            "two subnets no one holds",
            vec![
                "subnet-0000000000000dead".to_string(),
                "subnet-0000000000000beef".to_string(),
            ],
            // EC2 refuses the whole read on the first id it cannot resolve, so that is the
            // id its sentence names — the relayed wording is EC2's, not one built here.
            "The subnet ID 'subnet-0000000000000dead' does not exist".to_string(),
        ),
        (
            "a subnet the account holds beside one it does not",
            vec![first_held, "subnet-0000000000000beef".to_string()],
            "The subnet ID 'subnet-0000000000000beef' does not exist".to_string(),
        ),
    ];

    for (case, subnets, message) in &cases {
        assert_refusal(
            case,
            &emulator
                .create(&create_input("unheld-subnets", subnets, b"listeners: []"))
                .await,
            400,
            "ValidationException",
            message,
        );
    }
    assert_eq!(
        emulator.listed("a refused placement", None).await,
        Vec::<String>::new(),
        "case \"a refused placement\": a create whose subnets name nothing stores nothing"
    );
}

#[tokio::test]
async fn a_create_reports_no_placement_when_there_is_no_ec2_to_ask() {
    // Nothing is refused on silence: with no EC2 mounted this service never learns whether
    // the subnets exist, so the proxy is created and the members a placement would have
    // filled are left unreported rather than invented — no VPC, and no zone for a subnet
    // nobody confirmed.
    let emulator = Emulator::built(false);
    let answered = emulator
        .create(&create_input(
            "no-ec2-proxy",
            &["subnet-0123456789abcdef0".to_string()],
            b"listeners: []",
        ))
        .await;
    assert_eq!(
        answered.status,
        200,
        "case \"no EC2 to ask\": expected 200, got {} with body {}",
        answered.status,
        answered.render()
    );
    let created = answered.output::<CreateProxyOutput>("no EC2 to ask");
    let network = created
        .network_configuration
        .clone()
        .expect("a created proxy carries its network");
    assert_eq!(
        (
            network.vpc_configuration.vpc_id.clone(),
            network.vpc_configuration.availability_zones.len(),
            network
                .vpc_configuration
                .security_groups
                .iter()
                .map(|group| group.security_group_id.clone())
                .collect::<Vec<String>>(),
        ),
        (None, 0, vec!["sg-0123456789abcdef0".to_string()]),
        "case \"no EC2 to ask\": expected no VPC and no zone, with the security groups the \
         request named, got {network:?}"
    );
    // And the proxy is real: the read reports the same unreported placement.
    let read = emulator
        .read_proxy("no EC2 to ask", &created.arn.clone().unwrap_or_default())
        .await;
    assert_eq!(
        format!("{:?}", read.network_configuration),
        format!("{:?}", created.network_configuration),
        "case \"no EC2 to ask\": the read reports the placement the create stored"
    );
}

#[tokio::test]
async fn a_proxy_becomes_active_once_the_clock_owes_it() {
    let emulator = Emulator::new();
    let subnets: Vec<String> = account_subnets(&emulator)
        .into_iter()
        .take(1)
        .map(|subnet| subnet.id)
        .collect();
    let answered = emulator
        .create(&create_input("settling-proxy", &subnets, b"listeners: []"))
        .await;
    let created = answered.output::<CreateProxyOutput>("a settling proxy");
    let arn = created.arn.clone().unwrap_or_default();
    assert_eq!(
        status_code(&created.status),
        state::STATUS_CREATE_IN_PROGRESS,
        "case \"a settling proxy\": a create hands back a proxy that is still being built"
    );

    // Look again until the clock has made the move due, rather than sleeping for it.
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let read = emulator.read_proxy("a settling proxy", &arn).await;
        if status_code(&read.status) == state::STATUS_ACTIVE {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case \"a settling proxy\": the proxy never became {}; the last read reported \
             {:?}",
            state::STATUS_ACTIVE,
            read.status
        );
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }

    // And the list reports the same status as the read, because both derive it from the one
    // stored record.
    let answered = emulator.list(None, None).await;
    let page = answered.output::<ListProxiesOutput>("a settling proxy");
    let summary = page
        .items
        .iter()
        .find(|summary| summary.arn.as_deref() == Some(arn.as_str()))
        .unwrap_or_else(|| panic!("the created proxy is listed, got {:?}", page.items));
    assert_eq!(
        status_code(&summary.status),
        state::STATUS_ACTIVE,
        "case \"a settling proxy\": the list reports the status the read reports, got {:?}",
        summary.status
    );
    assert!(
        summary
            .status
            .as_ref()
            .is_some_and(|status| status.reasons.is_empty()),
        "case \"a settling proxy\": an active proxy carries no status reason, got {:?}",
        summary.status
    );
}

#[tokio::test]
async fn a_name_is_unique_and_a_replayed_client_token_answers_with_the_first_proxy() {
    let emulator = Emulator::new();
    let subnets: Vec<String> = account_subnets(&emulator)
        .into_iter()
        .take(1)
        .map(|subnet| subnet.id)
        .collect();
    let mut input = create_input("idempotent-proxy", &subnets, b"listeners: []");
    input.client_token = Some("tok-replay".to_string());

    let first = emulator.create(&input).await;
    let first = first.output::<CreateProxyOutput>("the first create");
    let arn = first.arn.clone().unwrap_or_default();

    // The same call replayed: the same proxy, and no second one.
    let replay = emulator.create(&input).await;
    assert_eq!(
        replay.status,
        200,
        "case \"a replayed create\": expected 200, got {} with body {}",
        replay.status,
        replay.render()
    );
    let replayed = replay.output::<CreateProxyOutput>("a replayed create");
    assert_eq!(
        (replayed.arn.clone(), replayed.created_at),
        (first.arn.clone(), first.created_at),
        "case \"a replayed create\": expected the proxy the first call made"
    );
    assert_eq!(
        emulator.listed("a replayed create", None).await,
        vec![arn.clone()],
        "case \"a replayed create\": a replay creates no second proxy"
    );

    // The same token carrying a different proxy is a conflict rather than a replay. The
    // rows span what the submitted digest covers: a member of the proxy itself, and the
    // PLACEMENT it asked for.
    for (case, diverged) in [
        ("a token reused for a different proxy version", {
            let mut diverged = input.clone();
            diverged.proxy_version = "1.28".to_string();
            diverged
        }),
        ("a token reused for a different placement", {
            let mut diverged = input.clone();
            diverged
                .network_configuration
                .vpc_configuration
                .security_groups = vec![SecurityGroupDetails {
                security_group_id: "sg-00000000000000001".to_string(),
            }];
            diverged
        }),
    ] {
        assert_refusal(
            case,
            &emulator.create(&diverged).await,
            409,
            "ConflictException",
            "The client token tok-replay was used for a previous request with different \
             parameters. Retry the request with a new client token.",
        );
    }

    // A fresh token aimed at a name that is taken is a conflict too: "the name must be
    // unique within your account for the Region" (`CreateProxyRequest$name`).
    let mut same_name = input.clone();
    same_name.client_token = Some("tok-fresh".to_string());
    assert_refusal(
        "a name that is already taken",
        &emulator.create(&same_name).await,
        409,
        "ConflictException",
        "A proxy with the name idempotent-proxy already exists in this account.",
    );
    assert_eq!(
        emulator.listed("a name that is already taken", None).await,
        vec![arn],
        "case \"a name that is already taken\": a refused create stores nothing"
    );
}

#[tokio::test]
async fn a_page_carries_at_most_max_results_and_resumes_where_it_stopped() {
    let emulator = Emulator::new();
    let subnets: Vec<String> = account_subnets(&emulator)
        .into_iter()
        .take(1)
        .map(|subnet| subnet.id)
        .collect();
    let mut arns = Vec::new();
    for index in 0..5 {
        let answered = emulator
            .create(&create_input(
                &format!("paged-proxy-{index}"),
                &subnets,
                b"listeners: []",
            ))
            .await;
        let created = answered.output::<CreateProxyOutput>("a paged proxy");
        arns.push(created.arn.clone().unwrap_or_default());
    }
    arns.sort();

    // The page sizes span what the rule generalises over: one proxy per page, a page that
    // divides the store evenly, one that does not, exactly the whole store, more than the
    // store holds, and no `maxResults` at all.
    for max_results in [Some(1), Some(2), Some(3), Some(5), Some(100), None] {
        let case = format!("maxResults {max_results:?}");
        let listed = emulator.listed(&case, max_results).await;
        assert_eq!(
            listed, arns,
            "case {case:?}: following every nextToken must report each stored proxy once, \
             in ARN order"
        );
    }

    // The last page carries no token, whatever page size got there.
    let answered = emulator.list(Some(5), None).await;
    let page = answered.output::<ListProxiesOutput>("the last page");
    assert_eq!(
        (page.items.len(), page.next_token.clone()),
        (5, None),
        "case \"the last page\": a page that reports the whole store resumes nothing"
    );

    // A token this service did not mint names no page to resume.
    assert_refusal(
        "a nextToken this service did not mint",
        &emulator.list(None, Some("not-a-token".to_string())).await,
        400,
        "ValidationException",
        "The nextToken is not a pagination token this service issued.",
    );
}

#[tokio::test]
async fn a_deleted_proxy_is_gone_from_every_read_and_a_repeat_delete_answers_the_same() {
    let emulator = Emulator::new();
    let subnets: Vec<String> = account_subnets(&emulator)
        .into_iter()
        .take(1)
        .map(|subnet| subnet.id)
        .collect();
    let mut created = BTreeMap::new();
    for name in ["doomed-proxy", "surviving-proxy"] {
        let answered = emulator
            .create(&create_input(name, &subnets, b"listeners: []"))
            .await;
        let proxy = answered.output::<CreateProxyOutput>(name);
        created.insert(name, proxy.arn.clone().unwrap_or_default());
    }
    let doomed = created
        .get("doomed-proxy")
        .cloned()
        .unwrap_or_default();
    let surviving = created
        .get("surviving-proxy")
        .cloned()
        .unwrap_or_default();

    let answered = emulator.delete(&doomed).await;
    assert_eq!(
        answered.status,
        200,
        "case \"a delete\": expected 200, got {} with body {}",
        answered.status,
        answered.render()
    );
    let deleted = answered.output::<DeleteProxyOutput>("a delete");
    assert_eq!(
        (
            deleted.arn.clone(),
            deleted.name.clone(),
            status_code(&deleted.status)
        ),
        (
            doomed.clone(),
            "doomed-proxy".to_string(),
            state::STATUS_DELETE_IN_PROGRESS.to_string()
        ),
        "case \"a delete\": expected the identity of the proxy it deleted"
    );

    // Every read of it is now a 404, and the list no longer reports it.
    assert_refusal(
        "a read of a deleted proxy",
        &emulator.get(&doomed).await,
        404,
        "ResourceNotFoundException",
        &state::proxy_not_found_message(&doomed),
    );
    assert_refusal(
        "the configuration of a deleted proxy",
        &emulator
            .configuration_contents(&doomed, Some(true), None)
            .await,
        404,
        "ResourceNotFoundException",
        &state::proxy_not_found_message(&doomed),
    );
    assert_eq!(
        emulator.listed("a delete", None).await,
        vec![surviving.clone()],
        "case \"a delete\": the list reports the proxies that are left"
    );

    // `DeleteProxy` is `@idempotent`: a repeat answers the same identity, out of what the
    // account still knows about the proxy it deleted.
    let repeat = emulator.delete(&doomed).await;
    assert_eq!(
        repeat.status,
        200,
        "case \"a repeated delete\": expected 200, got {} with body {}",
        repeat.status,
        repeat.render()
    );
    let repeated = repeat.output::<DeleteProxyOutput>("a repeated delete");
    assert_eq!(
        (repeated.arn.clone(), repeated.name.clone()),
        (deleted.arn.clone(), deleted.name.clone()),
        "case \"a repeated delete\": expected the identity the first delete reported"
    );

    // And a delete aimed at a proxy this account never held names no identity to report —
    // the operation's output requires the `arn` and `name` of the proxy it deleted, and the
    // model declares no not-found error for it — so it is refused. The rows span a
    // well-formed identifier of this account that names no proxy, and one whose name part is
    // longer than a proxy's name can be.
    for (case, identifier) in [
        ("a proxy this account never held", "never-held".to_string()),
        (
            "an identifier naming an impossible proxy",
            "x".repeat(33),
        ),
    ] {
        let never_held = format!(
            "arn:aws:elasticloadbalancing:{REGION}:{}:proxy/{identifier}:0123456789abcdef",
            engine::EMULATOR_ACCOUNT_ID
        );
        assert_refusal(
            case,
            &emulator.delete(&never_held).await,
            400,
            "ValidationException",
            &state::proxy_identifier_refusal_message(&never_held),
        );
    }

    // The proxy that was not deleted is still there, and still readable.
    assert_eq!(
        emulator.listed("after the refused deletes", None).await,
        vec![surviving],
        "case \"after the refused deletes\": a refused delete removes nothing"
    );
}

#[tokio::test]
async fn a_create_naming_more_than_this_service_admits_is_refused() {
    // The model bounds the configuration bytes and the tag map, but leaves `subnets`,
    // `securityGroups` and `attributes` without a maximum — and each is work a create does
    // and state it keeps. Each therefore has a ceiling, and the rows span one list past it
    // at a time, so no row passes because another one is also too long.
    let emulator = Emulator::new();
    let subnets: Vec<String> = account_subnets(&emulator)
        .into_iter()
        .take(1)
        .map(|subnet| subnet.id)
        .collect();
    let subnet_member = "networkConfiguration.vpcConfiguration.subnets";
    let group_member = "networkConfiguration.vpcConfiguration.securityGroups";

    // (case, the member the row makes too long, its ceiling, the input it sends)
    let mut cases: Vec<(&str, &str, usize, CreateProxyInput)> = Vec::new();

    let mut too_many_subnets = create_input("too-many-subnets", &subnets, b"listeners: []");
    too_many_subnets
        .network_configuration
        .vpc_configuration
        .subnets = (0..=state::MAX_SUBNETS_PER_PROXY)
        .map(|index| SubnetDetails {
            subnet_id: format!("subnet-{index:017}"),
        })
        .collect();
    cases.push((
        "one subnet past the ceiling",
        subnet_member,
        state::MAX_SUBNETS_PER_PROXY,
        too_many_subnets,
    ));

    let mut too_many_groups = create_input("too-many-groups", &subnets, b"listeners: []");
    too_many_groups
        .network_configuration
        .vpc_configuration
        .security_groups = (0..=state::MAX_SECURITY_GROUPS_PER_PROXY)
        .map(|index| SecurityGroupDetails {
            security_group_id: format!("sg-{index:017}"),
        })
        .collect();
    cases.push((
        "one security group past the ceiling",
        group_member,
        state::MAX_SECURITY_GROUPS_PER_PROXY,
        too_many_groups,
    ));

    let mut too_many_attributes = create_input("too-many-attributes", &subnets, b"listeners: []");
    too_many_attributes.attributes = Some(
        (0..=state::MAX_ATTRIBUTES_PER_PROXY)
            .map(|index| Attribute {
                key: format!("attribute.{index}"),
                value: "set".to_string(),
            })
            .collect(),
    );
    cases.push((
        "one attribute past the ceiling",
        "attributes",
        state::MAX_ATTRIBUTES_PER_PROXY,
        too_many_attributes,
    ));

    for (case, member, limit, input) in &cases {
        assert_refusal(
            case,
            &emulator.create(input).await,
            400,
            "ValidationException",
            &state::list_too_long_message(member, *limit),
        );
    }
    assert_eq!(
        emulator.listed("a list past the ceiling", None).await,
        Vec::<String>::new(),
        "case \"a list past the ceiling\": a refused create stores nothing"
    );

    // And a request AT each ceiling is served: the bound refuses what is past it, not what
    // reaches it. The subnets are the account's own, repeated to the ceiling, so what is
    // being asserted is the length rule rather than the placement.
    let mut at_the_ceiling = create_input("at-the-ceiling", &subnets, b"listeners: []");
    at_the_ceiling
        .network_configuration
        .vpc_configuration
        .security_groups = (0..state::MAX_SECURITY_GROUPS_PER_PROXY)
        .map(|index| SecurityGroupDetails {
            security_group_id: format!("sg-{index:017}"),
        })
        .collect();
    let answered = emulator.create(&at_the_ceiling).await;
    assert_eq!(
        answered.status,
        200,
        "case \"a list at the ceiling\": expected 200, got {} with body {}",
        answered.status,
        answered.render()
    );
}

#[tokio::test]
async fn a_create_past_the_proxies_per_account_ceiling_is_refused() {
    // The store is bounded: a caller cannot grow it without end, because every record holds
    // the configuration bytes the create submitted. Past the ceiling the create is the
    // modelled `ServiceQuotaExceededException`, and nothing is stored.
    let emulator = Emulator::new();
    let subnets: Vec<String> = account_subnets(&emulator)
        .into_iter()
        .take(1)
        .map(|subnet| subnet.id)
        .collect();
    for index in 0..state::MAX_PROXIES_PER_ACCOUNT {
        let answered = emulator
            .create(&create_input(
                &format!("quota-proxy-{index}"),
                &subnets,
                b"listeners: []",
            ))
            .await;
        assert_eq!(
            answered.status,
            200,
            "case \"filling the store\": create {index} expected 200, got {} with body {}",
            answered.status,
            answered.render()
        );
    }

    let refused = emulator
        .create(&create_input("one-too-many", &subnets, b"listeners: []"))
        .await;
    assert_refusal(
        "a create past the ceiling",
        &refused,
        402,
        "ServiceQuotaExceededException",
        &format!(
            "You have reached the maximum number of proxies ({}) allowed for this account.",
            state::MAX_PROXIES_PER_ACCOUNT
        ),
    );
    // The refusal names the resource the caller asked for and the service that bounds it.
    for named in ["one-too-many", "proxy", "elasticloadbalancing"] {
        assert!(
            refused.mentions(named),
            "case \"a create past the ceiling\": expected the refusal to name {named:?}, got {}",
            refused.render()
        );
    }
    assert_eq!(
        emulator.listed("a create past the ceiling", None).await.len(),
        state::MAX_PROXIES_PER_ACCOUNT,
        "case \"a create past the ceiling\": a refused create stores nothing"
    );
}

#[tokio::test]
async fn a_create_that_submits_no_configuration_is_refused() {
    // `configuration` is `@required`, but both of its own members are optional, so the one
    // request the model cannot refuse on its own is the one that names neither half: a
    // proxy runs the configuration it was created with, and this one submits none.
    let emulator = Emulator::new();
    let subnets: Vec<String> = account_subnets(&emulator)
        .into_iter()
        .take(1)
        .map(|subnet| subnet.id)
        .collect();
    let mut input = create_input("no-configuration", &subnets, b"ignored");
    input.configuration = ProxyConfiguration::default();
    assert_refusal(
        "a create submitting neither configuration half",
        &emulator.create(&input).await,
        400,
        "ValidationException",
        "Member must specify configurationFile, configurationArchive, or both",
    );
    assert_eq!(
        emulator
            .listed("a create submitting neither configuration half", None)
            .await,
        Vec::<String>::new(),
        "case \"a create submitting neither configuration half\": a refused create stores \
         nothing"
    );
}
