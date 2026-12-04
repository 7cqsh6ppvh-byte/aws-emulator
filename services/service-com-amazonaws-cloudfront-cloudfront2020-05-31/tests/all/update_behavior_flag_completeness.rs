// SPDX-License-Identifier: CC0-1.0

//! The BOOLEAN FLAGS a cache behaviour has to state in a configuration submitted to
//! `UpdateDistribution`, against the same flags in one submitted to `CreateDistribution`.
//!
//! The rule under test: a create submits the configuration a distribution is to be created
//! under and the service SUPPLIES the members it left out, while an update submits the
//! configuration the distribution is to hold WHOLE — "the distribution configuration
//! information for your distribution", read back member for member by
//! `GetDistributionConfig` — so a boolean flag the create defaults in and the submitted
//! document leaves out is a member the caller has left out rather than one the service fills
//! in again: the update is refused `InvalidArgument` (HTTP 400) naming that member, and the
//! stored configuration is left exactly as it was. It is the same completeness rule the
//! configuration's own `PriceClass` is held to, applied to every behaviour of it.
//!
//! The flags are the boolean members the service materialises on a behaviour,
//! `SmoothStreaming` and `Compress`, in the order the two behaviour shapes declare them
//! (`smithy_query(query="shape",shape="DefaultCacheBehavior,CacheBehavior")`).
//! `SmoothStreaming` carries "this field only supports standard distributions. You can't
//! specify this field for multi-tenant distributions", so it is a member of exactly the
//! behaviours of a standard distribution — a multi-tenant one is complete without it and is
//! refused for stating it.
//!
//! The rows span what the rule generalises over: WHICH flag is left out, WHICH behaviour
//! leaves it out (the default one, and the first, middle and last of three ordered ones), how
//! many behaviours the configuration carries, the tenancy that decides which flags are its
//! members at all, and — the other half of the asymmetry — the same incomplete behaviours
//! submitted to the CREATE, which takes them and reports the flags it supplied.
//!
//! The wire harness is [`crate::distribution_lifecycle`]'s, reused rather than copied.

use smithy_server_runtime::MultiServiceRouter;

use crate::distribution_lifecycle::{
    call, create_distribution, emulator, Answer, Node, API_VERSION,
};

/// The cache key every behaviour below states, so no behaviour carries the legacy group: the
/// managed cache policy `Managed-CachingDisabled`, named by the id CloudFront publishes for
/// it.
const MANAGED_CACHE_KEY: &str =
    "<CachePolicyId>4135ea2d-6df8-44a3-9df3-4b5a84be39ad</CachePolicyId>";

/// `GET /<version>/distribution/<id>/config` — the payload IS the `DistributionConfig`
/// document, so its bytes are what says whether a refused update changed the stored
/// configuration.
async fn get_distribution_config(router: &MultiServiceRouter, id: &str) -> Answer {
    call(
        router,
        "GET",
        &format!("/{API_VERSION}/distribution/{id}/config"),
        None,
        None,
    )
    .await
}

/// `PUT /<version>/distribution/<id>/config` with `body` EXACTLY as the row wrote it: this
/// suite states the completeness rule itself, so nothing completes the document on the way
/// out (`crate::distribution_lifecycle::complete_behavior_flags` is what the suites that
/// vary something else send their documents through).
async fn put_distribution_config(
    router: &MultiServiceRouter,
    id: &str,
    body: &str,
    etag: &str,
) -> Answer {
    call(
        router,
        "PUT",
        &format!("/{API_VERSION}/distribution/{id}/config"),
        Some(body),
        Some(etag),
    )
    .await
}

/// What ONE behaviour of a row states about the two flags: `Some(value)` states the flag at
/// that value, `None` leaves the member out.
type Flags = (Option<bool>, Option<bool>);

/// Both flags stated, off.
const BOTH_OFF: Flags = (Some(false), Some(false));

/// The flag elements one behaviour states, written in the order the behaviour shapes declare
/// the two members.
fn flag_elements(flags: Flags) -> String {
    let (smooth, compress) = flags;
    let mut out = String::new();
    if let Some(value) = smooth {
        out.push_str(&format!("<SmoothStreaming>{value}</SmoothStreaming>"));
    }
    if let Some(value) = compress {
        out.push_str(&format!("<Compress>{value}</Compress>"));
    }
    out
}

/// One `DistributionConfig` document: one origin, the default cache behaviour stating
/// `default`'s flags, one ordered behaviour per entry of `ordered`, and the tenancy members
/// `multi_tenant` decides.
fn config_xml(reference: &str, multi_tenant: bool, default: Flags, ordered: &[Flags]) -> String {
    let items: String = ordered
        .iter()
        .enumerate()
        .map(|(index, flags)| {
            format!(
                "<CacheBehavior><PathPattern>/path-{index}/*</PathPattern>\
                 <TargetOriginId>primary</TargetOriginId>\
                 <ViewerProtocolPolicy>allow-all</ViewerProtocolPolicy>{MANAGED_CACHE_KEY}{}\
                 </CacheBehavior>",
                flag_elements(*flags)
            )
        })
        .collect();
    let behaviors = if ordered.is_empty() {
        String::new()
    } else {
        format!(
            "<CacheBehaviors><Quantity>{}</Quantity><Items>{items}</Items></CacheBehaviors>",
            ordered.len()
        )
    };
    // A multi-tenant configuration carries neither `PriceClass` nor any other member only a
    // standard distribution has; a standard one states the price class, which a full-replace
    // update demands of it.
    let tenancy = if multi_tenant {
        "<ConnectionMode>tenant-only</ConnectionMode>".to_string()
    } else {
        "<PriceClass>PriceClass_All</PriceClass>".to_string()
    };
    format!(
        "<DistributionConfig xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         <CallerReference>{reference}</CallerReference>\
         <Origins><Quantity>1</Quantity><Items>\
         <Origin><Id>primary</Id><DomainName>origin.example.com</DomainName>\
         <CustomOriginConfig><HTTPPort>80</HTTPPort><HTTPSPort>443</HTTPSPort>\
         <OriginProtocolPolicy>https-only</OriginProtocolPolicy>\
         </CustomOriginConfig></Origin></Items></Origins>\
         <DefaultCacheBehavior><TargetOriginId>primary</TargetOriginId>\
         <ViewerProtocolPolicy>allow-all</ViewerProtocolPolicy>{MANAGED_CACHE_KEY}{}\
         </DefaultCacheBehavior>{behaviors}\
         <Comment>for {reference}</Comment>\
         <Enabled>true</Enabled>{tenancy}</DistributionConfig>",
        flag_elements(default)
    )
}

/// One row: the behaviours an UPDATE submits, and the member the service has to name — or
/// `None` for a submission every behaviour of which is complete.
struct Row {
    case: &'static str,
    /// Whether the row's distribution is a multi-tenant one, which decides which flags are
    /// members of its behaviours at all.
    multi_tenant: bool,
    /// What the update's DEFAULT cache behaviour states.
    default: Flags,
    /// What each ordered behaviour of the update states.
    ordered: Vec<Flags>,
    /// The member the refusal names, or `None` when the update is admitted.
    missing: Option<&'static str>,
}

/// The rows: one per (flag, behaviour) the rule covers, plus the admitted submissions.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "three ordered behaviours, every behaviour complete",
            multi_tenant: false,
            default: (Some(true), Some(true)),
            ordered: vec![BOTH_OFF, (Some(true), Some(false)), BOTH_OFF],
            missing: None,
        },
        Row {
            case: "the default behaviour states no SmoothStreaming",
            multi_tenant: false,
            default: (None, Some(false)),
            ordered: vec![BOTH_OFF, BOTH_OFF, BOTH_OFF],
            missing: Some("SmoothStreaming"),
        },
        Row {
            case: "the default behaviour states no Compress",
            multi_tenant: false,
            default: (Some(false), None),
            ordered: vec![BOTH_OFF, BOTH_OFF, BOTH_OFF],
            missing: Some("Compress"),
        },
        Row {
            case: "the default behaviour states neither flag",
            multi_tenant: false,
            default: (None, None),
            ordered: vec![],
            missing: Some("SmoothStreaming"),
        },
        Row {
            case: "the first of three ordered behaviours states no SmoothStreaming",
            multi_tenant: false,
            default: BOTH_OFF,
            ordered: vec![(None, Some(false)), BOTH_OFF, BOTH_OFF],
            missing: Some("SmoothStreaming"),
        },
        Row {
            case: "the middle of three ordered behaviours states no Compress",
            multi_tenant: false,
            default: BOTH_OFF,
            ordered: vec![BOTH_OFF, (Some(false), None), BOTH_OFF],
            missing: Some("Compress"),
        },
        Row {
            case: "the last of three ordered behaviours states neither flag",
            multi_tenant: false,
            default: BOTH_OFF,
            ordered: vec![BOTH_OFF, BOTH_OFF, (None, None)],
            missing: Some("SmoothStreaming"),
        },
        Row {
            case: "one ordered behaviour, complete",
            multi_tenant: false,
            default: BOTH_OFF,
            ordered: vec![BOTH_OFF],
            missing: None,
        },
        Row {
            case: "tenant-only, every behaviour states the one flag it has",
            multi_tenant: true,
            default: (None, Some(true)),
            ordered: vec![(None, Some(false))],
            missing: None,
        },
        Row {
            case: "tenant-only, the default behaviour states no Compress",
            multi_tenant: true,
            default: (None, None),
            ordered: vec![(None, Some(false))],
            missing: Some("Compress"),
        },
        Row {
            case: "tenant-only, the ordered behaviour states no Compress",
            multi_tenant: true,
            default: (None, Some(false)),
            ordered: vec![(None, None)],
            missing: Some("Compress"),
        },
    ]
}

/// Every cache behaviour `config` reports: the default one, then each ordered one.
fn behaviors_of(config: &Node) -> Vec<&Node> {
    let mut behaviors: Vec<&Node> = Vec::new();
    behaviors.extend(config.at("DefaultCacheBehavior"));
    if let Some(items) = config.at("CacheBehaviors/Items") {
        behaviors.extend(items.children_named("CacheBehavior"));
    }
    behaviors
}

/// What one behaviour of an answered configuration reports for the two flags.
fn reported_flags(behavior: &Node) -> Flags {
    let read = |member: &str| {
        behavior
            .text_at(member)
            .map(|value| value == "true")
    };
    (read("SmoothStreaming"), read("Compress"))
}

/// RULE: a create takes a behaviour that states neither flag and supplies each flag that
/// behaviour has, while a full-replace update refuses the very same behaviour naming the first
/// flag it does not state and leaves the stored configuration untouched.
#[tokio::test]
async fn an_update_demands_every_behaviour_flag_the_create_supplies() {
    let router = emulator();

    for (index, row) in rows().into_iter().enumerate() {
        let case = row.case;
        let reference = format!("ref-behavior-flags-{index}");
        // THE CREATE HALF: the same behaviours, stating NONE of the flags, are taken — and
        // the service reports the flags it supplied for them.
        let incomplete: Vec<Flags> = row.ordered.iter().map(|_| (None, None)).collect();
        let created = create_distribution(
            &router,
            &config_xml(&reference, row.multi_tenant, (None, None), &incomplete),
        )
        .await;
        assert_eq!(
            created.status, 201,
            "case {case}: the create must take a behaviour that states neither flag, got {} \
             with {}",
            created.status, created.raw
        );
        let id = created
            .root()
            .find_text("Id")
            .unwrap_or_default()
            .to_string();

        let before = get_distribution_config(&router, &id).await;
        assert_eq!(
            before.status, 200,
            "case {case}: expected the config read to answer HTTP 200, got {} with {}",
            before.status, before.raw
        );
        let stored = before.raw.clone();
        let etag = before.header("etag").to_string();
        for behavior in behaviors_of(before.root()) {
            let expected: Flags = if row.multi_tenant {
                (None, Some(false))
            } else {
                (Some(false), Some(false))
            };
            let reported = reported_flags(behavior);
            assert_eq!(
                reported, expected,
                "case {case}: the create must supply the flags of the behaviours it stored, \
                 expected {expected:?}, got {reported:?} in {stored}"
            );
        }

        // THE UPDATE HALF: the configuration the row submits, under the version the read
        // reported.
        let submitted = config_xml(&reference, row.multi_tenant, row.default, &row.ordered);
        let answered = put_distribution_config(&router, &id, &submitted, &etag).await;
        let after = get_distribution_config(&router, &id).await;
        match row.missing {
            Some(member) => {
                assert_eq!(
                    answered.status, 400,
                    "case {case}: expected HTTP 400 refusing the incomplete behaviour, got {} \
                     with {}",
                    answered.status, answered.raw
                );
                assert_eq!(
                    answered.error_code(),
                    "InvalidArgument",
                    "case {case}: expected the error code InvalidArgument, got {:?} with {}",
                    answered.error_code(),
                    answered.raw
                );
                let expected = format!("The parameter {member} flag is missing.");
                assert_eq!(
                    answered.root().find_text("Message"),
                    Some(expected.as_str()),
                    "case {case}: expected the message {expected:?}, got {:?}",
                    answered.root().find_text("Message")
                );
                assert_eq!(
                    after.raw, stored,
                    "case {case}: a refused update must leave the stored configuration exactly \
                     as it was, got {}",
                    after.raw
                );
            }
            None => {
                assert_eq!(
                    answered.status, 200,
                    "case {case}: expected HTTP 200 for a complete configuration, got {} with {}",
                    answered.status, answered.raw
                );
                // The values the SUBMISSION stated are the ones the distribution now runs
                // under, behaviour for behaviour and in the submitted order.
                let expected: Vec<Flags> = std::iter::once(row.default)
                    .chain(row.ordered.iter().copied())
                    .map(|(smooth, compress)| {
                        (smooth, Some(compress.unwrap_or_default()))
                    })
                    .collect();
                let reported: Vec<Flags> = behaviors_of(after.root())
                    .into_iter()
                    .map(reported_flags)
                    .collect();
                assert_eq!(
                    reported, expected,
                    "case {case}: expected the stored behaviours to report {expected:?}, got \
                     {reported:?} in {}",
                    after.raw
                );
            }
        }
    }
}
