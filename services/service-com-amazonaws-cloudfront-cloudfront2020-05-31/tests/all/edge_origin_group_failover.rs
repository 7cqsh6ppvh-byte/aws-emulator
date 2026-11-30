// SPDX-License-Identifier: CC0-1.0

//! ORIGIN FAILOVER at the address a deployed distribution PUBLISHES: a behaviour that targets an
//! origin GROUP is served from the group's secondary origin when the primary does not serve it.
//!
//! RULE, the two halves one viewer request needs:
//!
//! * `Distribution$DomainName` is "the distribution's CloudFront domain name. For example:
//!   `d111111abcdef8.cloudfront.net`" — the value a client DIALS, composing
//!   `<scheme>://<DomainName>/<object>` from it — so the published value is an address THIS
//!   emulator answers viewer requests on ([`is_published_edge_address`]), and every row below is
//!   dialled at the value its distribution published and nowhere else;
//! * and the origin the request is fetched from is the one its behaviour's `TargetOriginId`
//!   names, which may be an origin GROUP: "an origin group includes two origins (a primary origin
//!   and a secondary origin to failover to) and a failover criteria that you specify … CloudFront
//!   will failover from the primary origin to the secondary origin under the failover conditions
//!   that you've chosen". `FailoverCriteria$StatusCodes` is "the status codes that, when returned
//!   from the primary origin, will trigger CloudFront to failover to the second origin", and an
//!   origin CloudFront can get no response out of at all is the other such condition — so the
//!   viewer is answered by the SECONDARY in those two cases and by the primary in every other,
//!   and a behaviour that targets a single origin has nothing to fall back to.
//!
//! The rows span what the rule generalises over: WHY the primary did not serve the request (it
//! answered an error status, and it could not be reached at all), whether the group's criteria
//! NAME that status, whether the target is a group or a single origin, how many entries the
//! submitted member list carries (a group is two origins, and a list carrying more is refused
//! before anything is stored), and the viewer's METHOD — failover is performed for `GET`, `HEAD`
//! and `OPTIONS` requests, so a request on another method is answered by the origin it was sent
//! to even where the criteria would otherwise fall back.
//!
//! Nothing here fixes what the ORIGINS answer. The status Amazon S3 gives a read of a key it does
//! not hold is read off a CONTROL distribution over that same bucket as a single origin, and the
//! status CloudFront gives an origin it cannot reach off a control over the unreachable origin
//! alone — so each row is held against an answer this emulator produced rather than against a
//! constant written here.
//!
//! The harness is the siblings' own, reused rather than copied:
//! [`crate::edge_signed_s3_origin`] mounts CloudFront and Amazon S3 over ONE engine and addresses
//! a bucket as an origin, [`crate::edge_signed_access`] owns the managed cache policy and the
//! shape of one viewer's answer, and [`crate::distribution_lifecycle`] owns the control-plane call
//! and the deployment poll loop.

use std::sync::Arc;

use smithy_server_runtime::{EmbeddedEmulator, MultiServiceRouter};

use crate::distribution_lifecycle::{
    awaited_deployment, call, is_published_edge_address, API_VERSION,
};
use crate::edge_signed_access::{Viewed, CACHING_DISABLED};
use crate::edge_signed_s3_origin::{mounted, origin_domain};

/// The Region the origin buckets are created in, which is the Region
/// [`origin_domain`] addresses them at.
const REGION: &str = "us-east-1";

/// The bucket that holds NOTHING the rows ask for, so a read of it is the error status Amazon S3
/// gives a key it does not hold: the PRIMARY origin of the groups under test.
const EMPTY_BUCKET: &str = "cloudfront-origin-group-primary";

/// The bucket that holds the object, so a read of it is served: the SECONDARY origin.
const SERVING_BUCKET: &str = "cloudfront-origin-group-secondary";

/// The object the viewer asks for, which only [`SERVING_BUCKET`] holds, and its bytes — what an
/// answer the SECONDARY origin produced carries and no other answer does.
const OBJECT_KEY: &str = "group/object.txt";
const SECONDARY_BODY: &str = "the secondary origin's own bytes";

/// A host nothing in this emulator serves, used as an origin CloudFront gets no response out of.
const UNREACHABLE_ORIGIN_HOST: &str = "origin-nothing-serves.example.com";

/// The origin ids the configurations give their origins, and the group over them.
const PRIMARY_ID: &str = "primary";
const SECONDARY_ID: &str = "secondary";
const GROUP_ID: &str = "failover-group";

/// A member Amazon S3's error document carries, so a row can say the answer it received is the
/// ORIGIN's own error rather than the object or a page CloudFront produced.
const ORIGIN_ERROR_ENVELOPE: &str = "<Code>";

/// The statuses Amazon S3 can answer a read of a key it does not hold with: `404` when the reader
/// may list the bucket and `403` when it may not (Amazon S3 "Error responses"). WHICH of them this
/// origin gives is read off a control distribution rather than fixed here, and a group that is to
/// fall back on it names both.
const ABSENT_KEY_STATUSES: [u16; 2] = [403, 404];

/// Statuses no row's origin answers, so a group whose criteria name only these falls back for
/// nothing the primary ANSWERS: the gateway errors `FailoverCriteria` is documented over
/// ("CloudFront … failover … 500, 502, 503, or 504").
const GATEWAY_STATUSES: [u16; 4] = [500, 502, 503, 504];

// ---------------------------------------------------------------------------
// The emulator: CloudFront plus the object store its origins live in
// ---------------------------------------------------------------------------

/// CloudFront and Amazon S3 over ONE shared engine, mounted through the one two-service
/// constructor this target has. A viewer presents no credential, so what admits the edge's origin
/// fetch is each bucket's own policy.
struct Emulator {
    router: MultiServiceRouter,
    callback: EmbeddedEmulator,
}

impl Emulator {
    fn new() -> Self {
        let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
        let router = mounted(&engine, false);
        let callback = EmbeddedEmulator::from_router(router.clone());
        Self { router, callback }
    }

    /// The Amazon S3 client over the in-process callback, so the objects this suite stages are the
    /// ones the edge's origin fetch reads.
    fn s3(&self) -> ::aws_sdk_s3::Client {
        service_common::s3_client::s3_client(&self.callback, REGION)
    }

    /// Both buckets, publicly readable, with the object in the SERVING one alone.
    async fn staged_origins(&self) {
        let s3 = self.s3();
        for bucket in [EMPTY_BUCKET, SERVING_BUCKET] {
            s3.create_bucket()
                .bucket(bucket)
                .send()
                .await
                .unwrap_or_else(|error| panic!("creating {bucket} must succeed, got {error:?}"));
            s3.put_public_access_block()
                .bucket(bucket)
                .public_access_block_configuration(
                    ::aws_sdk_s3::types::PublicAccessBlockConfiguration::builder()
                        .block_public_acls(false)
                        .ignore_public_acls(false)
                        .block_public_policy(false)
                        .restrict_public_buckets(false)
                        .build(),
                )
                .send()
                .await
                .unwrap_or_else(|error| {
                    panic!("the public access settings of {bucket} must be stored, got {error:?}")
                });
            s3.put_bucket_policy()
                .bucket(bucket)
                .policy(format!(
                    "{{\"Version\":\"2012-10-17\",\"Statement\":[\
                     {{\"Sid\":\"PublicRead\",\"Effect\":\"Allow\",\"Principal\":\"*\",\
                     \"Action\":\"s3:GetObject\",\"Resource\":\"arn:aws:s3:::{bucket}/*\"}}]}}"
                ))
                .send()
                .await
                .unwrap_or_else(|error| {
                    panic!("the policy of {bucket} must be stored, got {error:?}")
                });
        }
        s3.put_object()
            .bucket(SERVING_BUCKET)
            .key(OBJECT_KEY)
            .content_type("text/plain")
            .body(::aws_sdk_s3::primitives::ByteStream::from(
                SECONDARY_BODY.as_bytes().to_vec(),
            ))
            .send()
            .await
            .unwrap_or_else(|error| {
                panic!("putting {SERVING_BUCKET}/{OBJECT_KEY} must succeed, got {error:?}")
            });
    }
}

// ---------------------------------------------------------------------------
// The configurations
// ---------------------------------------------------------------------------

/// One `Origin` over the bucket `bucket`, addressed at its REST endpoint.
fn bucket_origin(id: &str, bucket: &str) -> String {
    format!(
        "<Origin><Id>{id}</Id><DomainName>{}</DomainName>\
         <S3OriginConfig><OriginAccessIdentity></OriginAccessIdentity></S3OriginConfig>\
         </Origin>",
        origin_domain(bucket)
    )
}

/// One `Origin` at a host nothing serves: a custom origin, whose protocol policy addresses it
/// over the scheme a bucket endpoint is reached on, so what refuses the fetch is that nothing
/// answers there.
fn unreachable_origin(id: &str) -> String {
    format!(
        "<Origin><Id>{id}</Id><DomainName>{UNREACHABLE_ORIGIN_HOST}</DomainName>\
         <CustomOriginConfig><HTTPPort>80</HTTPPort><HTTPSPort>443</HTTPSPort>\
         <OriginProtocolPolicy>https-only</OriginProtocolPolicy></CustomOriginConfig>\
         </Origin>"
    )
}

/// The `OriginGroups` element: one group over the origins `members` names, in that order,
/// falling back for the statuses `statuses` names.
fn origin_groups(statuses: &[u16], members: &[&str]) -> String {
    let codes: String = statuses
        .iter()
        .map(|status| format!("<StatusCode>{status}</StatusCode>"))
        .collect();
    let items: String = members
        .iter()
        .map(|member| format!("<OriginGroupMember><OriginId>{member}</OriginId></OriginGroupMember>"))
        .collect();
    format!(
        "<OriginGroups><Quantity>1</Quantity><Items><OriginGroup>\
         <Id>{GROUP_ID}</Id>\
         <FailoverCriteria><StatusCodes><Quantity>{}</Quantity><Items>{codes}</Items>\
         </StatusCodes></FailoverCriteria>\
         <Members><Quantity>{}</Quantity><Items>{items}</Items></Members>\
         </OriginGroup></Items></OriginGroups>",
        statuses.len(),
        members.len(),
    )
}

/// The members a group under test carries: the primary first, then the secondary it falls back
/// to — the two origins a group HAS.
const FAILOVER_PAIR: [&str; 2] = [PRIMARY_ID, SECONDARY_ID];

/// One whole `DistributionConfig`: the origins `origins` carries, the groups `groups` carries
/// (none at all for a single-origin control), and one behaviour targeting `target`.
///
/// Every row allows every method a client can send, so the method rows differ in the METHOD the
/// viewer used and in nothing else; the managed `CachingDisabled` policy holds nothing, so no
/// row is answered out of another request's cache entry.
fn config_xml(caller_reference: &str, origins: &[String], groups: &str, target: &str) -> String {
    format!(
        "<DistributionConfig xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         <CallerReference>{caller_reference}</CallerReference>\
         <Origins><Quantity>{}</Quantity><Items>{}</Items></Origins>\
         {groups}\
         <DefaultCacheBehavior><TargetOriginId>{target}</TargetOriginId>\
         <ViewerProtocolPolicy>allow-all</ViewerProtocolPolicy>\
         <AllowedMethods><Quantity>7</Quantity><Items>\
         <Method>GET</Method><Method>HEAD</Method><Method>OPTIONS</Method>\
         <Method>PUT</Method><Method>PATCH</Method><Method>POST</Method>\
         <Method>DELETE</Method></Items>\
         <CachedMethods><Quantity>2</Quantity>\
         <Items><Method>GET</Method><Method>HEAD</Method></Items></CachedMethods>\
         </AllowedMethods>\
         <CachePolicyId>{CACHING_DISABLED}</CachePolicyId>\
         </DefaultCacheBehavior>\
         <CacheBehaviors><Quantity>0</Quantity></CacheBehaviors>\
         <Comment>{caller_reference}</Comment>\
         <Enabled>true</Enabled>\
         </DistributionConfig>",
        origins.len(),
        origins.concat(),
    )
}

/// Create one distribution, wait for the clock to deploy it, and answer the `DomainName` it
/// published — which is asserted to be an address this emulator answers on, because that is the
/// only value a viewer below is given to dial.
async fn deployed(
    router: &MultiServiceRouter,
    case: &str,
    origins: &[String],
    groups: &str,
    target: &str,
) -> String {
    let created = call(
        router,
        "POST",
        &format!("/{API_VERSION}/distribution"),
        Some(&config_xml(case, origins, groups, target)),
        None,
    )
    .await;
    assert_eq!(
        created.status, 201,
        "case {case}: expected HTTP 201 from CreateDistribution, got {} with {}",
        created.status, created.raw
    );
    let id = created
        .root()
        .find_text("Id")
        .unwrap_or_default()
        .to_string();
    let domain = created
        .root()
        .find_text("DomainName")
        .unwrap_or_default()
        .to_string();
    assert!(
        is_published_edge_address(&domain),
        "case {case}: expected a published DomainName this emulator answers on (a host carrying \
         the port it answers on, with no scheme and no URI path), got {domain:?}"
    );
    awaited_deployment(router, case, &id).await;
    domain
}

/// Send one VIEWER request on `method`: no AWS credential, addressed at the value the
/// distribution published, which is what resolves the distribution.
///
/// The GET-only dial is [`crate::edge_signed_access::view`]'s; this one carries the METHOD, which
/// is what the failover rows differ in, and reports the same [`Viewed`] record.
async fn view_on(router: &MultiServiceRouter, method: &str, host: &str, path: &str) -> Viewed {
    let request = ::http::Request::builder()
        .method(method)
        .uri(path)
        .header("host", host)
        .body(::bytes::Bytes::new())
        .expect("the viewer request is well formed");
    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let x_cache = response
        .headers()
        .get("x-cache")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .to_string();
    Viewed {
        status,
        x_cache,
        body: String::from_utf8_lossy(&response.into_body()).to_string(),
    }
}

/// The viewer path of the object: the key under the distribution's root.
fn object_path() -> String {
    format!("/{OBJECT_KEY}")
}

// ---------------------------------------------------------------------------
// The rules
// ---------------------------------------------------------------------------

/// RULE: a group whose `FailoverCriteria` names the status the PRIMARY answered serves the viewer
/// the SECONDARY origin's object; a group whose criteria do not name it serves the primary's own
/// answer; and a behaviour that targets a single origin serves that origin's answer, there being
/// nothing to fall back to.
#[tokio::test]
async fn the_failover_criteria_decide_whether_the_secondary_origin_answers() {
    let emulator = Emulator::new();
    emulator.staged_origins().await;
    let origins = [
        bucket_origin(PRIMARY_ID, EMPTY_BUCKET),
        bucket_origin(SECONDARY_ID, SERVING_BUCKET),
    ];

    // The CONTROL: the primary bucket as a SINGLE origin, which reads the status this origin
    // answers for a key it does not hold — and says that a target naming one origin falls back
    // to nothing.
    let control = deployed(
        &emulator.router,
        "a single origin that does not hold the object",
        &origins,
        "",
        PRIMARY_ID,
    )
    .await;
    let primary_answer = view_on(&emulator.router, "GET", &control, &object_path()).await;
    assert!(
        ABSENT_KEY_STATUSES.contains(&primary_answer.status),
        "case \"a single origin that does not hold the object\": expected one of the statuses \
         Amazon S3 answers a read of a key it does not hold with ({ABSENT_KEY_STATUSES:?}), got \
         {} with {:?}",
        primary_answer.status,
        primary_answer.body
    );
    assert!(
        primary_answer.body.contains(ORIGIN_ERROR_ENVELOPE)
            && !primary_answer.body.contains(SECONDARY_BODY),
        "case \"a single origin that does not hold the object\": expected the primary origin's own \
         error document and none of the secondary's bytes, got {} with {:?}",
        primary_answer.status,
        primary_answer.body
    );

    // The group that FALLS BACK for what the primary answered.
    let falling_back = deployed(
        &emulator.router,
        "a group whose criteria name the status the primary answered",
        &origins,
        &origin_groups(&ABSENT_KEY_STATUSES, &FAILOVER_PAIR),
        GROUP_ID,
    )
    .await;
    let served = view_on(&emulator.router, "GET", &falling_back, &object_path()).await;
    assert_eq!(
        (served.status, served.body.as_str()),
        (200, SECONDARY_BODY),
        "case \"a group whose criteria name the status the primary answered\": expected the \
         secondary origin's object, got {} with {:?}",
        served.status,
        served.body
    );

    // The group whose criteria name only statuses the primary did not answer.
    let unmatched = deployed(
        &emulator.router,
        "a group whose criteria do not name the status the primary answered",
        &origins,
        &origin_groups(&GATEWAY_STATUSES, &FAILOVER_PAIR),
        GROUP_ID,
    )
    .await;
    let passed_through = view_on(&emulator.router, "GET", &unmatched, &object_path()).await;
    assert_eq!(
        passed_through.status, primary_answer.status,
        "case \"a group whose criteria do not name the status the primary answered\": expected \
         the primary's own {}, got {} with {:?}",
        primary_answer.status, passed_through.status, passed_through.body
    );
    assert!(
        !passed_through.body.contains(SECONDARY_BODY),
        "case \"a group whose criteria do not name the status the primary answered\": expected \
         none of the secondary origin's bytes, got {:?}",
        passed_through.body
    );

    // A group is TWO origins: `OriginGroupMembers$Items` is "items (origins) in an origin group"
    // of exactly two (`smithy_query(query="shape", shape="OriginGroupMembers")` reports `length`
    // min 2 max 2), so a member list carrying more is refused before anything is stored and no
    // viewer request is ever fetched from more origins than a group has.
    let overlong = [
        bucket_origin(PRIMARY_ID, EMPTY_BUCKET),
        unreachable_origin(SECONDARY_ID),
        bucket_origin("third", SERVING_BUCKET),
    ];
    let case = "a group whose member list carries more entries than a group has";
    let refused = call(
        &emulator.router,
        "POST",
        &format!("/{API_VERSION}/distribution"),
        Some(&config_xml(
            case,
            &overlong,
            &origin_groups(
                &ABSENT_KEY_STATUSES,
                &[PRIMARY_ID, SECONDARY_ID, "third"],
            ),
            GROUP_ID,
        )),
        None,
    )
    .await;
    assert_eq!(
        refused.status, 400,
        "case {case}: expected the create to be refused, got {} with {}",
        refused.status, refused.raw
    );
    assert!(
        refused.raw.contains("<Code>MalformedXML</Code>"),
        "case {case}: expected the refusal of a configuration the model's own member-list length \
         does not admit, got {}",
        refused.raw
    );
}

/// RULE: a group falls back to its secondary origin when CloudFront can get no response out of
/// the primary AT ALL — a condition no status code names — and it falls back for `GET`, `HEAD`
/// and `OPTIONS` requests, so a request on another method is answered by the origin it was sent
/// to.
#[tokio::test]
async fn an_unreachable_primary_falls_back_for_the_methods_failover_is_performed_for() {
    let emulator = Emulator::new();
    emulator.staged_origins().await;
    let origins = [
        unreachable_origin(PRIMARY_ID),
        bucket_origin(SECONDARY_ID, SERVING_BUCKET),
    ];

    // The CONTROL: the unreachable origin ALONE, which reads what CloudFront answers for an
    // origin it got no response out of.
    let control = deployed(
        &emulator.router,
        "a single origin nothing serves",
        &origins,
        "",
        PRIMARY_ID,
    )
    .await;
    let unreachable = view_on(&emulator.router, "GET", &control, &object_path()).await;
    assert!(
        unreachable.status >= 500 && !unreachable.body.contains(SECONDARY_BODY),
        "case \"a single origin nothing serves\": expected CloudFront's own report of an origin \
         it could not get a response from and none of the secondary's bytes, got {} with {:?}",
        unreachable.status,
        unreachable.body
    );

    // The group over it: the criteria name only statuses nothing answered here, so what makes the
    // secondary serve the viewer is that the primary produced no answer at all.
    let group = deployed(
        &emulator.router,
        "a group whose primary cannot be reached",
        &origins,
        &origin_groups(&GATEWAY_STATUSES, &FAILOVER_PAIR),
        GROUP_ID,
    )
    .await;
    let served = view_on(&emulator.router, "GET", &group, &object_path()).await;
    assert_eq!(
        (served.status, served.body.as_str()),
        (200, SECONDARY_BODY),
        "case \"a group whose primary cannot be reached\": expected the secondary origin's \
         object, got {} with {:?}",
        served.status,
        served.body
    );

    // Every method, over the SAME group: the three failover is performed for reach the secondary,
    // and every other is answered by the primary it was sent to — which here is the control's own
    // answer for an origin nothing serves.
    let head = view_on(&emulator.router, "HEAD", &group, &object_path()).await;
    assert_eq!(
        head.status, 200,
        "case \"a HEAD through a group whose primary cannot be reached\": expected the secondary \
         origin to answer the object, got {} with {:?}",
        head.status, head.body
    );
    // An `OPTIONS` is the third method failover is performed for. What the SECONDARY answers it
    // is that origin's own business — the object store decides what it serves a preflight — so
    // what this row says is that the request was answered THERE and not by the primary nothing
    // serves.
    let options = view_on(&emulator.router, "OPTIONS", &group, &object_path()).await;
    assert_ne!(
        options.status, unreachable.status,
        "case \"an OPTIONS through a group whose primary cannot be reached\": expected the \
         secondary origin to answer rather than the unreachable primary, got {} with {:?}",
        options.status, options.body
    );
    for method in ["POST", "PUT", "PATCH", "DELETE"] {
        let answer = view_on(&emulator.router, method, &group, &object_path()).await;
        assert_eq!(
            answer.status, unreachable.status,
            "case \"a {method} through a group whose primary cannot be reached\": failover is \
             performed for GET, HEAD and OPTIONS requests, so this one is answered by the primary \
             it was sent to — expected {}, got {} with {:?}",
            unreachable.status, answer.status, answer.body
        );
        assert!(
            !answer.body.contains(SECONDARY_BODY),
            "case \"a {method} through a group whose primary cannot be reached\": expected none \
             of the secondary origin's bytes, got {:?}",
            answer.body
        );
    }
}
