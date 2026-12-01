// SPDX-License-Identifier: CC0-1.0

//! What a stack update that asks for a declared Amazon CloudFront function to be PUBLISHED
//! does — end to end over each service's own wire.
//!
//! **The rule under test.** `AWS::CloudFront::Function`'s `AutoPublish` is "a flag that
//! determines whether to automatically publish the function to the LIVE stage", so a stack
//! operation that asks for the publish carries it out through CloudFront's own
//! `PublishFunction`, which "copies the function code from the DEVELOPMENT stage to LIVE" and
//! is conditional on the version of the function that read reports. The function therefore
//! keeps its identity — same physical resource id and same `FunctionARN` — the stack reaches
//! the completed status of the operation that asked for it, the published `Stage` the resource
//! reports is `LIVE`, and `DescribeFunction(Stage=LIVE)` answers for the function; a function
//! no operation asked to publish has no `LIVE` stage at all.
//!
//! The version that publish travels with comes from the function's own READ, because that is
//! where CloudFront reports it ("To publish a function, you must provide the function's name
//! and version (ETag value). To get these values, you can use ListFunctions and
//! DescribeFunction") — a write reports its version only where the model binds a header for
//! it, and `UpdateFunction` binds its own version member to a header no answer carries one in.
//!
//! The rows differ along what the rule generalises over: WHICH operation of the stack asks for
//! the publish (a create that declares `AutoPublish` true, and an update that TOGGLES it from
//! false), and a stack that never asks for one at all.
//!
//! Everything goes through the one router `harness.rs` builds: CloudFormation over awsQuery,
//! Amazon CloudFront over the restXml wire it speaks.

use smithy_server_runtime::MultiServiceRouter;

use crate::harness::{
    cloudfront, physical_resource_id, settled_stack_status, CLOUDFRONT_API_VERSION,
};
use crate::stack_lifecycle::{call, create_stack, member, router, xml_text, REGION};
use service_com_amazonaws_cloudformation_cloudformation::state::status;

/// The logical id every row declares its function under.
const SUBJECT: &str = "Fn";

/// The two stages a CloudFront function has, as that service's `FunctionStage` enum spells
/// them.
const STAGE_DEVELOPMENT: &str = "DEVELOPMENT";
const STAGE_LIVE: &str = "LIVE";

/// The status CloudFront reports a published function no cache behaviour has been associated
/// with in (`FunctionSummary$Status`).
const STATUS_UNASSOCIATED: &str = "UNASSOCIATED";

/// The code every row's function carries: a viewer-request handler, which is what a cache
/// behaviour runs.
const FUNCTION_CODE: &str = "function handler(event) { return event.request; }";

/// One deployment: whether the create asks for the publish, and whether an update then does.
struct PublishRow {
    case: &'static str,
    stack: &'static str,
    /// The function's name, which is what every call on it takes.
    name: &'static str,
    /// `AutoPublish` as the CREATE declares it.
    created_auto_publish: bool,
    /// `AutoPublish` as an UPDATE of the same stack declares it, or `None` for a row that is
    /// never updated.
    updated_auto_publish: Option<bool>,
    /// The stage the resource must report once every operation of the row has settled.
    reported_stage: &'static str,
    /// Whether CloudFront must hold a `LIVE` stage for the function by then.
    live_stage: bool,
}

const PUBLISH_ROWS: &[PublishRow] = &[
    PublishRow {
        case: "an update that toggles AutoPublish from false to true",
        stack: "cf-publish-toggle",
        name: "cf_publish_toggle",
        created_auto_publish: false,
        updated_auto_publish: Some(true),
        reported_stage: STAGE_LIVE,
        live_stage: true,
    },
    PublishRow {
        case: "a create that asks for the publish itself",
        stack: "cf-publish-on-create",
        name: "cf_publish_on_create",
        created_auto_publish: true,
        updated_auto_publish: None,
        reported_stage: STAGE_LIVE,
        live_stage: true,
    },
    PublishRow {
        case: "an update that re-declares AutoPublish true, so the publish happens again",
        stack: "cf-publish-again",
        name: "cf_publish_again",
        created_auto_publish: true,
        updated_auto_publish: Some(true),
        reported_stage: STAGE_LIVE,
        live_stage: true,
    },
    PublishRow {
        case: "a stack that never asks for a publish",
        stack: "cf-publish-never",
        name: "cf_publish_never",
        created_auto_publish: false,
        updated_auto_publish: Some(false),
        reported_stage: STAGE_DEVELOPMENT,
        live_stage: false,
    },
];

/// The template one row deploys, with `AutoPublish` as that operation declares it and
/// `comment` as the configuration's own: an UPDATE carries a comment of its own, so the row
/// whose flag does not change is still a CHANGED declaration of the resource rather than a
/// template with no update in it.
fn template(row: &PublishRow, auto_publish: bool, comment: &str) -> String {
    format!(
        r#"{{"Resources":{{"{SUBJECT}":{{"Type":"AWS::CloudFront::Function","Properties":{{
            "Name":"{}","AutoPublish":{auto_publish},"FunctionCode":"{FUNCTION_CODE}",
            "FunctionConfig":{{"Comment":"{comment}",
            "Runtime":"cloudfront-js-2.0"}}}}}}}},
            "Outputs":{{"Arn":{{"Value":{{"Fn::GetAtt":["{SUBJECT}","FunctionARN"]}}}},
            "Stage":{{"Value":{{"Fn::GetAtt":["{SUBJECT}","Stage"]}}}}}}}}"#,
        row.name
    )
}

/// The comment the CREATE of every row declares, and the one its UPDATE declares instead — so
/// an update is a changed declaration whatever the row does with the flag.
const CREATED_COMMENT: &str = "as created";
const UPDATED_COMMENT: &str = "as updated";

/// `GET /2020-05-31/function/{Name}/describe`, at `stage` when the read names one.
async fn describe_function(
    router: &MultiServiceRouter,
    name: &str,
    stage: Option<&str>,
) -> (u16, String) {
    let path = match stage {
        Some(stage) => {
            format!("/{CLOUDFRONT_API_VERSION}/function/{name}/describe?Stage={stage}")
        }
        None => format!("/{CLOUDFRONT_API_VERSION}/function/{name}/describe"),
    };
    cloudfront(router, "GET", &path).await
}

/// One output of the settled stack.
async fn output(case: &str, router: &MultiServiceRouter, stack: &str, key: &str) -> String {
    let (code, body) = call(router, "DescribeStacks", &[member("StackName", stack)]).await;
    assert_eq!(
        code, 200,
        "case {case:?}: DescribeStacks({stack}) must answer 200, got {code} {body}"
    );
    let block = crate::stack_lifecycle::list_members(&body, "Outputs")
        .into_iter()
        .find(|entry| xml_text(entry, "OutputKey").as_deref() == Some(key))
        .unwrap_or_else(|| panic!("case {case:?}: expected an output {key}, got {body}"));
    xml_text(&block, "OutputValue")
        .unwrap_or_else(|| panic!("case {case:?}: expected a value for {key}, got {block}"))
}

/// A stack operation that asks for a declared function to be published carries the publish out
/// in CloudFront, keeping the function's identity; one that asks for none leaves the function
/// at the `DEVELOPMENT` stage alone.
#[tokio::test]
async fn a_stack_operation_that_asks_for_a_publish_publishes_the_function_in_place() {
    let router = router();
    for row in PUBLISH_ROWS {
        let case = row.case;
        let (code, body) = create_stack(
            &router,
            row.stack,
            &template(row, row.created_auto_publish, CREATED_COMMENT),
            &[],
        )
        .await;
        assert_eq!(
            code, 200,
            "case {case:?}: CreateStack answered {code} with {body}"
        );
        let settled = settled_stack_status(case, &router, REGION, row.stack).await;
        assert_eq!(
            settled,
            status::CREATE_COMPLETE,
            "case {case:?}: the stack must reach CREATE_COMPLETE, got {settled:?}"
        );
        let created_id = physical_resource_id(&router, case, row.stack, SUBJECT).await;
        let created_arn = output(case, &router, row.stack, "Arn").await;

        // A function the create did not ask to publish exists at the DEVELOPMENT stage only,
        // which is what the toggle below changes.
        if !row.created_auto_publish {
            let (code, described) = describe_function(&router, row.name, Some(STAGE_LIVE)).await;
            assert_eq!(
                code, 404,
                "case {case:?}: an unpublished function must have no LIVE stage, got {code} \
                 {described}"
            );
            let stage = output(case, &router, row.stack, "Stage").await;
            assert_eq!(
                stage, STAGE_DEVELOPMENT,
                "case {case:?}: an unpublished function must report the DEVELOPMENT stage, \
                 got {stage:?}"
            );
        }

        if let Some(auto_publish) = row.updated_auto_publish {
            let (code, body) = call(
                &router,
                "UpdateStack",
                &[
                    member("StackName", row.stack),
                    member("TemplateBody", &template(row, auto_publish, UPDATED_COMMENT)),
                ],
            )
            .await;
            assert_eq!(
                code, 200,
                "case {case:?}: UpdateStack must be accepted, got {code} {body}"
            );
            let settled = settled_stack_status(case, &router, REGION, row.stack).await;
            assert_eq!(
                settled,
                status::UPDATE_COMPLETE,
                "case {case:?}: the stack must reach UPDATE_COMPLETE, got {settled:?}"
            );
        }

        // The identity the stack publishes is unchanged: the publish copies a stage of the
        // SAME function rather than replacing it.
        let settled_id = physical_resource_id(&router, case, row.stack, SUBJECT).await;
        assert_eq!(
            settled_id, created_id,
            "case {case:?}: the function must keep its physical resource id, got {settled_id}"
        );
        let settled_arn = output(case, &router, row.stack, "Arn").await;
        assert_eq!(
            settled_arn, created_arn,
            "case {case:?}: the function must keep its ARN, got {settled_arn}"
        );
        let stage = output(case, &router, row.stack, "Stage").await;
        assert_eq!(
            stage, row.reported_stage,
            "case {case:?}: expected the stage {:?}, got {stage:?}",
            row.reported_stage
        );

        // And what CloudFront itself holds: the LIVE stage the publish wrote, reported under
        // the status a published function nothing has associated is in.
        let (code, described) = describe_function(&router, row.name, Some(STAGE_LIVE)).await;
        if row.live_stage {
            assert_eq!(
                code, 200,
                "case {case:?}: DescribeFunction(LIVE) must answer for a published function, \
                 got {code} {described}"
            );
            assert_eq!(
                xml_text(&described, "Stage").as_deref(),
                Some(STAGE_LIVE),
                "case {case:?}: the LIVE read must report that stage, got {described}"
            );
            assert_eq!(
                xml_text(&described, "Status").as_deref(),
                Some(STATUS_UNASSOCIATED),
                "case {case:?}: a published function nothing associates must be unassociated, \
                 got {described}"
            );
            assert_eq!(
                xml_text(&described, "FunctionARN").as_deref(),
                Some(created_arn.as_str()),
                "case {case:?}: the LIVE stage must be the same function's, got {described}"
            );
        } else {
            assert_eq!(
                code, 404,
                "case {case:?}: a function no operation published must have no LIVE stage, \
                 got {code} {described}"
            );
        }

        // The DEVELOPMENT stage is still there either way: a publish copies a stage, it does
        // not move it.
        let (code, described) =
            describe_function(&router, row.name, Some(STAGE_DEVELOPMENT)).await;
        assert_eq!(
            code, 200,
            "case {case:?}: DescribeFunction(DEVELOPMENT) must answer 200, got {code} \
             {described}"
        );
    }
}
