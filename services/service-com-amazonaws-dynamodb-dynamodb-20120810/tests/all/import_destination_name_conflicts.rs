// SPDX-License-Identifier: CC0-1.0

//! What an `ImportTable` whose DESTINATION NAME is already held by a table is answered
//! with.
//!
//! RULE under test: an import CREATES the table its `TableCreationParameters` declare, and a
//! table's name is the whole selector it is addressed by — so a request naming a name this
//! account already holds a table of in the Region asks to create a table that is already
//! there and is refused SYNCHRONOUSLY, 400 `ResourceInUseException` with the sentence this
//! service states for a taken name ("You attempted to recreate an existing table", the
//! `ResourceInUseException` doc): `Table already exists: <TableCreationParameters.TableName>`.
//! Nothing is registered for such a call — the catalogue keeps reporting only the imports
//! that were accepted — and the table holding the name is left exactly as it stands.
//!
//! WHAT THAT TABLE IS DOING makes no difference, which is what the rows vary: a settled
//! table, a table whose create has not settled yet, and a table an earlier import is still
//! filling are each a table of that name. The last of them is the one a caller reaches by
//! retrying an import it already started, which is what makes the refusal the idempotency
//! guard a client reads it as: the retry cannot race a second task into the same table.
//!
//! Every call is driven over the wire, with Amazon S3 mounted beside DynamoDB on one engine
//! so the source an import reads is a bucket that service really holds, and the status a
//! caller must wait for is POLLED rather than slept on.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use service_com_amazonaws_dynamodb_dynamodb_20120810::state;

use crate::emulator::{
    call, create_bucket, describe_when_active, emulator_with_s3, error_code, message, ok,
    put_object, REGION,
};

/// The bucket every row imports from.
const BUCKET: &str = "import-destination-conflicts";

/// The key prefix the source object sits under, which every request narrows its source to.
const PREFIX: &str = "import-data/";

/// One `TableCreationParameters` declaring a single `HASH` key of type `S`: the rows are
/// about the NAME, not the shape.
fn parameters(name: &str) -> Value {
    json!({
        "TableName": name,
        "KeySchema": [{"AttributeName": "Part", "KeyType": "HASH"}],
        "AttributeDefinitions": [{"AttributeName": "Part", "AttributeType": "S"}],
        "BillingMode": "PAY_PER_REQUEST",
    })
}

/// One import of [`BUCKET`] into `name`, in the DynamoDB JSON form a table export writes.
fn import_request(name: &str) -> Value {
    json!({
        "S3BucketSource": {"S3Bucket": BUCKET, "S3KeyPrefix": PREFIX},
        "InputFormat": "DYNAMODB_JSON",
        "TableCreationParameters": parameters(name),
    })
}

/// The emulator with the source bucket created through Amazon S3's own API and one item
/// under the prefix every request names.
async fn emulator_with_source() -> MultiServiceRouter {
    let router = emulator_with_s3();
    create_bucket(&router, BUCKET).await;
    put_object(
        &router,
        BUCKET,
        &format!("{PREFIX}data.json"),
        format!("{}\n", json!({"Item": {"Part": {"S": "imported"}}})).into_bytes(),
    )
    .await;
    router
}

/// How many imports the catalogue holds for the table named `name`.
async fn imports_for(router: &MultiServiceRouter, name: &str) -> usize {
    let listed = ok(
        router,
        "ListImports",
        json!({"TableArn": state::table_arn(REGION, name)}),
    )
    .await;
    listed["ImportSummaryList"]
        .as_array()
        .map(Vec::len)
        .unwrap_or_default()
}

#[tokio::test]
async fn an_import_naming_a_table_the_account_already_holds_is_refused() {
    let router = emulator_with_source().await;

    // The destination of each row comes to be a table a different way, and the refusal is
    // the same: the name is taken. `registered` is how many imports the catalogue must hold
    // for that name once the conflicting call has been refused — the accepted import for
    // the row whose table an import is filling, and none for the rows whose table no import
    // created.
    let settled = "ConflictSettled";
    ok(&router, "CreateTable", parameters(settled)).await;
    describe_when_active(&router, "a settled destination", settled).await;
    let creating = "ConflictCreating";
    ok(&router, "CreateTable", parameters(creating)).await;
    let importing = "ConflictImporting";
    let accepted = ok(&router, "ImportTable", import_request(importing)).await;
    assert_eq!(
        accepted["ImportTableDescription"]["ImportStatus"],
        json!("IN_PROGRESS"),
        "case a free name: the first import is accepted and runs, got {accepted}"
    );

    let rows: [(&str, &str, usize); 3] = [
        ("a settled table", settled, 0),
        ("a table whose create has not settled", creating, 0),
        ("a table an earlier import is still filling", importing, 1),
    ];
    for (case, name, registered) in rows {
        let (status, answered) = call(&router, "ImportTable", import_request(name)).await;
        assert_eq!(
            (
                status,
                error_code(&answered).as_str(),
                message(&answered).as_str(),
            ),
            (
                400,
                "ResourceInUseException",
                format!("Table already exists: {name}").as_str(),
            ),
            "case {case:?}: expected the taken-name refusal, got {status} with {answered}"
        );
        let held = imports_for(&router, name).await;
        assert_eq!(
            held, registered,
            "case {case:?}: a refused import registers nothing, so {registered} import(s) are \
             held for {name}, got {held}"
        );
        // The table that held the name is still there, and still the table it was: the
        // refusal touched nothing.
        let described = ok(&router, "DescribeTable", json!({"TableName": name})).await;
        assert_eq!(
            described["Table"]["TableName"],
            json!(name),
            "case {case:?}: the table holding the name is left as it stands, got {described}"
        );
    }

    // And a name no table holds is still accepted, so what the rows above read back is the
    // name being taken and not the source or the declaration.
    let free = ok(&router, "ImportTable", import_request("ConflictFreeName")).await;
    assert_eq!(
        free["ImportTableDescription"]["ImportStatus"],
        json!("IN_PROGRESS"),
        "case a name no table holds: the import is accepted, got {free}"
    );
    assert_eq!(
        imports_for(&router, "ConflictFreeName").await,
        1,
        "case a name no table holds: its import is registered"
    );
}
