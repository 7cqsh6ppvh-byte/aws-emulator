// SPDX-License-Identifier: CC0-1.0

//! `Distribution$InProgressInvalidationBatches`, end to end over HTTP.
//!
//! Every assertion goes through the router, so each case exercises routing, restXml
//! (de)serialization, the handler, the persisted state and serialization — the same path a
//! client takes.
//!
//! The rule under test: the member is "the number of invalidation batches currently in
//! progress" FOR THAT DISTRIBUTION, so `GetDistribution` counts it from the invalidation
//! records the distribution holds rather than from a tally a create bumped — a batch that
//! has finished is no longer counted, the count therefore DRAINS as the batches the
//! distribution holds finish, it never counts a batch created under another distribution,
//! and it never grows while nothing is created.
//!
//! Two things make the assertions independent of how fast the host runs. The relation
//! between the count and the batches is asserted as a SANDWICH — the batches still in
//! progress are read, then the count, then the batches again, and because a batch's status
//! only ever moves forward the count has to lie between the two readings — so no case
//! depends on a batch not having finished yet. And the drain is POLLED for: the condition is
//! looked for again until it holds or a generous deadline passes.
//!
//! The rows differ along what the rule generalises over: how many batches one distribution
//! holds (none, one, several) and how many objects each batch names, in both the wildcard
//! and the single-object forms.
//!
//! The wire harness, the configuration builder and the batch builder are
//! [`crate::distribution_lifecycle`]'s.

use std::time::Instant;

use smithy_server_runtime::MultiServiceRouter;

use crate::distribution_lifecycle::{
    batch_xml, config, create_distribution, create_invalidation, emulator, get_distribution,
    get_invalidation, POLL_INTERVAL, READY_DEADLINE,
};

/// `Invalidation$Status` once the batch has finished: "When the invalidation batch is
/// finished, the status is `Completed`."
const COMPLETED: &str = "Completed";

/// One distribution, created through the API, reported by its id.
async fn distribution(router: &MultiServiceRouter, reference: &str) -> String {
    let row = config("in-progress-batches", reference);
    let created = create_distribution(router, &row.xml()).await;
    assert_eq!(
        created.status, 201,
        "case {reference}: expected HTTP 201 from CreateDistribution, got {} with {}",
        created.status, created.raw
    );
    created.root().text_at("Id").unwrap_or_default().to_string()
}

/// Create one invalidation per entry of `batches` under `distribution_id` and report their
/// ids.
async fn create_batches(
    router: &MultiServiceRouter,
    case: &str,
    distribution_id: &str,
    batches: &[&[&str]],
) -> Vec<String> {
    let mut ids = Vec::new();
    for (index, paths) in batches.iter().enumerate() {
        let reference = format!("{case}-batch-{index}");
        let answer =
            create_invalidation(router, distribution_id, &batch_xml(&reference, paths)).await;
        assert_eq!(
            answer.status, 201,
            "case {case}: expected HTTP 201 creating batch {index}, got {} with {}",
            answer.status, answer.raw
        );
        ids.push(answer.root().text_at("Id").unwrap_or_default().to_string());
    }
    ids
}

/// The count the distribution `id` reports.
async fn in_progress_batches(router: &MultiServiceRouter, case: &str, id: &str) -> i64 {
    let read = get_distribution(router, id).await;
    assert_eq!(
        read.status, 200,
        "case {case}: expected HTTP 200 from GetDistribution, got {} with {}",
        read.status, read.raw
    );
    let reported = read
        .root()
        .find_text("InProgressInvalidationBatches")
        .unwrap_or_else(|| {
            panic!(
                "case {case}: the distribution reports no InProgressInvalidationBatches: {}",
                read.raw
            )
        })
        .to_string();
    reported.parse::<i64>().unwrap_or_else(|_| {
        panic!("case {case}: expected an integer batch count, got {reported:?}")
    })
}

/// How many of `invalidations` the distribution `id` still reports as unfinished.
async fn unfinished(
    router: &MultiServiceRouter,
    case: &str,
    id: &str,
    invalidations: &[String],
) -> i64 {
    let mut count = 0;
    for invalidation in invalidations {
        let read = get_invalidation(router, id, invalidation).await;
        assert_eq!(
            read.status, 200,
            "case {case}: expected HTTP 200 reading {invalidation}, got {} with {}",
            read.status, read.raw
        );
        let status = read.root().text_at("Status").unwrap_or_default().to_string();
        if status != COMPLETED {
            count += 1;
        }
    }
    count
}

/// Assert the count the distribution reports is the number of batches still in progress, as
/// the SANDWICH this suite's own documentation states: the batches are read, then the count,
/// then the batches again, and the count has to lie between the two readings because a
/// batch's status only ever moves forward.
async fn assert_counts_the_unfinished_batches(
    router: &MultiServiceRouter,
    case: &str,
    id: &str,
    invalidations: &[String],
) -> i64 {
    let before = unfinished(router, case, id, invalidations).await;
    let reported = in_progress_batches(router, case, id).await;
    let after = unfinished(router, case, id, invalidations).await;
    assert!(
        after <= reported && reported <= before,
        "case {case}: expected the count to be the number of batches still in progress \
         (between {after} and {before}), got {reported}"
    );
    reported
}

/// The rows: how many batches one distribution holds, and what each names.
fn rows() -> Vec<(&'static str, Vec<&'static [&'static str]>)> {
    vec![
        ("no batches at all", vec![]),
        ("one wildcard batch", vec![&["/*"][..]]),
        (
            "three batches, from one object to several",
            vec![
                &["/index.html"][..],
                &["/assets/app.js", "/assets/app.css"][..],
                &["/images/*", "/videos/*", "/docs/manual.pdf"][..],
            ],
        ),
    ]
}

/// The count a distribution reports is the number of its OWN invalidation batches that have
/// not finished, and it drains to zero as they finish — with no further call creating or
/// completing anything.
#[tokio::test]
async fn the_in_progress_batch_count_drains_as_the_batches_finish() {
    let router = emulator();

    for (index, (case, batches)) in rows().into_iter().enumerate() {
        let id = distribution(&router, &format!("drain-{index}")).await;

        // A distribution nothing has invalidated has no batch in flight.
        let fresh = in_progress_batches(&router, case, &id).await;
        assert_eq!(
            fresh, 0,
            "case {case}: expected a distribution with no invalidation to report 0, got {fresh}"
        );

        let created = create_batches(&router, case, &id, &batches).await;
        let mut previous = assert_counts_the_unfinished_batches(&router, case, &id, &created).await;
        assert!(
            previous <= i64::try_from(created.len()).expect("the batch count fits an i64"),
            "case {case}: expected at most the {} batches created to be in flight, got {previous}",
            created.len()
        );

        // The count DRAINS: the condition is polled for, never a span of the host's clock
        // waited out, and it never rises on the way down.
        let deadline = Instant::now() + READY_DEADLINE;
        loop {
            let reported =
                assert_counts_the_unfinished_batches(&router, case, &id, &created).await;
            assert!(
                reported <= previous,
                "case {case}: expected the count to fall as the batches finish, got {reported} \
                 after {previous}"
            );
            previous = reported;
            if reported == 0 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "case {case}: the in-progress batch count never drained, last count {reported}"
            );
            ::tokio::time::sleep(POLL_INTERVAL).await;
        }

        // Nothing is left in flight: every batch the distribution holds reads back finished,
        // and the count stays at zero however often it is read.
        let left = unfinished(&router, case, &id, &created).await;
        assert_eq!(
            left, 0,
            "case {case}: expected every batch to read back {COMPLETED}, got {left} unfinished"
        );
        let again = in_progress_batches(&router, case, &id).await;
        assert_eq!(
            again, 0,
            "case {case}: expected the drained count to stay at 0, got {again}"
        );
    }
}

/// A batch is counted by the distribution it was created under and by no other: a second
/// distribution reports nothing in flight while the first one's batches are, and the first
/// one's count is unaffected by the second one's.
#[tokio::test]
async fn a_batch_counts_only_for_the_distribution_it_was_created_under() {
    let router = emulator();
    let case = "two distributions, one invalidated";
    let invalidated = distribution(&router, "owner").await;
    let untouched = distribution(&router, "bystander").await;

    let created = create_batches(
        &router,
        case,
        &invalidated,
        &[&["/*"][..], &["/a.html", "/b.html"][..]],
    )
    .await;

    // Whatever the batches of the invalidated distribution are doing, the other one has
    // nothing of its own in flight.
    assert_counts_the_unfinished_batches(&router, case, &invalidated, &created).await;
    let bystander = in_progress_batches(&router, case, &untouched).await;
    assert_eq!(
        bystander, 0,
        "case {case}: expected the distribution nothing invalidated to report 0, got {bystander}"
    );

    // And once the batches have finished, both report nothing in flight.
    let deadline = Instant::now() + READY_DEADLINE;
    loop {
        if in_progress_batches(&router, case, &invalidated).await == 0 {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "case {case}: the in-progress batch count never drained"
        );
        ::tokio::time::sleep(POLL_INTERVAL).await;
    }
    let bystander = in_progress_batches(&router, case, &untouched).await;
    assert_eq!(
        bystander, 0,
        "case {case}: expected the distribution nothing invalidated to still report 0, got \
         {bystander}"
    );
}
