// SPDX-License-Identifier: CC0-1.0

//! An `AWS::ElastiCache::ServerlessCache` a stack declares is created by Amazon
//! ElastiCache's own `CreateServerlessCache`, so the engine-version catalog that
//! operation holds a `MajorEngineVersion` against decides the stack's fate too.
//!
//! The rule under test: **a declared resource is created through the owning service's own
//! create, so a property that create refuses fails the resource — a stack created with
//! `OnFailure=ROLLBACK` then settles in `ROLLBACK_COMPLETE` with nothing left behind — and
//! a property it serves is persisted by that service and read back from it.** For this
//! property the owning service's rule is the published engine-version catalog
//! (`DescribeCacheEngineVersions`): a `MajorEngineVersion` naming a version that catalog
//! publishes for the declared `Engine`, or the line one of its versions belongs to, is
//! served; one it publishes nothing for is the incompatible `Engine` /
//! `MajorEngineVersion` pair, refused HTTP 400 `InvalidParameterCombination`.
//!
//! What this suite asserts is that the TWO legs agree: for every row it calls
//! `CreateServerlessCache` directly and deploys the same engine and version through a
//! stack, and the stack's terminal status has to follow the direct verdict — the refusal's
//! own sentence being what CloudFormation records as the failed resource's status reason.
//! Three crates have to agree for that to hold (CloudFormation makes the call, ElastiCache
//! serves the cache and publishes the catalog, Amazon EC2 owns the subnets and the security
//! group the cache is placed in), so the suite lives here.
//!
//! The rows differ along what the rule generalises over: which engine the template
//! declares, the FORM of the version (a major line, a line with a minor component, a line
//! naming an exact published release) and which side of the catalog it falls on — one line
//! above what the engine publishes, one below it, and one far past every engine. No row's
//! verdict is written in this file: each is READ from the live catalog, so a row cannot
//! pass by agreeing with a literal here, and nothing reaches into either service's state —
//! a cache exists only because `DescribeServerlessCaches` reported it, and a subnet only
//! because Amazon EC2 minted it.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytes::Bytes;
use smithy_server_runtime::MultiServiceRouter;

use crate::query_wire::{element, elements, form_encode, opt_element};

/// The region every request here is signed for, and so the region the stack's resources
/// belong to.
const REGION: &str = "us-east-1";

/// The API versions each of the three wires carries beside `Action`.
const CLOUDFORMATION_API_VERSION: &str = "2010-05-15";
const ELASTICACHE_API_VERSION: &str = "2015-02-02";
const EC2_API_VERSION: &str = "2016-11-15";

/// How long the suite is willing to wait for a stack operation to settle, and how often it
/// looks again. Generous: the stack's own clock-owed transition and the created cache's
/// provisioning span both have to come due, and the suite waits for the CONDITION (the
/// stack having settled) rather than for a fixed time.
const SETTLE_DEADLINE: Duration = Duration::from_secs(60);
const LOOK_AGAIN_AFTER: Duration = Duration::from_millis(100);

/// The logical id every template below declares its cache under.
const CACHE_LOGICAL_ID: &str = "Cache";

/// The emulator with the three services this suite exercises, mounted on ONE engine exactly
/// as `core/router/src/lib.rs` mounts them.
fn build_router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(
        service_com_amazonaws_cloudformation_cloudformation::EmulatedService::new(Arc::clone(
            &engine,
        )),
    );
    router.register_service(service_com_amazonaws_ec2_amazonec2::EmulatedService::new(
        Arc::clone(&engine),
    ));
    router.register_service(
        service_com_amazonaws_elasticache_amazonelasticachev9::EmulatedService::new(engine),
    );
    router
}

/// A SigV4 `Authorization` header whose credential scope names `service`, which is what
/// routes the request. The signature is never checked: request authentication is off.
fn authorization(service: &str) -> String {
    format!(
        "AWS4-HMAC-SHA256 Credential=AKIAIOSFODNN7EXAMPLE/20260101/{REGION}/{service}/aws4_request, \
         SignedHeaders=host, Signature=0000000000000000000000000000000000000000000000000000000000000000"
    )
}

/// Call one query-protocol operation of `service`, at `version`, with these form members.
async fn query(
    router: &MultiServiceRouter,
    service: &str,
    version: &str,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    let mut body = format!("Action={action}&Version={version}");
    for (key, value) in members {
        body.push('&');
        body.push_str(&form_encode(key));
        body.push('=');
        body.push_str(&form_encode(value));
    }
    let request = http::Request::builder()
        .method("POST")
        .uri("/")
        .header("host", format!("{service}.{REGION}.amazonaws.com"))
        .header("content-type", "application/x-www-form-urlencoded")
        .header("authorization", authorization(service))
        .body(Bytes::from(body))
        .expect("a well-formed request");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    (status, String::from_utf8_lossy(response.body()).to_string())
}

/// Call one CloudFormation operation over its awsQuery wire.
async fn cloudformation(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    query(
        router,
        "cloudformation",
        CLOUDFORMATION_API_VERSION,
        action,
        members,
    )
    .await
}

/// Call one Amazon ElastiCache operation over its awsQuery wire.
async fn elasticache(
    router: &MultiServiceRouter,
    action: &str,
    members: &[(&str, &str)],
) -> (u16, String) {
    query(router, "elasticache", ELASTICACHE_API_VERSION, action, members).await
}

/// One Amazon EC2 action that must succeed, answered with its XML body.
async fn ec2(router: &MultiServiceRouter, action: &str, members: &[(&str, &str)]) -> String {
    let (status, body) = query(router, "ec2", EC2_API_VERSION, action, members).await;
    assert_eq!(
        status, 200,
        "setup: EC2 {action} must succeed, got {status} with body {body}"
    );
    body
}

/// The account's network for this suite, built through Amazon EC2's own operations, so every
/// identifier a template below hands ElastiCache is one the owner of those resources handed
/// out.
struct Network {
    subnets: Vec<String>,
    security_group: String,
}

/// Build [`Network`] with one subnet per zone and one security group.
async fn network(router: &MultiServiceRouter, zones: &[&str]) -> Network {
    let vpc = element(
        &ec2(router, "CreateVpc", &[("CidrBlock", "10.9.0.0/16")]).await,
        "vpcId",
    );
    let mut subnets = Vec::with_capacity(zones.len());
    for (index, zone) in zones.iter().enumerate() {
        let cidr = format!("10.9.{}.0/24", index + 1);
        let body = ec2(
            router,
            "CreateSubnet",
            &[
                ("VpcId", vpc.as_str()),
                ("CidrBlock", cidr.as_str()),
                ("AvailabilityZone", zone),
            ],
        )
        .await;
        subnets.push(element(&body, "subnetId"));
    }
    let security_group = element(
        &ec2(
            router,
            "CreateSecurityGroup",
            &[
                ("GroupName", "cfn-serverless-cache-versions"),
                ("GroupDescription", "caches a stack declares"),
                ("VpcId", vpc.as_str()),
            ],
        )
        .await,
        "groupId",
    );
    Network {
        subnets,
        security_group,
    }
}

/// Every `(engine, engine_version)` Amazon ElastiCache publishes, read over its own wire —
/// which is where this suite's verdict for a row comes from.
async fn published_catalog(router: &MultiServiceRouter) -> Vec<(String, String)> {
    let (status, body) = elasticache(
        router,
        "DescribeCacheEngineVersions",
        &[("MaxRecords", "100")],
    )
    .await;
    assert_eq!(
        status, 200,
        "setup: DescribeCacheEngineVersions must answer 200, got {status} with body {body}"
    );
    let engines = elements(&body, "Engine");
    let versions = elements(&body, "EngineVersion");
    assert_eq!(
        engines.len(),
        versions.len(),
        "setup: every published version must name its engine, got {engines:?} / {versions:?}"
    );
    assert!(
        !engines.is_empty(),
        "setup: this suite needs a published engine-version catalog, got {body}"
    );
    engines.into_iter().zip(versions).collect()
}

/// True when `catalog` publishes `version` for `engine`, or a version of the line `version`
/// names — the same reading `DescribeCacheEngineVersions` gives its own `EngineVersion`
/// filter, where a value naming only the leading components of a version names that line.
fn catalog_offers(catalog: &[(String, String)], engine: &str, version: &str) -> bool {
    catalog.iter().any(|(published_engine, published)| {
        published_engine == engine
            && (published == version
                || published
                    .strip_prefix(version)
                    .is_some_and(|rest| rest.starts_with('.')))
    })
}

/// The `"SubnetIds":[…]` / `"SecurityGroupIds":[…]` template members for these identifiers.
fn id_list(property: &str, ids: &[&str]) -> String {
    let quoted: Vec<String> = ids.iter().map(|id| format!("\"{id}\"")).collect();
    format!(r#","{property}":[{}]"#, quoted.join(","))
}

/// The template one row deploys: the declared cache alone, placed in the account's network,
/// on the engine and major version the row names.
fn template_of(network: &Network, cache_name: &str, engine: &str, version: &str) -> String {
    let subnets: Vec<&str> = network.subnets.iter().map(String::as_str).collect();
    format!(
        r#"{{"Resources":{{"{CACHE_LOGICAL_ID}":{{"Type":"AWS::ElastiCache::ServerlessCache","Properties":{{"ServerlessCacheName":"{cache_name}","Engine":"{engine}","MajorEngineVersion":"{version}"{}{}}}}}}}}}"#,
        id_list("SubnetIds", &subnets),
        id_list("SecurityGroupIds", &[network.security_group.as_str()]),
    )
}

/// Why a stack's resources failed, as CloudFormation records it on the stack's own events:
/// the reasons the owning service's refusal is quoted in.
async fn failure_reasons(router: &MultiServiceRouter, stack_name: &str) -> Vec<String> {
    let (_, body) =
        cloudformation(router, "DescribeStackEvents", &[("StackName", stack_name)]).await;
    elements(&body, "ResourceStatusReason")
}

/// The `DescribeStacks` body once the stack rests in a status that is not in progress, or the
/// last one read when the deadline passes. Waits for the CONDITION, looking again until the
/// stack has settled.
async fn settled_stack(router: &MultiServiceRouter, case: &str, stack_name: &str) -> String {
    let deadline = Instant::now() + SETTLE_DEADLINE;
    loop {
        let (status, body) =
            cloudformation(router, "DescribeStacks", &[("StackName", stack_name)]).await;
        assert_eq!(
            status, 200,
            "case {case:?}: expected HTTP 200 from DescribeStacks, got {status} with body {body}"
        );
        let settled = opt_element(&body, "StackStatus")
            .is_some_and(|stack_status| !stack_status.ends_with("_IN_PROGRESS"));
        if settled || Instant::now() >= deadline {
            return body;
        }
        tokio::time::sleep(LOOK_AGAIN_AFTER).await;
    }
}

/// Create the stack `stack_name` from `template`, with the rollback a failed resource unwinds
/// through, and answer its settled `DescribeStacks` body.
async fn create_and_settle(
    router: &MultiServiceRouter,
    case: &str,
    stack_name: &str,
    template: &str,
) -> String {
    let (status, body) = cloudformation(
        router,
        "CreateStack",
        &[
            ("StackName", stack_name),
            ("TemplateBody", template),
            ("OnFailure", "ROLLBACK"),
        ],
    )
    .await;
    assert_eq!(
        status, 200,
        "case {case:?}: expected HTTP 200 from CreateStack, got {status} with body {body}"
    );
    settled_stack(router, case, stack_name).await
}

/// `DescribeServerlessCaches` for one name, as the status and body a client reads.
async fn describe_cache(router: &MultiServiceRouter, name: &str) -> (u16, String) {
    elasticache(
        router,
        "DescribeServerlessCaches",
        &[("ServerlessCacheName", name)],
    )
    .await
}

/// `CreateServerlessCache` called DIRECTLY, which is the verdict the stack's leg has to
/// agree with.
async fn create_cache_directly(
    router: &MultiServiceRouter,
    name: &str,
    engine: &str,
    version: &str,
) -> (u16, String) {
    elasticache(
        router,
        "CreateServerlessCache",
        &[
            ("ServerlessCacheName", name),
            ("Engine", engine),
            ("MajorEngineVersion", version),
        ],
    )
    .await
}

/// One row: an engine and a `MajorEngineVersion` in one of the forms a request may name it
/// in. Whether the catalog offers it is not stated here — it is read from the catalog.
struct Row {
    case: &'static str,
    engine: &'static str,
    version: &'static str,
}

/// The rows. Each names the engine and the form of the version; the three that fall inside
/// the catalog differ in form (a line of several patch releases, a line naming one published
/// release, a major line of several published lines) and the four outside it differ in how
/// they miss it (one line above the engine's newest, one below its oldest, a minor line it
/// never had, and a version far past every engine).
///
/// Source of the forms: the engine-version catalog Amazon ElastiCache publishes through
/// `DescribeCacheEngineVersions`, read at the head of each test — not a literal here.
const ROWS: &[Row] = &[
    Row {
        case: "a Memcached line several published releases belong to",
        engine: "memcached",
        version: "1.6",
    },
    Row {
        case: "a Redis OSS line one published release belongs to",
        engine: "redis",
        version: "5.0",
    },
    Row {
        case: "a Valkey major line several published lines belong to",
        engine: "valkey",
        version: "9",
    },
    Row {
        case: "a Redis OSS major line above the newest one published",
        engine: "redis",
        version: "8",
    },
    Row {
        case: "a Valkey major line below the oldest one published",
        engine: "valkey",
        version: "6",
    },
    Row {
        case: "a Memcached minor line the engine never published",
        engine: "memcached",
        version: "1.9",
    },
    Row {
        case: "a version past every engine the catalog publishes",
        engine: "redis",
        version: "999.999",
    },
];

/// How Amazon ElastiCache words a refusal of an engine and major version that do not go
/// together. Written out rather than taken from the service's own helper: a test built from
/// that helper would pass whatever it said.
fn unsupported_sentence(version: &str) -> String {
    format!("Specified engine does not support major engine version ({version}).")
}

/// How that service words the not-found for a cache it does not hold, which is what must
/// answer for every name a refused row asked for.
fn not_found_sentence(name: &str) -> String {
    format!("Serverless cache with name {name} not found.")
}

/// The names a row's two legs use, which are per-row so no leg sees another's cache.
fn row_names(row: &Row) -> (String, String, String) {
    let slug = format!("{}-{}", row.engine, row.version.replace('.', "-"));
    (
        format!("mev-direct-{slug}"),
        format!("mev-cfn-{slug}"),
        format!("mev-stack-{slug}"),
    )
}

#[tokio::test]
async fn the_published_catalog_decides_a_direct_create_and_a_declared_cache_alike() {
    let router = build_router();
    let network = network(&router, &["us-east-1a", "us-east-1b"]).await;
    let catalog = published_catalog(&router).await;

    for row in ROWS {
        let case = row.case;
        let offered = catalog_offers(&catalog, row.engine, row.version);
        let (direct_name, declared_name, stack_name) = row_names(row);

        // Leg one: the owning service's own create, which is the verdict the catalog gives.
        let (status, body) =
            create_cache_directly(&router, &direct_name, row.engine, row.version).await;
        if offered {
            assert_eq!(
                status, 200,
                "case {case:?}: the catalog offers {} {}, so the direct create must serve it, \
                 got {status} with body {body}",
                row.engine, row.version
            );
        } else {
            assert_eq!(
                status, 400,
                "case {case:?}: the catalog offers no {} {}, so the direct create must refuse \
                 it, got {status} with body {body}",
                row.engine, row.version
            );
            assert_eq!(
                opt_element(&body, "Code").as_deref(),
                Some("InvalidParameterCombination"),
                "case {case:?}: expected the incompatible-pair code, got {body}"
            );
            assert_eq!(
                opt_element(&body, "Message").as_deref(),
                Some(unsupported_sentence(row.version).as_str()),
                "case {case:?}: expected the refusal sentence, got {body}"
            );
        }

        // Leg two: the same engine and version declared in a template. THE RULE: the stack's
        // resource is created through that same operation, so the two legs cannot disagree.
        let template = template_of(&network, &declared_name, row.engine, row.version);
        let stack = create_and_settle(&router, case, &stack_name, &template).await;
        let expected_status = if offered {
            "CREATE_COMPLETE"
        } else {
            "ROLLBACK_COMPLETE"
        };
        assert_eq!(
            opt_element(&stack, "StackStatus").as_deref(),
            Some(expected_status),
            "case {case:?}: expected the stack to settle in {expected_status} because the \
             direct create answered {status}, got {stack} with the failure reasons {:?}",
            failure_reasons(&router, &stack_name).await
        );

        let (reported_status, reported) = describe_cache(&router, &declared_name).await;
        if offered {
            // The cache the completed stack claims is one that service holds, running the
            // version the template declared.
            assert_eq!(
                reported_status, 200,
                "case {case:?}: expected ElastiCache to report the cache the stack created, \
                 got {reported_status} with body {reported}"
            );
            assert_eq!(
                opt_element(&reported, "MajorEngineVersion").as_deref(),
                Some(row.version),
                "case {case:?}: expected the declared major version to be persisted, got \
                 {reported}"
            );
            assert_eq!(
                opt_element(&reported, "Engine").as_deref(),
                Some(row.engine),
                "case {case:?}: expected the declared engine to be persisted, got {reported}"
            );
            // The full version the cache runs is that service's own statement about the
            // declared line, so it is a version OF that line.
            let full = opt_element(&reported, "FullEngineVersion").unwrap_or_default();
            assert!(
                full == row.version || full.starts_with(&format!("{}.", row.version)),
                "case {case:?}: expected a full engine version of the declared line, got \
                 {full:?} in {reported}"
            );
        } else {
            // And a refused declaration leaves nothing behind: the name resolves to no
            // cache at all, worded as that service words its own not-found.
            assert_eq!(
                reported_status, 404,
                "case {case:?}: expected no cache to be left behind, got {reported_status} \
                 with body {reported}"
            );
            assert_eq!(
                opt_element(&reported, "Code").as_deref(),
                Some("ServerlessCacheNotFoundFault"),
                "case {case:?}: expected the modelled not-found code, got {reported}"
            );
            assert_eq!(
                opt_element(&reported, "Message").as_deref(),
                Some(not_found_sentence(&declared_name).as_str()),
                "case {case:?}: expected that service's own not-found sentence, got {reported}"
            );
            // The reason the resource failed is the refusal the owning service answered,
            // quoted as it worded it.
            let expected_reason = unsupported_sentence(row.version);
            let reasons = failure_reasons(&router, &stack_name).await;
            assert!(
                reasons.iter().any(|reason| reason.contains(&expected_reason)),
                "case {case:?}: expected a failure reason quoting {expected_reason:?}, got \
                 {reasons:?}"
            );
        }
    }
}
