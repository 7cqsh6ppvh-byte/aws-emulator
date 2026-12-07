// SPDX-License-Identifier: CC0-1.0

//! What a CHAIN of submissions answered out of ONE query result reports, inside a window
//! none of them reaches the end of.
//!
//! THE RULE UNDER TEST: a submission answered out of a previous result serves THAT result —
//! `ResultReuseInformation$ReusedPreviousResult` is "true if a previous query result was
//! reused; false if the result was generated from a new run of the query" — so every
//! submission the window still admits reports the rows the run that produced them computed
//! and scans nothing, even after the data under the query has changed. Serving a result
//! again produces no new result, which is why the window stays measured from that one run;
//! [`crate::result_reuse_window`] asserts the END of the window, and this suite the inside
//! of it, over the window a submission that names no age asks for ("the default is 60"
//! minutes).
//!
//! The cases span what the rule generalises over: how many submissions have already been
//! answered out of the result, and whether a submission asks for reuse at all.
//!
//! The mounting, the wire and the helpers are [`crate::result_reuse_window`]'s, so both
//! suites drive the one path a client's own submissions take. No span is waited out: every
//! execution is polled until it is terminal.

use crate::result_reuse_window::{
    answered, changed_rows, emulator, first_rows, given_a_table_registered_by_ddl, plain, reusing,
    s3_put, BUCKET, CHANGED_CSV, DATABASE, SOURCE,
};

/// How many submissions are answered out of the one result, after the run that produced it:
/// more than one, so what a CHAIN of answers reports is what is asserted rather than what a
/// single reuse does.
const ANSWERED_OUT_OF_IT: usize = 4;

/// Every submission the window still admits is answered out of the one result the first run
/// produced: each reports that reuse, serves that result's own rows — the data under the
/// query having changed in the meantime — and scans nothing.
#[tokio::test]
async fn every_submission_the_window_admits_serves_the_result_the_run_produced() {
    let router = emulator();
    given_a_table_registered_by_ddl(&router).await;
    let sql = format!("SELECT id, name FROM \"{DATABASE}\".\"{SOURCE}\" ORDER BY id");

    // The run that PRODUCES the result every submission below is answered out of.
    let case = "the run that produced the result";
    let produced = answered(&router, case, &reusing(&sql, None)).await;
    assert!(
        !produced.reused,
        "case {case:?}: the first run of a statement reuses nothing, got a reuse of {:?} rows",
        produced.rows
    );
    assert_eq!(
        produced.rows,
        first_rows(),
        "case {case:?}: expected {:?}, got {:?}",
        first_rows(),
        produced.rows
    );
    assert!(
        produced.scanned > 0,
        "case {case:?}: a run that read the data scanned some of it, got {}",
        produced.scanned
    );

    // The data UNDER the query changes, so a submission that ran the statement itself would
    // report different rows from the result above.
    s3_put(
        &router,
        "the changed data",
        &format!("/{BUCKET}/{SOURCE}/rows.csv"),
        CHANGED_CSV,
    )
    .await;

    // Each following submission, however many have been answered out of that result already.
    for answers in 1..=ANSWERED_OUT_OF_IT {
        let case = format!("the submission answered out of it after {answers} before it");
        let served = answered(&router, &case, &reusing(&sql, None)).await;
        assert!(
            served.reused,
            "case {case:?}: expected the previous result to answer it, got a fresh run of \
             {:?} rows",
            served.rows
        );
        assert_eq!(
            served.rows,
            first_rows(),
            "case {case:?}: an answer out of that result serves its own rows, not the data as \
             it is now ({:?}), expected {:?}, got {:?}",
            changed_rows(),
            first_rows(),
            served.rows
        );
        assert_eq!(
            served.scanned, 0,
            "case {case:?}: a reused answer read nothing, got {}",
            served.scanned
        );
    }

    // And a submission that asks for NO reuse runs the statement whatever is inside the
    // window, so it reads the data as it is now.
    let case = "a submission that asks for no reuse at all";
    let fresh = answered(&router, case, &plain(&sql)).await;
    assert!(
        !fresh.reused,
        "case {case:?}: a submission asking for no reuse is answered out of nothing, got a \
         reuse of {:?} rows",
        fresh.rows
    );
    assert_eq!(
        fresh.rows,
        changed_rows(),
        "case {case:?}: expected the data as it is now {:?}, got {:?}",
        changed_rows(),
        fresh.rows
    );
}
