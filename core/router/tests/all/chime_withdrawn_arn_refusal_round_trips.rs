// SPDX-License-Identifier: CC0-1.0

//! The refusal a tagging call earns for an ARN whose OWNER deleted the resource, compared
//! between that owner and every other member that can serve the call.
//!
//! The Amazon Chime family binds the three generic tagging routes (`GET /tags?arn=…`,
//! `POST /tags?operation=tag-resource`, `POST /tags?operation=untag-resource`) in five of its
//! six models, and nothing in such a request's `Parts` names a service: the resource ARN
//! travels in the request BODY for the two writes. So a request naming a family endpoint host
//! is served by THAT member whichever member's resource the ARN names, and one naming no
//! family host is served by the family's declared tagging owner. A member serving the call
//! cannot read the owning member's store, so what tells it the resource is gone is the record
//! that owner's delete published in the family's shared ARN-keyed directory.
//!
//! RULE under test: that published record carries the refusal the OWNER itself serves for the
//! withdrawn ARN whole — status, error shape, `Code` and sentence — and a member serving the
//! call renders it rather than re-deriving any part of it, so one ARN earns ONE refusal
//! whichever member a client's tagging call reached. The `Code` is the member a client branches
//! on, and one error class covers several of them (a member that reports an absent resource
//! through the family's `BadRequestException` identifies that absence by its own code), so a
//! code derived from the class by the serving member is a code the owner never serves.
//!
//! The table spans what the rule generalises over: which member OWNS the deleted resource
//! (Chime SDK Identity, Chime SDK Meetings), which resource type its ARN names, whether the
//! delete was addressed to the resource or cascaded to it from its parent, which of the three
//! tagging routes is called, and which member serves it — each of the five that bind the routes
//! plus a request that names no family host at all. Every row's refusal is compared to the
//! OWNER's own answer for the same ARN, and the owner's answer is itself pinned against that
//! owner's rule, so a row cannot pass by two members agreeing on a wrong refusal.

use std::sync::Arc;

use bytes::Bytes;
use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

type Identity = service_com_amazonaws_chimesdkidentity_chimeidentityservice::EmulatedService<
    engine::InMemoryEngine,
>;
type Messaging = service_com_amazonaws_chimesdkmessaging_chimemessagingservice::EmulatedService<
    engine::InMemoryEngine,
>;
type Meetings = service_com_amazonaws_chimesdkmeetings_chimemeetingssdkservice::EmulatedService<
    engine::InMemoryEngine,
>;
type MediaPipelines =
    service_com_amazonaws_chimesdkmediapipelines_chimesdkmediapipelinesservice::EmulatedService<
        engine::InMemoryEngine,
    >;
type Voice = service_com_amazonaws_chimesdkvoice_chimesdktelephonyservice::EmulatedService<
    engine::InMemoryEngine,
>;

/// A SigV4 `Authorization` header whose credential scope names the signing name every Chime
/// service shares, which is what routes a request to the family.
const AUTHORIZATION: &str = "AWS4-HMAC-SHA256 \
     Credential=AKIDTESTCHIME/20260101/us-east-1/chime/aws4_request, \
     SignedHeaders=host;x-amz-date, Signature=0000";

/// The Chime SDK Identity endpoint host, which owns the app-instance resources below.
const IDENTITY_HOST: &str = "identity-chime.us-east-1.amazonaws.com";

/// The Chime SDK Meetings endpoint host, which owns the meeting below.
const MEETINGS_HOST: &str = "meetings-chime.us-east-1.amazonaws.com";

/// Every address a tagging call can be made at: the five endpoints that bind the routes, and
/// the emulator's own address, which names no family endpoint and so reaches the family's
/// declared tagging owner.
const SERVING_HOSTS: [&str; 6] = [
    IDENTITY_HOST,
    "messaging-chime.us-east-1.amazonaws.com",
    MEETINGS_HOST,
    "voice-chime.us-east-1.amazonaws.com",
    "media-pipelines-chime.us-east-1.amazonaws.com",
    "localhost:9297",
];

/// The five members that bind the family's shared tagging routes, mounted on ONE engine
/// exactly as `build_router` mounts them, so the directory they share is one directory.
fn router() -> MultiServiceRouter {
    let engine: Arc<engine::InMemoryEngine> = Arc::new(engine::InMemoryEngine::new());
    let mut router = MultiServiceRouter::new();
    router.set_request_authentication(false);
    router.register_service(Identity::new(Arc::clone(&engine)));
    router.register_service(Messaging::new(Arc::clone(&engine)));
    router.register_service(Meetings::new(Arc::clone(&engine)));
    router.register_service(MediaPipelines::new(Arc::clone(&engine)));
    router.register_service(Voice::new(engine));
    router
}

/// One answer: the HTTP status, the restJson1 error type a client resolves the shape from, and
/// the `Code` and `Message` members of the body.
#[derive(Debug, PartialEq, Eq)]
struct Refusal {
    status: u16,
    error_type: String,
    code: Option<String>,
    message: Option<String>,
}

/// One answer, whole: the refusal fields plus the parsed body a failed assertion reports.
struct Reply {
    refusal: Refusal,
    body: Value,
}

async fn call(
    router: &MultiServiceRouter,
    method: &str,
    host: &str,
    path: &str,
    body: Option<&Value>,
) -> Reply {
    let payload = body.map_or_else(Vec::new, |value| {
        serde_json::to_vec(value).expect("a request body serializes")
    });
    let request = http::Request::builder()
        .method(method)
        .uri(format!("https://{host}{path}"))
        .header("host", host)
        .header("authorization", AUTHORIZATION)
        .header("content-type", "application/json")
        .body(Bytes::from(payload))
        .expect("the test request is well formed");

    let response = router.dispatch(request).await;
    let status = response.status().as_u16();
    let header_type = response
        .headers()
        .get("x-amzn-errortype")
        .and_then(|value| value.to_str().ok())
        .map(str::to_string);
    let bytes = response.into_body();
    let body = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    let error_type = header_type
        .or_else(|| {
            body.get("__type")
                .and_then(Value::as_str)
                .map(|wire| wire.rsplit('#').next().unwrap_or(wire).to_string())
        })
        .unwrap_or_default();
    Reply {
        refusal: Refusal {
            status,
            error_type,
            code: body
                .get("Code")
                .and_then(Value::as_str)
                .map(str::to_string),
            message: body
                .get("Message")
                .and_then(Value::as_str)
                .map(str::to_string),
        },
        body,
    }
}

/// The three tagging routes, as `(name, method, path, body)` for `resource_arn`.
///
/// The list route carries the ARN in a query parameter, percent-encoded with this test crate's
/// one encoder ([`crate::query_wire::form_encode`]) rather than a copy of it.
fn tagging_routes(resource_arn: &str) -> Vec<(&'static str, &'static str, String, Option<Value>)> {
    vec![
        (
            "ListTagsForResource",
            "GET",
            format!("/tags?arn={}", crate::query_wire::form_encode(resource_arn)),
            None,
        ),
        (
            "TagResource",
            "POST",
            "/tags?operation=tag-resource".to_string(),
            Some(json!({
                "ResourceARN": resource_arn,
                "Tags": [{ "Key": "env", "Value": "dev" }],
            })),
        ),
        (
            "UntagResource",
            "POST",
            "/tags?operation=untag-resource".to_string(),
            Some(json!({ "ResourceARN": resource_arn, "TagKeys": ["env"] })),
        ),
    ]
}

/// Which resource the row deletes, and so which member owns the ARN it withdraws.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Subject {
    /// `DeleteAppInstance` on the app instance itself.
    AppInstance,
    /// `DeleteAppInstanceUser`, its `AppInstance` left live.
    AppInstanceUser,
    /// `DeleteAppInstanceBot`, its `AppInstance` left live.
    AppInstanceBot,
    /// `DeleteAppInstance`, whose cascade takes the user with it.
    CascadedUser,
    /// `DeleteMeeting` on a meeting of Chime SDK Meetings.
    Meeting,
}

impl Subject {
    /// The endpoint of the member that OWNS the resource, which is where the row's create and
    /// delete are addressed.
    fn owner_host(self) -> &'static str {
        match self {
            Self::Meeting => MEETINGS_HOST,
            _ => IDENTITY_HOST,
        }
    }
}

/// One row of the table.
struct Case {
    case: &'static str,
    /// A per-row suffix, so each row's resources and idempotency tokens are its own.
    id: &'static str,
    subject: Subject,
    /// The status the OWNER's refusal carries, from that owner's own rule.
    status: u16,
    /// The restJson1 error type that refusal resolves to.
    error_type: &'static str,
    /// The `Code` member the OWNER serves for the withdrawn ARN — the value a client branches
    /// on, which every serving member has to answer and none may re-derive.
    code: &'static str,
}

/// Create the row's resource through its owner, tag it, and answer its ARN.
async fn created(router: &MultiServiceRouter, case: &str, subject: Subject, id: &str) -> String {
    let arn = match subject {
        Subject::Meeting => {
            let created = call(
                router,
                "POST",
                MEETINGS_HOST,
                "/meetings",
                Some(&json!({
                    "ClientRequestToken": format!("tok-{id}"),
                    "MediaRegion": "us-east-1",
                    "ExternalMeetingId": format!("ext-{id}"),
                })),
            )
            .await;
            assert_eq!(
                created.refusal.status, 200,
                "case {case:?}: expected CreateMeeting to answer 200, got {} {:?}",
                created.refusal.status, created.body
            );
            member(case, &created.body["Meeting"], "MeetingArn")
        }
        _ => {
            let instance = call(
                router,
                "POST",
                IDENTITY_HOST,
                "/app-instances",
                Some(&json!({ "Name": format!("ai-{id}"), "ClientRequestToken": format!("tok-{id}") })),
            )
            .await;
            assert_eq!(
                instance.refusal.status, 201,
                "case {case:?}: expected CreateAppInstance to answer 201, got {} {:?}",
                instance.refusal.status, instance.body
            );
            let instance_arn = member(case, &instance.body, "AppInstanceArn");
            match subject {
                Subject::AppInstance => instance_arn,
                Subject::AppInstanceBot => {
                    let bot = call(
                        router,
                        "POST",
                        IDENTITY_HOST,
                        "/app-instance-bots",
                        Some(&json!({
                            "AppInstanceArn": instance_arn,
                            "Name": format!("b-{id}"),
                            "ClientRequestToken": format!("tb-{id}"),
                            "Configuration": {
                                "Lex": {
                                    "LexBotAliasArn":
                                        "arn:aws:lex:us-west-2:123456789012:bot-alias/BOTIDAAAAA/ALIASAAAAA",
                                    "LocaleId": "en_US",
                                    "InvokedBy": {
                                        "StandardMessages": "ALL",
                                        "TargetedMessages": "ALL",
                                    },
                                }
                            },
                        })),
                    )
                    .await;
                    assert_eq!(
                        bot.refusal.status, 201,
                        "case {case:?}: expected CreateAppInstanceBot to answer 201, got {} {:?}",
                        bot.refusal.status, bot.body
                    );
                    member(case, &bot.body, "AppInstanceBotArn")
                }
                _ => {
                    let user = call(
                        router,
                        "POST",
                        IDENTITY_HOST,
                        "/app-instance-users",
                        Some(&json!({
                            "AppInstanceArn": instance_arn,
                            "AppInstanceUserId": format!("u-{id}"),
                            "Name": format!("u-{id}"),
                            "ClientRequestToken": format!("tu-{id}"),
                        })),
                    )
                    .await;
                    assert_eq!(
                        user.refusal.status, 201,
                        "case {case:?}: expected CreateAppInstanceUser to answer 201, got {} {:?}",
                        user.refusal.status, user.body
                    );
                    member(case, &user.body, "AppInstanceUserArn")
                }
            }
        }
    };
    // The resource carries a tag when it is deleted, so the delete has tags to drop as well as
    // an ARN to withdraw.
    let tagged = call(
        router,
        "POST",
        subject.owner_host(),
        "/tags?operation=tag-resource",
        Some(&json!({
            "ResourceARN": arn,
            "Tags": [{ "Key": "owner", "Value": "crew" }],
        })),
    )
    .await;
    assert!(
        tagged.refusal.status < 300,
        "case {case:?}: expected TagResource on the live resource to be served, got {} {:?}",
        tagged.refusal.status,
        tagged.body
    );
    arn
}

/// One required member of a create's answer, as a `String`.
fn member(case: &str, body: &Value, name: &str) -> String {
    body[name]
        .as_str()
        .unwrap_or_else(|| panic!("case {case:?}: no {name} in {body:?}"))
        .to_string()
}

/// Delete the row's resource through its owner, asserting the modelled 204.
async fn deleted(router: &MultiServiceRouter, case: &str, subject: Subject, arn: &str) {
    let (host, path) = match subject {
        Subject::Meeting => (
            MEETINGS_HOST,
            format!(
                "/meetings/{}",
                arn.rsplit('/')
                    .next()
                    .expect("a meeting ARN ends in its meeting id")
            ),
        ),
        Subject::AppInstance => (
            IDENTITY_HOST,
            format!("/app-instances/{}", crate::query_wire::form_encode(arn)),
        ),
        Subject::AppInstanceBot => (
            IDENTITY_HOST,
            format!("/app-instance-bots/{}", crate::query_wire::form_encode(arn)),
        ),
        Subject::AppInstanceUser => (
            IDENTITY_HOST,
            format!(
                "/app-instance-users/{}",
                crate::query_wire::form_encode(arn)
            ),
        ),
        // The user is withdrawn by the cascade of its instance's delete, so the delete is
        // addressed to the INSTANCE the user's ARN hangs under.
        Subject::CascadedUser => {
            let instance = arn
                .split_once("/user/")
                .map(|(parent, _)| parent.to_string())
                .unwrap_or_else(|| panic!("case {case:?}: {arn} is no app instance user ARN"));
            (
                IDENTITY_HOST,
                format!(
                    "/app-instances/{}",
                    crate::query_wire::form_encode(&instance)
                ),
            )
        }
    };
    let reply = call(router, "DELETE", host, &path, None).await;
    assert_eq!(
        reply.refusal.status, 204,
        "case {case:?}: expected the delete of {arn} to answer 204, got {} {:?}",
        reply.refusal.status, reply.body
    );
}

#[tokio::test]
async fn a_withdrawn_arn_earns_the_owners_whole_refusal_from_every_member_that_serves_it() {
    let rows = [
        Case {
            case: "an app instance Chime SDK Identity deleted",
            id: "w1",
            subject: Subject::AppInstance,
            status: 403,
            error_type: "ForbiddenException",
            code: "Forbidden",
        },
        Case {
            case: "an app instance user deleted on its own, under a live instance",
            id: "w2",
            subject: Subject::AppInstanceUser,
            status: 400,
            error_type: "BadRequestException",
            code: "NotFound",
        },
        Case {
            case: "an app instance bot deleted on its own, under a live instance",
            id: "w3",
            subject: Subject::AppInstanceBot,
            status: 400,
            error_type: "BadRequestException",
            code: "NotFound",
        },
        Case {
            case: "an app instance user its instance's delete cascaded away",
            id: "w4",
            subject: Subject::CascadedUser,
            status: 403,
            error_type: "ForbiddenException",
            code: "Forbidden",
        },
        Case {
            case: "a meeting Chime SDK Meetings deleted",
            id: "w5",
            subject: Subject::Meeting,
            status: 400,
            error_type: "BadRequestException",
            code: "BadRequest",
        },
    ];

    for Case {
        case,
        id,
        subject,
        status,
        error_type,
        code,
    } in rows
    {
        let router = router();
        let arn = created(&router, case, subject, id).await;

        // While the resource is LIVE every member serves every one of the three routes for its
        // ARN, so what the refusals below are about is the delete and not the route.
        for host in SERVING_HOSTS {
            for (operation, method, route, body) in tagging_routes(&arn) {
                let reply = call(&router, method, host, &route, body.as_ref()).await;
                assert!(
                    reply.refusal.status < 300,
                    "case {case:?} ({operation} at {host}, resource live): expected it served, \
                     got {} {:?}",
                    reply.refusal.status,
                    reply.body
                );
            }
        }

        deleted(&router, case, subject, &arn).await;

        for (operation, method, route, body) in tagging_routes(&arn) {
            // What the OWNER answers for the withdrawn ARN out of its own store, pinned against
            // that owner's rule first so the comparison below cannot be satisfied by two
            // members agreeing on a refusal neither should serve.
            let owner = call(&router, method, subject.owner_host(), &route, body.as_ref()).await;
            let owner_message = owner.refusal.message.clone().unwrap_or_default();
            assert_eq!(
                (
                    owner.refusal.status,
                    owner.refusal.error_type.as_str(),
                    owner.refusal.code.as_deref(),
                ),
                (status, error_type, Some(code)),
                "case {case:?} ({operation} at the owner {}): expected the owner's own \
                 refusal, got {} {:?}",
                subject.owner_host(),
                owner.refusal.status,
                owner.body
            );
            assert!(
                !owner_message.is_empty(),
                "case {case:?} ({operation} at the owner): expected a worded refusal, got \
                 {owner_message:?}"
            );

            for host in SERVING_HOSTS {
                let served = call(&router, method, host, &route, body.as_ref()).await;
                assert_eq!(
                    served.refusal,
                    owner.refusal,
                    "case {case:?} ({operation} at {host}, resource deleted): expected the \
                     owner's whole refusal from whichever member serves the call, got {} {:?}",
                    served.refusal.status,
                    served.body
                );
            }
        }
    }
}
