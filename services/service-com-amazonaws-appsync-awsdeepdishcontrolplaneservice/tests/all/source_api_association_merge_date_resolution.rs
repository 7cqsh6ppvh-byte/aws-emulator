// SPDX-License-Identifier: CC0-1.0

//! The RESOLUTION the instant a source-API association reports is published at, end to end
//! over HTTP.
//!
//! RULE: `SourceApiAssociation$lastSuccessfulMergeDate` targets `Date`, a bare timestamp shape
//! with no `@timestampFormat` override
//! (`smithy_query(query="shape", shape="SourceApiAssociation,Date")`), and this service speaks
//! `restJson1`, so the protocol default applies and the member reaches the body as a JSON
//! number of seconds since the epoch — and AppSync publishes it, like every other timestamp
//! member of this API, at WHOLE-SECOND granularity: whatever sub-second offset the host clock
//! was read at when the merge came due, the number a response carries is a plain count of
//! epoch seconds with no fractional part, it is the second the association's merge fell in,
//! and it is the same number on every answer that reports the same stored association.
//!
//! The member is written by a merge that was PERFORMED and by nothing else
//! (`merge_date_follows_the_performed_merge` asserts that order), so each row here observes it
//! on the association the clock has carried to `MERGE_SUCCESS`, and again after a further
//! merge of the same association: that member is what tells a caller WHICH merge the
//! association reports, so a merge performed inside the same second as the one before it is
//! dated at the first second that reports later ([`ADVANCE_PER_MERGE`]) — never earlier than
//! the merge before, and still a whole count of epoch seconds.
//!
//! The fractional digits are the subject, so every assertion reads the number out of the
//! response BYTES as the server wrote them rather than out of a parsed float, whose own
//! rendering would hide them — through the same reading
//! (`crate::reported_instant_resolution`) that holds an `Api`'s and a `ChannelNamespace`'s
//! stamps to this rule.
//!
//! The rows differ along what the rule generalises over: which operation created the
//! association (`AssociateMergedGraphqlApi` addresses the source API,
//! `AssociateSourceGraphqlApi` the Merged API), the `MergeType` it merges under, whether the
//! request described the association, which operation answers (the create, the read, the
//! update, and the read after a second merge) and — round by round — the sub-second offset the
//! host clock has reached by the time each merge comes due.
//!
//! Every wait is a poll on the CONDITION bounded by the association suite's generous deadline
//! (`await_terminal_merge`, `install_source_schema`), so a loaded machine and a fast one reach
//! the same assertions, and the harness is that suite's, so every assertion goes through the
//! router the production emulator mounts.

use serde_json::{json, Value};
use service_com_amazonaws_appsync_awsdeepdishcontrolplaneservice::state;
use smithy_server_runtime::MultiServiceRouter;

use crate::reported_instant_resolution::{assert_whole_seconds, call_raw, clock_second};
use crate::source_api_association::{
    associate_path, await_terminal_merge, call, create_pair, get_path, install_source_schema,
    router,
};

/// The member under assertion.
const MERGE_DATE: &str = "lastSuccessfulMergeDate";

/// How many passes the table is driven over, each letting its merges come due at whatever
/// sub-second offset the host clock has reached by then.
const ROUNDS: u32 = 2;

/// How far past the call that performed it one merge's date may fall: one second, the step
/// this granularity takes to report later than the association's previous merge when both
/// fall in the same second. The first merge of an association is dated by its own instant, so
/// only a row that has merged again allows this.
const ADVANCE_PER_MERGE: i64 = 1;

/// Which of the two operations that create ONE association the row calls.
#[derive(Debug, Clone, Copy)]
enum Through {
    /// `AssociateMergedGraphqlApi`: the path names the source API, the body the Merged API.
    TheSourceApi,
    /// `AssociateSourceGraphqlApi`: the path names the Merged API, the body the source API.
    TheMergedApi,
}

/// One row: which side created the association, the merge configuration it carries, and
/// whether it is described.
#[derive(Debug)]
struct Case {
    label: &'static str,
    through: Through,
    /// The `mergeType` the `sourceApiAssociationConfig` asks for, or `None` for a request
    /// that carries no config at all and so leaves the association on the modelled default.
    /// Source for the value set: `smithy_query(query="shape",
    /// shape="SourceApiAssociationConfig")` — "Valid merge types are `MANUAL_MERGE`
    /// (default) and `AUTO_MERGE`".
    merge_type: Option<&'static str>,
    description: Option<&'static str>,
}

/// The table: both association paths, every `MergeType` value plus the default a request that
/// asks for none takes, with and without a description.
fn cases() -> Vec<Case> {
    vec![
        Case {
            label: "the default merge type, associated from the source api",
            through: Through::TheSourceApi,
            merge_type: None,
            description: None,
        },
        Case {
            label: "a manual merge, associated from the merged api",
            through: Through::TheMergedApi,
            merge_type: Some("MANUAL_MERGE"),
            description: Some("read back for its merge date"),
        },
        Case {
            label: "an auto merge, associated from the source api",
            through: Through::TheSourceApi,
            merge_type: Some("AUTO_MERGE"),
            description: Some("subscribed to the source API's changes"),
        },
    ]
}

impl Case {
    /// The `sourceApiAssociationConfig` this row's requests carry, if any.
    fn config(&self) -> Option<Value> {
        self.merge_type
            .map(|merge_type| json!({"mergeType": merge_type}))
    }

    /// The path and body of the create this row goes through.
    fn create(&self, source_api_id: &str, merged_api_id: &str) -> (String, Value) {
        let (path, mut body) = match self.through {
            Through::TheSourceApi => (
                associate_path(source_api_id),
                json!({"mergedApiIdentifier": merged_api_id}),
            ),
            Through::TheMergedApi => (
                format!("/v1/mergedApis/{merged_api_id}/sourceApiAssociations"),
                json!({"sourceApiIdentifier": source_api_id}),
            ),
        };
        if let Some(description) = self.description {
            body["description"] = json!(description);
        }
        if let Some(config) = self.config() {
            body["sourceApiAssociationConfig"] = config;
        }
        (path, body)
    }

    /// The body an `UpdateSourceApiAssociation` of this row carries: the same configuration
    /// choices, so the update changes nothing but the merge date it reports.
    fn update(&self) -> Value {
        let mut body = json!({});
        if let Some(description) = self.description {
            body["description"] = json!(description);
        }
        if let Some(config) = self.config() {
            body["sourceApiAssociationConfig"] = config;
        }
        body
    }
}

/// Read the association over the wire and answer the merge date it reports, as written, having
/// asserted it is a whole count of epoch seconds falling inside
/// `[opened, <now> + advance]` — `advance` being how far past this call one merge's date may
/// be dated ([`ADVANCE_PER_MERGE`] per merge the association has performed beyond its first).
async fn reported_merge_date(
    router: &MultiServiceRouter,
    case: &str,
    method: &str,
    path: &str,
    body: Option<Value>,
    opened: i64,
    advance: i64,
) -> String {
    let (status, raw) = call_raw(router, method, path, body).await;
    let closed = clock_second() + advance;
    assert_eq!(
        status, 200,
        "case {case:?}: {method} {path} must answer 200, got {status} with body {raw}"
    );
    let reported = assert_whole_seconds(case, &raw, &[MERGE_DATE], opened, closed);
    reported
        .first()
        .map(|(_, written)| written.clone())
        .unwrap_or_else(|| panic!("case {case:?}: the answer must report {MERGE_DATE}: {raw}"))
}

/// RULE, over every operation that answers a `SourceApiAssociation`: the merge date it carries
/// is a whole epoch second, and every answer about one stored association reports the same
/// number until a further merge moves it forward.
#[tokio::test]
async fn the_merge_date_is_a_whole_epoch_second() {
    let router = router();

    for round in 0..ROUNDS {
        for (index, case) in cases().into_iter().enumerate() {
            let label = format!("{} in round {round}", case.label);
            let (source, merged) = create_pair(&router, &format!("merge-date-{round}-{index}")).await;
            // The merge carries the source API's types, so the API is given a schema before
            // the association schedules one: a merge that finds no type is not performed and
            // writes no date at all.
            install_source_schema(&router, &label, &source.id).await;

            // Every instant this association can report falls at or after this second.
            let opened = clock_second();
            let (path, body) = case.create(&source.id, &merged.id);
            let (status, raw) = call_raw(&router, "POST", &path, Some(body)).await;
            assert_eq!(
                status, 200,
                "case {label:?}: the association must be created, got {status} with body {raw}"
            );
            // The create only SCHEDULES the merge, so no merge has been performed yet and the
            // optional member is absent rather than written at any resolution.
            assert!(
                !raw.contains(MERGE_DATE),
                "case {label:?}: an association whose merge has not been performed must report \
                 no {MERGE_DATE}, got {raw}"
            );
            let association_id = serde_json::from_str::<Value>(&raw)
                .ok()
                .and_then(|answer| {
                    answer["sourceApiAssociation"]["associationId"]
                        .as_str()
                        .map(str::to_string)
                })
                .unwrap_or_else(|| panic!("case {label:?}: the create must mint an id: {raw}"));

            // The clock performs the merge the create scheduled, with no call asking for one.
            let settled =
                await_terminal_merge(&router, &label, &merged.id, &association_id).await;
            assert_eq!(
                settled["sourceApiAssociationStatus"].as_str(),
                Some(state::MERGE_SUCCESS),
                "case {label:?}: the merge of a source API that declares types must have been \
                 performed, got {settled:?}"
            );

            // The read, the update and a second read all report that one stored instant, as a
            // whole count of epoch seconds.
            let association_path = get_path(&merged.id, &association_id);
            let first = reported_merge_date(
                &router,
                &format!("{label} through GetSourceApiAssociation"),
                "GET",
                &association_path,
                None,
                opened,
                0,
            )
            .await;
            for (operation, method, body) in [
                ("UpdateSourceApiAssociation", "POST", Some(case.update())),
                ("GetSourceApiAssociation again", "GET", None),
            ] {
                let case = format!("{label} through {operation}");
                let reported = reported_merge_date(
                    &router,
                    &case,
                    method,
                    &association_path,
                    body,
                    opened,
                    0,
                )
                .await;
                assert_eq!(
                    reported, first,
                    "case {case:?}: the merge date must be the one the merge left ({first}), \
                     got {reported}"
                );
            }

            // A further merge of the same association is dated by that merge, and is reported
            // at the same resolution: a whole epoch second, and one that reports later than
            // the merge before it rather than leaving the two indistinguishable.
            let initiated = call(
                &router,
                "POST",
                &format!("{association_path}/merge"),
                None,
            )
            .await;
            assert_eq!(
                initiated.status, 200,
                "case {label:?}: StartSchemaMerge must answer 200, got {} {:?}",
                initiated.status, initiated.body
            );
            let remerged =
                await_terminal_merge(&router, &label, &merged.id, &association_id).await;
            assert_eq!(
                remerged["sourceApiAssociationStatus"].as_str(),
                Some(state::MERGE_SUCCESS),
                "case {label:?}: the second merge must have been performed too, got {remerged:?}"
            );
            let next = reported_merge_date(
                &router,
                &format!("{label} after a second merge"),
                "GET",
                &association_path,
                None,
                opened,
                ADVANCE_PER_MERGE,
            )
            .await;
            let (before, after) = (
                first.parse::<i64>().expect("a whole epoch second"),
                next.parse::<i64>().expect("a whole epoch second"),
            );
            assert!(
                after > before,
                "case {label:?}: a second merge must report later than {before}, got {after}"
            );
        }
    }
}
