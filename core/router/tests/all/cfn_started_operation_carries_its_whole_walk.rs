// SPDX-License-Identifier: CC0-1.0

//! A stack operation this service STARTED carries its own walk to the end, with nobody reading
//! it.
//!
//! RULE: **every transition a started stack operation owes is materialised by CloudFormation
//! itself, however many steps the walk takes — so a client that never reads the stack still
//! finds the resources it declared created in the services that own them, and the stack resting
//! in a terminal status.** CloudFormation is asynchronous ("CreateStack … starts" the creation,
//! and `StackStatus` walks from `CREATE_IN_PROGRESS` to a terminal member of
//! `com.amazonaws.cloudformation#StackStatus`), so WHEN a deployment finishes is the service's
//! own doing: a client driven by the stack's events, or one that simply comes back later, makes
//! no call that could carry it.
//!
//! What a deployment's walk COSTS in steps is its own: a chain of resources each declared
//! `DependsOn` the one before it takes a step per link, and the service's own carrier is paced
//! by WAITS between its passes. If a pass took one step, the number of links in a template
//! would decide whether the stack ever settles unread at all — which is the reader deciding
//! when the deployment finishes, and the rule above says it is not.
//!
//! The rows differ along the one thing the rule generalises over: HOW MANY LINKS the declared
//! chain has — one (the degenerate chain), four, and a chain long enough that its steps
//! outnumber the passes the service's carrier makes, which is where one step per pass and a
//! whole walk per pass differ.
//!
//! The chain is declared in `AWS::Logs::LogGroup`s, whose owning service holds each group under
//! the name the template gives it, so WHETHER the walk reached a link is read off Amazon
//! CloudWatch Logs — not off the stack, which is the one thing a row must not read while its
//! deployment is in flight.
//!
//! Nothing here asserts on how long anything took: each wait is on a CONDITION, looked at again
//! until it holds or a generous deadline passes.

use serde_json::{json, Map, Value};
use smithy_server_runtime::MultiServiceRouter;
use std::time::Instant;

// Every wire caller comes from the suite that owns it rather than from a second copy here.
use crate::cfn_declared_log_alarm_evaluates_on_ingested_lines::{
    cfn, logs, router as emulator, DEADLINE, LOOK_AGAIN,
};
use crate::query_wire::{element, elements, opt_element};

/// The `StackStatus` a completed deployment reports.
const CREATE_COMPLETE: &str = "CREATE_COMPLETE";

/// How long the declared groups keep their records, a value `RetentionInDays`' own set admits.
const RETENTION_IN_DAYS: u64 = 7;

/// One row: the stack it deploys and how many links its declared chain has.
struct Row {
    case: &'static str,
    stack: &'static str,
    links: usize,
}

/// The table: one row per length of the declared chain, from the degenerate one to a chain
/// whose steps outnumber the passes the service's carrier makes.
fn rows() -> Vec<Row> {
    vec![
        Row {
            case: "a chain of one link",
            stack: "cfn-walk-one-link",
            links: 1,
        },
        Row {
            case: "a chain of four links",
            stack: "cfn-walk-four-links",
            links: 4,
        },
        Row {
            case: "a chain of more links than the carrier makes passes",
            stack: "cfn-walk-long-chain",
            links: 16,
        },
    ]
}

/// The logical id of link `index` of a chain.
fn link_id(index: usize) -> String {
    format!("Link{index}")
}

/// The name a deployment of `stack` declares for link `index` of its chain.
fn group_name(stack: &str, index: usize) -> String {
    format!("{stack}-{index}")
}

/// The template a row deploys: `links` log groups, each declared `DependsOn` the one before it,
/// so the deployment's walk has one level per link.
fn template(stack: &str, links: usize) -> String {
    let mut resources = Map::new();
    for index in 0..links {
        let mut resource = json!({
            "Type": "AWS::Logs::LogGroup",
            "Properties": {
                "LogGroupName": group_name(stack, index),
                "RetentionInDays": RETENTION_IN_DAYS,
            },
        });
        if index > 0 {
            resource["DependsOn"] = json!([link_id(index - 1)]);
        }
        resources.insert(link_id(index), resource);
    }
    json!({
        "AWSTemplateFormatVersion": "2010-09-09",
        "Description": "a chain of log groups, one level per link",
        "Resources": Value::Object(resources),
    })
    .to_string()
}

/// The names Amazon CloudWatch Logs holds for the groups of `stack`'s chain, sorted, so a row
/// compares a SET of names rather than the order one read happened to list them in.
async fn groups_held(router: &MultiServiceRouter, case: &str, stack: &str) -> Vec<String> {
    let answer = logs(
        router,
        case,
        "DescribeLogGroups",
        &json!({ "logGroupNamePrefix": format!("{stack}-") }),
    )
    .await;
    answer["logGroups"]
        .as_array()
        .map(|groups| {
            groups
                .iter()
                .filter_map(|group| group["logGroupName"].as_str())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn a_started_deployment_creates_every_link_of_its_chain_unread() {
    let router = emulator();

    for row in rows() {
        let case = row.case;
        let body = template(row.stack, row.links);
        let answer = cfn(
            &router,
            case,
            "CreateStack",
            &[("StackName", row.stack), ("TemplateBody", &body)],
        )
        .await;
        let stack_id = element(&answer, "StackId");

        // The walk is CloudFormation's to carry: until every link is held by the service that
        // owns the groups, this row reads that service and never the stack — so nothing a row
        // does can be what moves the deployment on.
        let wanted: Vec<String> = {
            let mut names: Vec<String> = (0..row.links)
                .map(|index| group_name(row.stack, index))
                .collect();
            names.sort();
            names
        };
        let giving_up_at = Instant::now() + DEADLINE;
        let mut held = groups_held(&router, case, row.stack).await;
        while held.len() < wanted.len() && Instant::now() < giving_up_at {
            tokio::time::sleep(LOOK_AGAIN).await;
            held = groups_held(&router, case, row.stack).await;
        }
        held.sort();
        assert_eq!(
            held, wanted,
            "case {case:?}: expected the started deployment to create every link of its chain \
             with nobody reading the stack, got {held:?}"
        );

        // ...and the stack itself rests in the status that walk reached.
        let mut status = String::new();
        let giving_up_at = Instant::now() + DEADLINE;
        while Instant::now() < giving_up_at {
            let described = cfn(&router, case, "DescribeStacks", &[("StackName", &stack_id)]).await;
            status = opt_element(&described, "StackStatus").unwrap_or_default();
            if !status.ends_with("_IN_PROGRESS") {
                break;
            }
            tokio::time::sleep(LOOK_AGAIN).await;
        }
        assert_eq!(
            status, CREATE_COMPLETE,
            "case {case:?}: expected the deployed chain to leave the stack complete, got \
             {status} with the resource failures {:?}",
            elements(
                &cfn(
                    &router,
                    case,
                    "DescribeStackEvents",
                    &[("StackName", &stack_id)]
                )
                .await,
                "ResourceStatusReason"
            )
        );
    }
}
