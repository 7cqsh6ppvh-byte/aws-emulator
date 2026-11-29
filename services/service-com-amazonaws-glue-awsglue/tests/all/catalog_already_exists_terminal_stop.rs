// SPDX-License-Identifier: CC0-1.0

//! End-to-end tests for the character the Data Catalog's already-exists sentence CLOSES on.
//!
//! The rule under test: a write for a name the Data Catalog already holds is refused
//! `AlreadyExistsException` (400) with the sentence that names the resource kind and states
//! that it already exists, reproduced whole — the terminal full stop every member of that
//! family carries included — while the OTHER conditions of the same surface keep their own
//! closing character, so the stop is a property of this one error class and is not
//! normalised across a surface's refusals.
//!
//! This is the guard the catalog's duplicate sentence is decided with: that sentence had
//! been served both with and without the stop, and it is read with the family it belongs to
//! — the catalog beside the database, the table, the partition, the connection, the crawler
//! and the registry, every one of them period-terminated, as is the catalog surface's own
//! miss sentence (`tests/all/catalog_refusal_terminal_punctuation.rs`). A re-edit of the
//! closing character on any one of them fails here.
//!
//! The rows differ along what the rule generalises over: the resource KIND whose duplicate
//! is asked for — including the table and the partition, which the per-surface suite
//! ([`crate::catalog_duplicate_create_wording::each_already_exists_surface_keeps_its_own_sentence`])
//! does not drive — and, for each of them, the requested name's value, length, casing and
//! character set, over the name table that suite owns. The expected sentences are written
//! out here as literals rather than read from the service's own constants, so this suite
//! pins the wording instead of restating it. Every call goes over the wire through the
//! shared [`crate::wire`] harness.
//!
//! Sources: the shared `AlreadyExistsException` of these writes ("a resource to be created
//! or added already exists", `smithy_query operation=CreateCatalog,CreateDatabase,
//! CreateTable,CreatePartition,CreateConnection,CreateCrawler,CreateRegistry`) and
//! `CatalogNameString`'s own `@pattern`, which the bound at the end of this suite is about.

use serde_json::{json, Value};
use smithy_server_runtime::MultiServiceRouter;

use crate::catalog_duplicate_create_wording::{
    catalog_names, connection_body, crawler_body, create_body, database_body, registry_body,
};
use crate::error_messages::{assert_refusal, assert_withholds};
use crate::wire::{emulator, error_message, ok};

/// The modelled error every write below answers for a name already held.
const ALREADY_EXISTS: &str = "AlreadyExistsException";

/// The modelled error a `Name` the catalog surface refuses answers.
const INVALID_INPUT: &str = "InvalidInputException";

/// The character every sentence of the already-exists family closes on.
const TERMINAL_STOP: char = '.';

/// The whole `Message` a `CreateCatalog` for a name the account already holds answers.
const CATALOG_ALREADY_EXISTS: &str = "Catalog already exists.";

/// The whole `Message` a `CreateCatalog` whose `Name` carries a character the catalog
/// surface forbids answers: the bound of the rule, a refusal of the SAME operation whose
/// sentence closes on the last letter of its last word.
const CATALOG_NAME_NOT_ALLOWED: &str =
    "Only lowercase letters, numbers, underscores and hyphens are allowed for catalog name";

/// The database the table and partition rows are created inside, and the one partition key
/// the partitioned table declares.
const HOLDING_DATABASE: &str = "terminal_stop_holding_db";
const PARTITION_KEY: &str = "dt";

/// The resource kinds whose duplicate the Data Catalog words, each with the whole sentence
/// ITS already-exists condition is refused with.
#[derive(Clone, Copy, Debug)]
enum Kind {
    Catalog,
    Database,
    Table,
    Partition,
    Connection,
    Crawler,
    Registry,
}

impl Kind {
    /// Every kind this suite drives, so a sentence that lost or gained its closing
    /// character on any one of them is reported by name.
    const ALL: [Kind; 7] = [
        Kind::Catalog,
        Kind::Database,
        Kind::Table,
        Kind::Partition,
        Kind::Connection,
        Kind::Crawler,
        Kind::Registry,
    ];

    /// The whole `Message` this kind's duplicate answers.
    fn sentence(self) -> &'static str {
        match self {
            Kind::Catalog => CATALOG_ALREADY_EXISTS,
            Kind::Database => "Database already exists.",
            Kind::Table => "Table already exists.",
            Kind::Partition => "Partition already exists.",
            Kind::Connection => "Connection already exists.",
            Kind::Crawler => "Crawler already exists.",
            Kind::Registry => "Registry already exists.",
        }
    }

    /// The operation that takes — and, repeated, runs into — a name of this kind.
    fn operation(self) -> &'static str {
        match self {
            Kind::Catalog => "CreateCatalog",
            Kind::Database => "CreateDatabase",
            Kind::Table => "CreateTable",
            Kind::Partition => "CreatePartition",
            Kind::Connection => "CreateConnection",
            Kind::Crawler => "CreateCrawler",
            Kind::Registry => "CreateRegistry",
        }
    }

    /// The request that creates this kind under `name`.
    fn request(self, name: &str) -> Value {
        match self {
            Kind::Catalog => create_body(name, "the stored definition"),
            Kind::Database => database_body(name),
            Kind::Table => json!({
                "DatabaseName": HOLDING_DATABASE,
                "TableInput": { "Name": name },
            }),
            // A partition is addressed by the values it carries for the holding table's
            // partition keys, so the row's name is the value this one is stored under.
            Kind::Partition => json!({
                "DatabaseName": HOLDING_DATABASE,
                "TableName": partitioned_table(),
                "PartitionInput": { "Values": [name] },
            }),
            Kind::Connection => connection_body(name),
            Kind::Crawler => crawler_body(name),
            Kind::Registry => registry_body(name),
        }
    }

    /// Whether this kind lives inside a database, which the suite then creates first.
    fn needs_a_database(self) -> bool {
        matches!(self, Kind::Table | Kind::Partition)
    }
}

/// The table the partition rows are stored in.
fn partitioned_table() -> String {
    "terminal_stop_partitioned_table".to_string()
}

/// Create the database the table and partition rows live in, holding one table partitioned
/// by a single key, so a repeat partition create runs into a value list already stored
/// rather than into a table that declares no keys.
async fn given_holding_database(router: &MultiServiceRouter) {
    ok(router, "CreateDatabase", &database_body(HOLDING_DATABASE)).await;
    ok(
        router,
        "CreateTable",
        &json!({
            "DatabaseName": HOLDING_DATABASE,
            "TableInput": {
                "Name": partitioned_table(),
                "PartitionKeys": [{ "Name": PARTITION_KEY, "Type": "string" }],
            },
        }),
    )
    .await;
}

/// RULE: each resource kind's already-exists refusal carries that kind's own sentence,
/// whole and character for character, closing on a full stop — whatever the requested name
/// is spelled like — and none of the sentences discloses the name it refused.
#[tokio::test]
async fn every_already_exists_sentence_closes_on_a_full_stop() {
    for kind in Kind::ALL {
        for (row, name) in catalog_names() {
            // A fresh emulator per row, so a name at the modelled ceiling can be taken in
            // every row without the store filling up across rows.
            let router = emulator();
            if kind.needs_a_database() {
                given_holding_database(&router).await;
            }
            let case = format!("{kind:?} / {row}");
            let request = kind.request(&name);
            ok(&router, kind.operation(), &request).await;

            let answered = assert_refusal(
                &router,
                &case,
                kind.operation(),
                &request,
                ALREADY_EXISTS,
                kind.sentence(),
            )
            .await;
            let message = error_message(&answered);
            // The whole sentence is compared above; the closing character is called out on
            // its own so a sentence that loses or gains it reports exactly that.
            assert!(
                message.ends_with(TERMINAL_STOP),
                "case {case}: the already-exists sentence closes on {TERMINAL_STOP:?}, got \
                 {message:?}"
            );
            assert_withholds(&case, &message, &name);
        }
    }
}

/// The BOUND of the rule: the closing character belongs to the already-exists class and is
/// not normalised onto the other refusals of a surface that answers it. The catalog's own
/// create refuses a `Name` outside the character class a catalog name is built from with a
/// sentence that closes on the last letter of its last word, on the very operation whose
/// duplicate sentence closes on a full stop.
///
/// The rows differ along WHICH character outside that class the name carries, and where in
/// the name it sits.
#[tokio::test]
async fn another_condition_of_the_same_surface_keeps_its_own_closing_character() {
    let router = emulator();

    // The separators and the prefix `CatalogNameString`'s pattern admits nowhere in a name
    // (`^(?!(.*[.\/\\]|aws:)).*$`, `smithy_query operation=CreateCatalog`), each in a
    // position the pattern still rejects.
    let rows = [
        ("a dot at the end", "refused-catalog."),
        ("a dot in the middle", "refused.catalog"),
        ("a forward slash", "refused/catalog"),
        ("a backslash", "refused\\catalog"),
    ];

    for (row, name) in rows {
        let answered = assert_refusal(
            &router,
            row,
            "CreateCatalog",
            &create_body(name, "a refused definition"),
            INVALID_INPUT,
            CATALOG_NAME_NOT_ALLOWED,
        )
        .await;
        let message = error_message(&answered);
        assert!(
            !message.ends_with(TERMINAL_STOP),
            "case {row}: this condition's sentence closes on its last word, got {message:?}"
        );
        assert_ne!(
            message,
            CATALOG_ALREADY_EXISTS,
            "case {row}: a refused name must not be answered the duplicate sentence"
        );
    }
}
