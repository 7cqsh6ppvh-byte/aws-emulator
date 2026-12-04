// SPDX-License-Identifier: CC0-1.0

//! The FORM a continuation token minted by this store travels in.
//!
//! RULE: a paginated read whose cursor is a position in this store's own records hands the
//! cursor back in the form this service's tokens are recorded in — base64 over a document of
//! the service's own — and that token discloses nothing of the records it is a position in:
//! neither the operation that minted it, nor the catalog, the database, the table, the job or
//! the Region the listing was over. It is honoured back, so a client that reads nothing out
//! of it still pages with it.
//!
//! Every call goes over the wire through the shared [`crate::wire`] harness, so what is
//! asserted is HTTP behaviour and not a direct call into a handler.
//!
//! The rows differ along what the rule generalises over: which paginated read handed the
//! token out (a listing of the tables of one database, a listing of one Region's jobs, the
//! account's resource policies), and so along what the cursor behind it is — a table name, a
//! job name, an ARN, the position before the first record — and what its scope is built from.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::wire::{call, emulator, ok, table_names, ACCOUNT_ID, REGION};

/// How many characters a word has to be before finding it inside base64 text says anything:
/// a short run of base64 characters occurs in any rendering by chance, a word does not.
const MEANINGFUL_DISCLOSURE: usize = 4;

/// A role ARN `CreateJob` accepts.
const ROLE_ARN: &str = "arn:aws:iam::000000000000:role/glue-token-form-role";

/// The database the catalog rows page over.
const DATABASE: &str = "token_form_warehouse";

/// The tables it holds, so a one-per-page listing has a page to continue from.
const TABLES: [&str; 3] = ["cloudfront_access_logs", "elb_logs", "vpc_flow_logs"];

/// A second database, so a listing over other records has a token of its own.
const OTHER_DATABASE: &str = "token_form_lake";

/// The jobs the job listing pages over.
const JOBS: [&str; 2] = ["token-form-job-alpha", "token-form-job-beta"];

/// A catalog holding [`TABLES`] in [`DATABASE`], a second database and two jobs.
async fn given_records(router: &MultiServiceRouter) {
    for database in [DATABASE, OTHER_DATABASE] {
        ok(
            router,
            "CreateDatabase",
            &json!({ "DatabaseInput": { "Name": database } }),
        )
        .await;
    }
    for table in TABLES {
        ok(
            router,
            "CreateTable",
            &json!({ "DatabaseName": DATABASE, "TableInput": { "Name": table } }),
        )
        .await;
    }
    for job in JOBS {
        ok(
            router,
            "CreateJob",
            &json!({
                "Name": job,
                "Role": ROLE_ARN,
                "Command": { "Name": "glueetl", "ScriptLocation": "s3://etl-scripts/etl.py" },
            }),
        )
        .await;
    }
}

/// The `NextToken` a listing answered, which every row asserts the form of.
fn next_token(case: &str, page: &Value) -> String {
    page.get("NextToken")
        .and_then(Value::as_str)
        .unwrap_or_else(|| {
            panic!("case {case}: this listing continues, so it carries a NextToken: {page}")
        })
        .to_string()
}

/// Assert the FORM of one token, and that it discloses none of `records`.
fn assert_token_form(case: &str, token: &str, records: &[&str]) {
    // Base64 — the alphabet an AWS continuation token travels in — over a document of this
    // service's own, which is what makes the token one word of text a client can log, budget
    // for and hand back whatever the position inside it is.
    let bytes = ::aws_smithy_types::base64::decode(token)
        .unwrap_or_else(|error| panic!("case {case}: a token is base64, got {token:?} ({error})"));
    let document: Value = ::serde_json::from_slice(&bytes).unwrap_or_else(|error| {
        panic!("case {case}: a token's bytes are a document, got {token:?} ({error})")
    });
    assert!(
        document.is_object(),
        "case {case}: expected a document, got {document}"
    );

    // Nothing of the listing is readable in it: not in its own rendering, and not in the
    // document it renders.
    let rendered = document.to_string();
    for secret in records {
        if secret.len() < MEANINGFUL_DISCLOSURE {
            continue;
        }
        assert!(
            !token.contains(secret),
            "case {case}: a token must disclose nothing of the listing, but {token:?} carries \
             {secret:?}"
        );
        assert!(
            !rendered.contains(secret),
            "case {case}: a token's document must disclose nothing of the listing, but \
             {rendered:?} carries {secret:?}"
        );
    }
}

/// Each paginated read that minted the token hands it out in that one form, over a cursor
/// nothing of the listing can be read out of — and honours it back.
#[tokio::test]
async fn every_minted_token_is_opaque_and_of_one_form() {
    let router = emulator();
    given_records(&router).await;

    // (case, the operation, the request that pages it one entry at a time, the records that
    // listing is over and must not be readable in its token)
    let rows: [(&str, &str, Value, Vec<&str>); 2] = [
        (
            "the tables of one database",
            "GetTables",
            json!({ "DatabaseName": DATABASE, "MaxResults": 1 }),
            vec![
                "GetTables",
                ACCOUNT_ID,
                DATABASE,
                TABLES[0],
                TABLES[1],
                TABLES[2],
            ],
        ),
        (
            "the jobs of one Region",
            "ListJobs",
            json!({ "MaxResults": 1 }),
            vec!["ListJobs", REGION, JOBS[0], JOBS[1]],
        ),
    ];

    for (case, operation, request, records) in rows {
        let first = ok(&router, operation, &request).await;
        let token = next_token(case, &first);
        assert_token_form(case, &token, &records);

        // The caller hands it back verbatim: the listing resumes, so the token is opaque
        // and not inert.
        let mut continued = request.clone();
        continued
            .as_object_mut()
            .expect("a request document")
            .insert("NextToken".to_string(), json!(token.clone()));
        let (status, second) = call(&router, operation, &continued).await;
        assert_eq!(
            status, 200,
            "case {case}: the token this listing minted must be honoured, got {status} with \
             {second}"
        );
        assert_ne!(
            second, first,
            "case {case}: a continuation serves the page after the first, got the same answer"
        );
    }

    // The resource-policy read opens on a token of its own — the position before its first
    // record — which carries no ARN of this account's and is honoured back the same way.
    let opening = ok(&router, "GetResourcePolicies", &json!({})).await;
    let token = next_token("the account's resource policies", &opening);
    assert_token_form(
        "the account's resource policies",
        &token,
        &["GetResourcePolicies", ACCOUNT_ID, REGION],
    );
    let (status, continued) = call(
        &router,
        "GetResourcePolicies",
        &json!({ "NextToken": token }),
    )
    .await;
    assert_eq!(
        status, 200,
        "case the account's resource policies: its own opening token must be honoured, got \
         {status} with {continued}"
    );
}

/// The token of one listing is a position in THAT listing: the same read repeated answers
/// the same token, so a client that compares two answers sees one, while a listing over
/// other records answers another value at the same position.
#[tokio::test]
async fn one_position_of_one_listing_is_one_token() {
    let router = emulator();
    given_records(&router).await;

    let page = json!({ "DatabaseName": DATABASE, "MaxResults": 1 });
    let first = ok(&router, "GetTables", &page).await;
    let again = ok(&router, "GetTables", &page).await;
    assert_eq!(
        first, again,
        "case the same listing twice: a read repeated must answer the same way"
    );

    // A listing of ANOTHER database is another position, so its token is another value.
    for table in [TABLES[0], TABLES[1]] {
        ok(
            &router,
            "CreateTable",
            &json!({ "DatabaseName": OTHER_DATABASE, "TableInput": { "Name": table } }),
        )
        .await;
    }
    let elsewhere = ok(
        &router,
        "GetTables",
        &json!({ "DatabaseName": OTHER_DATABASE, "MaxResults": 1 }),
    )
    .await;
    assert_eq!(
        table_names(&elsewhere),
        vec![TABLES[0].to_string()],
        "case another database's first page: expected its own first table, got {elsewhere}"
    );
    assert_ne!(
        next_token("another database's listing", &elsewhere),
        next_token("this database's listing", &first),
        "case two listings at the same position: each token names its own listing"
    );
}
