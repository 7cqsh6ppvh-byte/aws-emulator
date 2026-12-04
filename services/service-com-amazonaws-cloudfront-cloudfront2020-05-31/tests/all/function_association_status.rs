// SPDX-License-Identifier: CC0-1.0

//! The `Status` every read of a CloudFront function's PUBLISHED stage reports, end to end
//! over HTTP.
//!
//! Every assertion goes through the router, so each case exercises routing, restXml
//! (de)serialization, the handler, the persisted state and serialization — the same path a
//! client takes.
//!
//! The rule under test: the status a read reports for a function's `LIVE` stage is DERIVED,
//! at the instant of the read, from the attachments the stored distributions carry — a
//! function at least one stored cache behaviour attaches by `FunctionARN` reports `DEPLOYED`,
//! and one nothing attaches reports `UNASSOCIATED`. An attachment is made and removed by
//! writes to the DISTRIBUTION, which touch no function record, so the status follows an
//! attachment made AFTER the publish and dropped after that, with no republish in between;
//! and every reader of the stage answers the same value, because they all go through the one
//! projection. The `DEVELOPMENT` stage is attached to nothing — "your functions must be
//! published to the `LIVE` stage to associate them with a cache behavior" — so it keeps
//! reporting `UNPUBLISHED` throughout.
//!
//! The rows differ along everything the rule generalises over: WHERE the attaching behaviour
//! sits (the default cache behaviour, or an ordered one that another behaviour attaching
//! nothing stands in front of), HOW MANY distributions attach the one function (one, and two
//! that are then detached one at a time), and whether the function is republished after the
//! attachment was made (so a stored status written by a publish cannot be what a read
//! answers from). The control row is a function nothing ever attaches.
//!
//! The wire harness, the function request builder and the publish and test callers are the
//! sibling suites': [`crate::distribution_lifecycle`], [`crate::function_lifecycle`],
//! [`crate::function_publish`] and [`crate::function_test_run`].

use smithy_server_runtime::MultiServiceRouter;

use crate::distribution_lifecycle::{
    call, create_distribution, emulator, get_distribution, update_distribution, Answer,
    API_VERSION, LEGACY_CACHE_KEY,
};
use crate::function_lifecycle::{
    create_function, describe_function, member, Create, VIEWER_REQUEST_CODE,
};
use crate::function_publish::publish_function;
use crate::function_test_run::{test_function, VIEWER_REQUEST_EVENT};

/// The two values the modelled `FunctionStage` enum admits (`smithy_query(query="shape",
/// shape="FunctionStage")`), spelled out here so a wrong constant in the crate cannot make
/// these assertions pass.
const STAGE_DEVELOPMENT: &str = "DEVELOPMENT";
const STAGE_LIVE: &str = "LIVE";

/// The status a stage nothing has published reports.
const STATUS_UNPUBLISHED: &str = "UNPUBLISHED";

/// The status a published stage reports while no stored distribution attaches the function,
/// and the one it reports while at least one does.
const STATUS_UNASSOCIATED: &str = "UNASSOCIATED";
const STATUS_DEPLOYED: &str = "DEPLOYED";

/// `PriceClass` is a member of every standard distribution's configuration, and an update
/// that leaves one the resource carries out is refused, so every configuration this suite
/// submits states it. One of the values the modelled `PriceClass` enum admits.
const PRICE_CLASS: &str = "PriceClass_All";

// ---------------------------------------------------------------------------
// The distributions that attach the function
// ---------------------------------------------------------------------------

/// Where a distribution carries the `FunctionAssociations` wrapper that attaches the function
/// under test: on its DEFAULT cache behaviour, or on one of its ordered ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Attachment {
    Default,
    Ordered,
}

/// The `FunctionAssociations` wrapper attaching `arn` to a cache behaviour. `EventType`
/// `viewer-request` is one of the values the modelled `EventType` enum admits
/// (`smithy_query(query="shape", shape="EventType")`).
fn associations_xml(arn: &str) -> String {
    format!(
        "<FunctionAssociations><Quantity>1</Quantity><Items><FunctionAssociation>\
         <FunctionARN>{arn}</FunctionARN><EventType>viewer-request</EventType>\
         </FunctionAssociation></Items></FunctionAssociations>"
    )
}

/// The `DistributionConfig` document for a distribution that attaches `arn` at `attachment`,
/// or attaches nothing at all when `attachment` is `None`.
///
/// Both documents carry the SAME behaviours, so attaching and detaching is the one member
/// that differs between the configuration a distribution is created with and the one an
/// update replaces it with.
fn distribution_config(reference: &str, attachment: Option<Attachment>, arn: &str) -> String {
    let default_attachment = match attachment {
        Some(Attachment::Default) => associations_xml(arn),
        _ => String::new(),
    };
    // A behaviour that attaches nothing comes FIRST, so the walk over the ordered behaviours
    // has to reach past it to find the attachment.
    let ordered_attachment = match attachment {
        Some(Attachment::Ordered) => associations_xml(arn),
        _ => String::new(),
    };
    format!(
        "<DistributionConfig xmlns=\"http://cloudfront.amazonaws.com/doc/{API_VERSION}/\">\
         <CallerReference>{reference}</CallerReference>\
         <Origins><Quantity>1</Quantity><Items>\
         <Origin><Id>primary</Id><DomainName>origin.example.com</DomainName></Origin>\
         </Items></Origins>\
         <DefaultCacheBehavior><TargetOriginId>primary</TargetOriginId>\
         <ViewerProtocolPolicy>allow-all</ViewerProtocolPolicy>{default_attachment}\
         {LEGACY_CACHE_KEY}\
         </DefaultCacheBehavior>\
         <CacheBehaviors><Quantity>2</Quantity><Items>\
         <CacheBehavior><PathPattern>/static/*</PathPattern>\
         <TargetOriginId>primary</TargetOriginId>\
         <ViewerProtocolPolicy>allow-all</ViewerProtocolPolicy>\
         {LEGACY_CACHE_KEY}</CacheBehavior>\
         <CacheBehavior><PathPattern>/api/*</PathPattern>\
         <TargetOriginId>primary</TargetOriginId>\
         <ViewerProtocolPolicy>allow-all</ViewerProtocolPolicy>{ordered_attachment}\
         {LEGACY_CACHE_KEY}\
         </CacheBehavior>\
         </Items></CacheBehaviors>\
         <PriceClass>{PRICE_CLASS}</PriceClass>\
         <Comment>{reference}</Comment>\
         <Enabled>true</Enabled>\
         </DistributionConfig>"
    )
}

/// Create a distribution carrying the configuration `config` describes and answer its `Id`.
async fn distribution(router: &MultiServiceRouter, case: &str, config: &str) -> String {
    let answer = create_distribution(router, config).await;
    assert_eq!(
        answer.status, 201,
        "case {case}: expected HTTP 201 creating the distribution, got {} with {}",
        answer.status, answer.raw
    );
    answer
        .root()
        .text_at("Id")
        .unwrap_or_else(|| panic!("case {case}: the create carries no Id: {}", answer.raw))
        .to_string()
}

/// Replace the configuration of the distribution `id` with `config`, under the version token
/// the distribution stands at now.
async fn reconfigure(router: &MultiServiceRouter, case: &str, id: &str, config: &str) {
    let read = get_distribution(router, id).await;
    assert_eq!(
        read.status, 200,
        "case {case}: expected HTTP 200 reading the distribution, got {} with {}",
        read.status, read.raw
    );
    let version = read.header("etag").to_string();
    let answer = update_distribution(router, id, config, Some(&version)).await;
    assert_eq!(
        answer.status, 200,
        "case {case}: expected HTTP 200 updating the distribution, got {} with {}",
        answer.status, answer.raw
    );
}

// ---------------------------------------------------------------------------
// Reading the status, through every reader of a published stage
// ---------------------------------------------------------------------------

/// `GET /2020-05-31/function` plus the query the caller filters with.
async fn list_functions(router: &MultiServiceRouter, query: &str) -> Answer {
    call(
        router,
        "GET",
        &format!("/{API_VERSION}/function{query}"),
        None,
        None,
    )
    .await
}

/// The status the listing of the `LIVE` stage reports for the function `name`.
async fn listed_status(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let answer = list_functions(router, &format!("?Stage={STAGE_LIVE}")).await;
    assert_eq!(
        answer.status, 200,
        "case {case}: expected HTTP 200 from the listing, got {} with {}",
        answer.status, answer.raw
    );
    let listed = answer
        .root()
        .at("Items")
        .map(|items| items.children_named("FunctionSummary"))
        .unwrap_or_default()
        .into_iter()
        .find(|summary| summary.text_at("Name").unwrap_or_default() == name)
        .map(|summary| summary.text_at("Status").unwrap_or_default().to_string());
    listed.unwrap_or_else(|| {
        panic!("case {case}: the LIVE listing does not carry {name}: {}", answer.raw)
    })
}

/// The status the describe of the `LIVE` stage reports for the function `name`.
async fn described_status(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let answer = describe_function(router, name, Some(STAGE_LIVE)).await;
    assert_eq!(
        answer.status, 200,
        "case {case}: expected HTTP 200 describing the LIVE stage, got {} with {}",
        answer.status, answer.raw
    );
    member(answer.root(), "Status", case, &answer.raw)
}

/// The status a TEST of the `LIVE` stage reports in the summary of the stage it ran.
async fn tested_status(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    version: &str,
) -> String {
    let answer = test_function(
        router,
        name,
        Some(STAGE_LIVE),
        VIEWER_REQUEST_EVENT.as_bytes(),
        version,
    )
    .await;
    assert_eq!(
        answer.status, 200,
        "case {case}: expected HTTP 200 testing the LIVE stage, got {} with {}",
        answer.status, answer.raw
    );
    answer
        .root()
        .descendant("FunctionSummary")
        .and_then(|summary| summary.text_at("Status"))
        .unwrap_or_else(|| {
            panic!(
                "case {case}: the test result carries no FunctionSummary/Status: {}",
                answer.raw
            )
        })
        .to_string()
}

/// Assert every reader of the `LIVE` stage of `name` reports `expected`, and that the
/// `DEVELOPMENT` stage beside it still reports the status of a stage nothing published.
///
/// `version` is the token both stages of the function stand at, which the test the reads go
/// through is checked against.
async fn assert_live_status(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    version: &str,
    expected: &str,
) {
    for (reader, reported) in [
        ("DescribeFunction", described_status(router, case, name).await),
        ("ListFunctions", listed_status(router, case, name).await),
        (
            "TestFunction",
            tested_status(router, case, name, version).await,
        ),
    ] {
        assert_eq!(
            reported, expected,
            "case {case}: expected {reader} to report Status {expected} for the LIVE stage, got \
             {reported:?}"
        );
    }

    let development = describe_function(router, name, Some(STAGE_DEVELOPMENT)).await;
    let development_status = member(development.root(), "Status", case, &development.raw);
    assert_eq!(
        development_status, STATUS_UNPUBLISHED,
        "case {case}: expected the DEVELOPMENT stage to report Status {STATUS_UNPUBLISHED}, got \
         {development_status:?}"
    );
}

// ---------------------------------------------------------------------------
// The table
// ---------------------------------------------------------------------------

/// One row: the distributions that attach the one function, and whether the function is
/// republished once they do.
struct Row {
    case: &'static str,
    /// Where each attaching distribution carries the association — one distribution per
    /// entry.
    attachments: &'static [Attachment],
    /// Whether the function is published AGAIN once the attachments are in place, so a row
    /// covers both a status a publish could have written and one no publish ever saw.
    republished: bool,
}

/// The rows the rule is asserted over.
fn table() -> Vec<Row> {
    vec![
        Row {
            case: "one distribution, the default cache behaviour, never republished",
            attachments: &[Attachment::Default],
            republished: false,
        },
        Row {
            case: "one distribution, an ordered cache behaviour, republished",
            attachments: &[Attachment::Ordered],
            republished: true,
        },
        Row {
            case: "two distributions, one behaviour of each kind, never republished",
            attachments: &[Attachment::Default, Attachment::Ordered],
            republished: false,
        },
    ]
}

/// The function one row publishes: real viewer-request code, so the TEST that reads the
/// status really runs the stage it reports.
fn function(name: &str) -> Create {
    Create {
        case: "the function whose published status is read",
        name: name.to_string(),
        comment: "rewrites the URI".to_string(),
        runtime: "cloudfront-js-2.0",
        code: VIEWER_REQUEST_CODE.as_bytes().to_vec(),
        associations: Vec::new(),
        tags: Vec::new(),
    }
}

/// Create the function `name` and answer the version token its `DEVELOPMENT` stage stands at
/// — the version a publish and a test of it are checked against.
async fn created(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let answer = create_function(router, &function(name).xml()).await;
    assert_eq!(
        answer.status, 201,
        "case {case}: expected HTTP 201 creating the function, got {} with {}",
        answer.status, answer.raw
    );
    answer.header("etag").to_string()
}

/// Publish the function `name` at `version` and answer the status the publish reports.
async fn published_status(
    router: &MultiServiceRouter,
    case: &str,
    name: &str,
    version: &str,
) -> String {
    let answer = publish_function(router, name, version).await;
    assert_eq!(
        answer.status, 200,
        "case {case}: expected HTTP 200 from the publish, got {} with {}",
        answer.status, answer.raw
    );
    member(answer.root(), "Status", case, &answer.raw)
}

/// The ARN the describe of `name` reports for the function.
async fn function_arn(router: &MultiServiceRouter, case: &str, name: &str) -> String {
    let answer = describe_function(router, name, Some(STAGE_DEVELOPMENT)).await;
    member(answer.root(), "FunctionMetadata/FunctionARN", case, &answer.raw)
}

// ---------------------------------------------------------------------------
// The rule
// ---------------------------------------------------------------------------

/// The published stage's status follows the attachments the STORED distributions carry at the
/// instant of the read: a publish of a function nothing attaches reports it as unassociated,
/// an attachment made afterwards makes every read of that stage report it as deployed with no
/// republish, and removing the last attachment takes it back to unassociated.
#[tokio::test]
async fn the_published_status_follows_the_attachments_the_distributions_carry() {
    let router = emulator();

    for (index, row) in table().into_iter().enumerate() {
        let case = row.case;
        let name = format!("published_status_row_{index}");
        let version = created(&router, case, &name).await;
        let arn = function_arn(&router, case, &name).await;

        // Nothing attaches the function yet, so the publish — and every read of the stage it
        // wrote — reports the published-but-unattached status.
        let at_publish = published_status(&router, case, &name, &version).await;
        assert_eq!(
            at_publish, STATUS_UNASSOCIATED,
            "case {case}: expected the publish of a function nothing attaches to report Status \
             {STATUS_UNASSOCIATED}, got {at_publish:?}"
        );
        assert_live_status(&router, case, &name, &version, STATUS_UNASSOCIATED).await;

        // Each distribution attaches the published function at its own place. The attachment
        // is made AFTER the publish, which is the only order the service admits: an
        // association naming a function with no LIVE stage is refused.
        let mut attaching: Vec<String> = Vec::new();
        for (position, attachment) in row.attachments.iter().enumerate() {
            let reference = format!("published-status-{index}-{position}");
            let id = distribution(
                &router,
                case,
                &distribution_config(&reference, Some(*attachment), &arn),
            )
            .await;
            attaching.push(id);
            assert_live_status(&router, case, &name, &version, STATUS_DEPLOYED).await;
        }

        if row.republished {
            let at_republish = published_status(&router, case, &name, &version).await;
            assert_eq!(
                at_republish, STATUS_DEPLOYED,
                "case {case}: expected a republish of an attached function to report Status \
                 {STATUS_DEPLOYED}, got {at_republish:?}"
            );
            assert_live_status(&router, case, &name, &version, STATUS_DEPLOYED).await;
        }

        // Detaching one distribution at a time: the status stands while any attachment is
        // left, and falls back only once the last one is gone.
        let last = attaching.len() - 1;
        for (position, id) in attaching.iter().enumerate() {
            let reference = format!("published-status-{index}-{position}");
            reconfigure(
                &router,
                case,
                id,
                &distribution_config(&reference, None, &arn),
            )
            .await;
            let expected = if position == last {
                STATUS_UNASSOCIATED
            } else {
                STATUS_DEPLOYED
            };
            assert_live_status(&router, case, &name, &version, expected).await;
        }
    }
}

/// The control: a published function no distribution ever attaches reports the unattached
/// status however many distributions, and however many attachments of OTHER functions, the
/// store holds.
#[tokio::test]
async fn a_published_function_nothing_attaches_stays_unassociated() {
    let router = emulator();

    let attached = "status_control_attached";
    let attached_version = created(&router, "the attached function", attached).await;
    let attached_arn = function_arn(&router, "the attached function", attached).await;
    let at_publish = published_status(
        &router,
        "the attached function",
        attached,
        &attached_version,
    )
    .await;
    assert_eq!(
        at_publish, STATUS_UNASSOCIATED,
        "case the attached function: expected Status {STATUS_UNASSOCIATED} before anything \
         attaches it, got {at_publish:?}"
    );

    let control = "status_control_unattached";
    let control_version = created(&router, "the control function", control).await;
    let control_published = published_status(
        &router,
        "the control function",
        control,
        &control_version,
    )
    .await;
    assert_eq!(
        control_published, STATUS_UNASSOCIATED,
        "case the control function: expected Status {STATUS_UNASSOCIATED} from the publish, got \
         {control_published:?}"
    );

    // A distribution that attaches the OTHER function, and one that attaches nothing at all.
    distribution(
        &router,
        "the attached function",
        &distribution_config(
            "status-control-attaching",
            Some(Attachment::Default),
            &attached_arn,
        ),
    )
    .await;
    distribution(
        &router,
        "the control function",
        &distribution_config("status-control-bare", None, &attached_arn),
    )
    .await;

    assert_live_status(
        &router,
        "the attached function",
        attached,
        &attached_version,
        STATUS_DEPLOYED,
    )
    .await;
    assert_live_status(
        &router,
        "the control function",
        control,
        &control_version,
        STATUS_UNASSOCIATED,
    )
    .await;
}
