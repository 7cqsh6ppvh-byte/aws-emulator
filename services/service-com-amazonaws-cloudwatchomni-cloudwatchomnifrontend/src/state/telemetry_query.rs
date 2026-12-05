// SPDX-License-Identifier: CC0-1.0

//! The telemetry QUERY a session runs: the record a submitted query is held as, what a
//! query may READ, the window a scan of a datastore is held to, and what a run answers.
//!
//! `StartTelemetryQuery`'s model doc reads "Starts a telemetry query within a session.
//! Submits the provided query string for execution in the specified session. Use
//! GetTelemetryQueryResults to poll for results and check query status", and
//! `GetTelemetryQueryResults`'s reads "Returns the results for the specified query". So a
//! query is a record of THIS store, minted by a start inside one session, addressed
//! afterwards by the id the backend minted for it, and read back by a poll that reports the
//! status and the results it holds — which is why the record below is keyed by that id and
//! carries the session, the owner and what the run produced.
//!
//! It lives beside the store rather than in one operation's file because the start that
//! submits a query, the stop that ends it and the poll that reports it read the same
//! record, and because what a query may name, the id form and the page cursor are
//! properties of the STORE rather than of a single request.
//!
//! ## What a query may read
//!
//! A query string is PARSED, never matched: `sqlparser` reads it, the same way a view's
//! `definition` is read ([`super::view_definition_rejection`]), so a query is admitted for
//! the structure of the SQL the caller wrote rather than for the shape of its text. It has
//! to name where to read telemetry from, every name a `FROM` clause carries has to RESOLVE —
//! against the datastores this account's telemetry is held in ([`TELEMETRY_DATASTORES`]) or
//! against a view the store holds — and reading a view reads whatever its definition names,
//! as that definition stands when the query is submitted. `CreateView` admits a definition
//! for being one SQL query without resolving what is inside it, so a stored view may well
//! name something this account does not hold; that is decided HERE, which is also why
//! redefining a view changes what a query over it reads, and why deleting one leaves its
//! name resolving to nothing.
//!
//! ## What a scan is held to
//!
//! A datastore holds the account's telemetry as it arrives, so a scan is held to the WINDOW
//! it reads: the reading has to bound a range from below and from above. A view carries the
//! window of its own scan, so a query that reads one is already bounded by the definition's
//! window and needs no second window of its own; a query that bounds none anywhere is
//! refused.
//!
//! ## What a run answers
//!
//! The run is the scan, and it happens when the query is SUBMITTED: the telemetry is in
//! this process, so the scan is bounded by the store rather than by anything a caller waits
//! for, and the record is complete before the start answers. `Running` is the status of a
//! run still going and `Cancelled` the status a stop that reached one would record; neither
//! is a status this store leaves a record in, because no run of it outlives its submission.
//!
//! The rows a run reports are the telemetry records its scan matched. Nothing in this API
//! ingests a telemetry record — no operation of this service writes one, and this emulator
//! forwards none from another service — so the datastores this store holds are EMPTY, every
//! scan matches no records, and a run reports no rows and the zero records it scanned. The
//! rows come from the scan rather than from the request, so a datastore that does hold
//! records reports them without changing anything here.

use std::collections::{HashMap, HashSet};
use std::ops::ControlFlow;

use ::sqlparser::ast::{
    BinaryOperator, Expr, GroupByExpr, ObjectName, ObjectNamePart, Query, SelectItem, SetExpr,
    Statement, Visit, Visitor,
};

/// How many query records the store keeps.
///
/// A query result does not live for ever — `GetTelemetryQueryResults` reads the results of a
/// query the service still holds — and this emulator models no retention clock for one, so
/// this is the emulator's OWN bound on the store rather than a claim about any retention
/// period. `StartTelemetryQuery` models no quota failure, so the bound is kept by DROPPING
/// the oldest record rather than by refusing a start: it is what stops
/// [`super::ComAmazonawsCloudwatchomniCloudwatchomnifrontendState::telemetry_queries`]
/// growing without end however many queries one session runs, and with it the per-request
/// work done under the store lock.
pub const TELEMETRY_QUERY_RETAINED: usize = 1_000;

/// `QueryStatus`'s value for a query whose run finished, which every run of this store has
/// by the time the start that submitted it answers.
pub const QUERY_STATUS_COMPLETE: &str = "Complete";

/// The datastores this account's telemetry is held in, which are what a query may read
/// besides the views the store holds.
///
/// `ListTelemetryFields` takes a `dataSetName` and reports "the telemetry fields available
/// in the specified dataset, granular to telemetry type", so the account's telemetry is
/// held in named collections; the model fixes no name for one, and recorded behavior calls
/// the collection a query's `FROM` clause names a DATASTORE
/// ([`QUERY_MUST_NAME_A_DATASTORE`]). The account's own telemetry is in the datastore named
/// below, which is the one every account has and the one a query reads when it names no
/// view. A name that is neither it nor a view the store holds resolves to nothing
/// ([`datastore_not_found_message`]).
pub const TELEMETRY_DATASTORES: &[&str] = &[DEFAULT_DATASTORE];

/// The datastore the account's own telemetry is held in.
pub const DEFAULT_DATASTORE: &str = "default";

/// The prefix every view name carries — `ViewName`'s `@pattern` is
/// How a `ResourceNotFoundException` of this service names the telemetry query kind in its
/// `resourceType`, which the model calls "Not always present".
pub const TELEMETRY_QUERY_RESOURCE_TYPE: &str = "TelemetryQuery";

/// The message a read or a stop of a query the caller submitted none of earns.
///
/// Recorded behavior: wholly FIXED text naming the resource kind, in sentence case and with
/// no trailing period, carrying nothing of the id the request addressed the query by.
pub const TELEMETRY_QUERY_NOT_FOUND_MESSAGE: &str = "Query not found";

/// How many result rows one page carries when the request names no `maxResults`.
///
/// `GetTelemetryQueryResults$maxResults` is "the maximum number of result rows to return
/// per page" and documents no default, so a request that names none takes a FULL page: the
/// maximum its `@range(min: 1, max: 1000)` admits.
pub const DEFAULT_RESULT_ROWS_PER_PAGE: i32 = 1_000;

/// How every refusal of a query string this service could not run reads: the fixed opening
/// of a refusal whose detail follows it verbatim.
///
/// Recorded behavior: a query string the service reads but cannot run is refused as an
/// invalid SQL VALIDATION error, with the fixed text below and then the one thing that is
/// wrong with it, in sentence case and with no trailing period
/// ([`QUERY_MUST_NAME_A_DATASTORE`] is the recorded whole of one such refusal).
pub const INVALID_SQL_VALIDATION: &str = "Invalid SQL: validation error: ";

/// How a refusal of text no SQL parser can read opens; the parser's own rendering of what is
/// wrong with it follows verbatim.
///
/// Recorded behavior: the SQL layer's own prefix and then the compiler's reading of the text
/// — what it expected, the token it stopped on and that token's line and column — because
/// the defect is in the TEXT rather than in what the text asks for, and nothing but the text
/// says where it stopped making sense. The parser's crate-level prefix, which names the
/// parser rather than the fault, is not part of it (`super::parser_detail`).
pub const INVALID_SQL: &str = "Invalid SQL: ";

/// The whole text a refusal of one statement that is not a query carries.
pub const QUERY_MUST_BE_A_SELECT_QUERY: &str =
    "Invalid SQL: validation error: Only SELECT statements are supported";

/// The whole text a refusal of anything but one statement carries.
pub const QUERY_MUST_BE_ONE_STATEMENT: &str =
    "Invalid SQL: validation error: Exactly one SELECT statement is required";

/// The whole text a refusal of a query that reads no datastore carries.
///
/// Recorded behavior, verbatim: wholly FIXED text, naming the clause that has to carry a
/// datastore and withholding everything of the query that did not. It is the refusal of
/// every query whose reading names no datastore — one with no `FROM` clause at all, and one
/// whose `FROM` names only views that read none either, since a view is the query it is
/// defined by and reading it reads whatever that definition reads.
pub const QUERY_MUST_NAME_A_DATASTORE: &str =
    "Invalid SQL: validation error: At least one datastore is required in FROM clause";

/// The longest window one scan may read, as the refusal of a scan that does not bound its
/// own window states it ([`time_range_not_bounded_message`]).
///
/// It belongs to the refusal rather than to a check of its own: a reading that bounds no
/// window reads a range longer than any limit, which is what that refusal says of it. A
/// reading that DOES bound one is admitted on the bound it carries.
const MAX_SCAN_RANGE_DAYS: u32 = 365;

/// The whole text a refusal of a scan whose reading bounds no window carries, for the table
/// that scan would have read.
///
/// Recorded behavior: the fixed text names the longest range a scan may read and then what to
/// add to bound one — the predicate, the datastore's own timestamp field, and the two
/// instants it is held between, in the units that field carries. `<start_ns>` and `<end_ns>`
/// are part of that fixed text: they are what the CALLER is told to put in, not values this
/// service fills in. The one variable part is the table, taken from the reading of the
/// query's `FROM` clause. Unlike the sibling clause on a query that names no datastore
/// ([`QUERY_MUST_NAME_A_DATASTORE`]), the recorded text of this one carries no `Invalid SQL:`
/// opening.
pub fn time_range_not_bounded_message(table: &str) -> String {
    format!(
        "validation error: Time range for table '{table}' exceeds {MAX_SCAN_RANGE_DAYS} days. \
         Add WHERE `@timestamp` BETWEEN <start_ns> AND <end_ns>."
    )
}

/// The whole text a refusal of a start in a session that has been STOPPED carries.
///
/// Recorded behavior, verbatim: the two fixed sentences — that the session is over, and
/// what to call to get another one — carrying nothing of the request. It is the refusal
/// `StopTelemetryQuerySession`'s doc describes the effect of: "After a session is stopped it
/// cannot be reused".
pub const SESSION_TERMINATED_MESSAGE: &str =
    "Session has been terminated. Please call StartSession to create a new session.";

/// The whole text a refusal of a start against a session id the caller holds nothing under
/// carries, for the `session_id` the request named.
///
/// The operation models no `ResourceNotFoundException`, so an id nothing was ever minted
/// under — and an id another caller's session was minted under, since a session belongs to
/// the principal that started it — is a parameter specified incorrectly.
///
/// Recorded behavior: the fixed text `session ` and ` not found` around the id the request
/// addressed the session by, taken verbatim from the request, so the refusal says WHICH
/// session resolved to nothing when several are in flight.
pub fn session_not_found_message(session_id: &str) -> String {
    format!("session {session_id} not found")
}

/// How deep a query may read through views before the reading is refused.
///
/// A view's definition may name another view, so reading is recursive; this bounds that
/// recursion, and the visited set that goes with it stops a cycle two views define between
/// them — a name a reading cannot read through is a name it did not resolve
/// ([`table_not_found_message`]).
const MAX_VIEW_BINDING_DEPTH: usize = 10;

/// How many view definitions ONE request may read through, whatever its query string names.
///
/// The emulator's OWN bound, and the one that caps the work a query string can ask for:
/// `queryString` is `@length(1..64000)`, so one query may name a great many relations, and
/// each may stand for a view that names more — the work is the PRODUCT of the two. This
/// bounds that product (see [`Reading`]): far above any query a client writes, and far below
/// what would hold the store's lock for long. Beyond it a name reads as one the service did
/// not resolve, the same answer [`MAX_VIEW_BINDING_DEPTH`] gives.
const MAX_VIEW_DEFINITIONS_READ: usize = 256;

/// How a refusal names a name in a `FROM` clause that is not a table this query can read.
///
/// Recorded behavior: the SQL planner's own failure to BIND the name, naming it in single
/// quotes, with no trailing period. It is the refusal of every name a `FROM` clause carries
/// that the planner has no table for — a datastore the account does not have, and a view the
/// store holds nothing under, one a delete released among them.
pub fn table_not_found_message(named: &str) -> String {
    format!("Error during planning: table '{named}' not found")
}

/// A telemetry query as persisted.
///
/// The model declares no query structure beyond what `GetTelemetryQueryResults` answers —
/// the status, the rows and the statistics — so the record holds that plus the session it
/// ran in, the owner a read is scoped by, the string it ran and when it was submitted.
#[derive(Debug, Clone)]
pub struct StoredTelemetryQuery {
    /// Submission order, so the oldest record is the one a bounded store drops and a row
    /// page is stable.
    pub seq: u64,
    /// The id the backend minted for this query, which is what a caller addresses it by
    /// ([`mint_telemetry_query_id`]).
    pub query_id: String,
    /// The session the query was submitted in, which `StartTelemetryQuery` answers with.
    pub session_id: String,
    /// The principal that submitted the query ([`super::caller_principal`]), which is the
    /// caller that may read and stop it.
    pub owner: String,
    /// The query string as submitted.
    pub query_string: String,
    /// When the query was submitted.
    pub submitted_at: ::aws_smithy_types::DateTime,
    /// The status its run reached, a `QueryStatus` value.
    pub status: String,
    /// The rows the scan matched.
    pub rows: Vec<HashMap<String, String>>,
    /// How many bytes of telemetry the scan read.
    pub bytes_scanned: f64,
    /// How many telemetry records the scan read.
    pub records_scanned: i64,
    /// How many of them matched the query.
    pub records_matched: i64,
}

impl StoredTelemetryQuery {
    /// What share of the run has been done, as `QueryStatistics$percentComplete` reports it:
    /// all of it once the run finished, and none of it for a run that did not.
    pub fn percent_complete(&self) -> i32 {
        if self.status == QUERY_STATUS_COMPLETE {
            100
        } else {
            0
        }
    }
}

/// What scanning the telemetry a query reads produced.
///
/// The counts are part of the answer rather than decoration: `QueryStatistics` reports them,
/// and they are read off the same scan the rows are.
#[derive(Debug, Default, Clone)]
pub struct TelemetryScan {
    /// One row per telemetry record the query matched.
    pub rows: Vec<HashMap<String, String>>,
    /// How many bytes of telemetry the scan read.
    pub bytes_scanned: f64,
    /// How many records the scan read.
    pub records_scanned: i64,
    /// How many of them matched.
    pub records_matched: i64,
}

impl super::ComAmazonawsCloudwatchomniCloudwatchomnifrontendState {
    /// Run the scan an admitted query asks for, over the telemetry this account holds.
    ///
    /// Reached through [`Self::admit_telemetry_query`], which parses the statement and
    /// admits it; called under the store's own lock, because the telemetry is in this
    /// process and a scan is bounded by what the store holds — so the run is over before the
    /// submission answers.
    ///
    /// The datastores of this store hold NO telemetry record — nothing in this API ingests
    /// one, and this emulator forwards none from another service — so a scan reads no
    /// records and matches none, whichever datastore the query reads. Its INPUT is therefore
    /// the empty relation, and the rows are what the submitted statement answers over that
    /// input: none for a statement that reports its matching records, and the one row SQL
    /// folds an empty input into for a statement that aggregates it ([`aggregated_rows`]).
    fn scan_telemetry(&self, statement: &Statement) -> TelemetryScan {
        let Statement::Query(parsed) = statement else {
            // Only a query is ever admitted, so only a query is ever scanned.
            return TelemetryScan::default();
        };
        TelemetryScan {
            rows: aggregated_rows(parsed),
            // Read off the records the scan read, of which there were none.
            bytes_scanned: 0.0,
            records_scanned: 0,
            records_matched: 0,
        }
    }

    /// The OPEN session `owner` holds under `session_id`, or `None` when that caller holds
    /// none open under it.
    ///
    /// A terminated session "cannot be reused" (`StopTelemetryQuerySession`), so it is not a
    /// session a query may be submitted in; a session another caller started is not this
    /// caller's either.
    pub fn open_query_session(
        &self,
        owner: &str,
        session_id: &str,
    ) -> Option<&super::StoredQuerySession> {
        self.query_sessions
            .get(session_id)
            .filter(|stored| stored.owner == owner && stored.stopped_at.is_none())
    }

    /// Why `session_id` is not a session `owner` may submit a query in, or `None` when it is
    /// one.
    ///
    /// The two are different answers: a session this caller STOPPED is a session it held, so
    /// the refusal says the session is over and what to call for another
    /// ([`SESSION_TERMINATED_MESSAGE`]), while an id this caller never held a session under
    /// says that no session is held under THAT id ([`session_not_found_message`]) — a
    /// session another caller started is that same answer, since a session belongs to the
    /// principal that started it.
    pub fn query_session_rejection(&self, owner: &str, session_id: &str) -> Option<String> {
        match self.query_sessions.get(session_id) {
            Some(stored) if stored.owner != owner => Some(session_not_found_message(session_id)),
            Some(stored) if stored.stopped_at.is_some() => {
                Some(SESSION_TERMINATED_MESSAGE.to_string())
            }
            Some(_) => None,
            None => Some(session_not_found_message(session_id)),
        }
    }

    /// Record `query` as submitted, keeping the store's bound: the oldest record is dropped
    /// when the store is already holding its retained count, so the results of the most
    /// recent queries are what it keeps.
    pub fn insert_telemetry_query(&mut self, query: StoredTelemetryQuery) {
        while self.telemetry_queries.len() >= TELEMETRY_QUERY_RETAINED {
            let Some(oldest) = self
                .telemetry_queries
                .values()
                .min_by_key(|held| held.seq)
                .map(|held| held.query_id.clone())
            else {
                break;
            };
            self.telemetry_queries.remove(&oldest);
        }
        self.telemetry_queries.insert(query.query_id.clone(), query);
    }

    /// The query `owner` submitted under `query_id`, or `None` when that caller submitted
    /// none under it.
    ///
    /// An id nothing was minted under and an id another caller holds are the same answer: a
    /// query belongs to the principal that submitted it.
    pub fn telemetry_query(&self, owner: &str, query_id: &str) -> Option<&StoredTelemetryQuery> {
        self.telemetry_queries
            .get(query_id)
            .filter(|stored| stored.owner == owner)
    }

    /// Admit `query_string` and run the scan it asks for, or answer why it is not a query
    /// this account can run.
    ///
    /// Decided against the STORE, because what a query may read is what the ACCOUNT holds:
    /// the datastores its telemetry is in and the views it has defined, each view read
    /// through its definition as that definition now stands. The reading is scoped to the
    /// account rather than to the calling principal, which is what the resources it reads
    /// are scoped to: the datastore holds the account's own telemetry, and a view's name is
    /// its identity "within the account and region" (`CreateView`), so `GetView`, `ListViews`
    /// and `DeleteView` answer one caller of this account with what another defined. What IS
    /// the caller's own — the session a query runs in, and the query record itself, with the
    /// rows it produced — is scoped to the principal by the operations that address it
    /// ([`Self::query_session_rejection`], [`Self::telemetry_query`]), so no caller reads a
    /// record another caller submitted. One call does the admission and the run so the
    /// statement is parsed ONCE: the refusal and the run are two answers about the same
    /// reading.
    pub fn admit_telemetry_query(&self, query_string: &str) -> Result<TelemetryScan, String> {
        let statement = match super::read_one_query(query_string) {
            // One query: a query of telemetry reads it.
            super::OneQuery::Query(statement) => statement,
            // One statement of another kind — a mutation, a definition, a transaction
            // control. A telemetry query reads telemetry, so the kind is the defect.
            super::OneQuery::NotAQuery => return Err(QUERY_MUST_BE_A_SELECT_QUERY.to_string()),
            // Any other count: more than one statement, or text carrying none at all.
            super::OneQuery::NotOneStatement => {
                return Err(QUERY_MUST_BE_ONE_STATEMENT.to_string())
            }
            // Text no SQL parser can read as statements at all. ITS diagnosis is the
            // refusal: the expectation, the offending token and that token's position are
            // facts about the submitted text, which is what the caller has to fix.
            super::OneQuery::Unreadable(diagnosis) => {
                return Err(format!("{INVALID_SQL}{}", super::parser_detail(&diagnosis)))
            }
        };

        // One reading of the store per request, which is what bounds the work a query
        // string can ask for: every view definition it walks is read through this budget.
        let mut reading = Reading {
            store: self,
            definitions_left: MAX_VIEW_DEFINITIONS_READ,
        };

        // What the query READS: every name its `FROM` clauses carry.
        let named_tables = read_tables(&statement);

        // A query of telemetry reads telemetry, so it has to name where to read it from: a
        // query with no `FROM` clause names nothing, and neither does one whose only sources
        // are names it defined for itself.
        if named_tables.is_empty() {
            return Err(QUERY_MUST_NAME_A_DATASTORE.to_string());
        }

        // ONE reading of the whole statement answers everything the rest of the rules are
        // about: the name it stopped on, which datastore it reaches, and whether anything it
        // reads through bounds the window it scans.
        let reach = reading
            .reading_of(&statement, 0, &mut HashSet::new())
            // A name that nothing of this account answers to — at any depth, so a name
            // inside a view as well as the view itself — is where the reading stopped.
            .map_err(|missing| table_not_found_message(&missing))?;

        // Every name resolved, but a view is the query it is defined by, so one that reads
        // only views whose definitions read no datastore reaches no telemetry. That is the
        // same rule as naming nowhere to read from, so it is the same refusal.
        let Some(datastore) = reach.datastore else {
            return Err(QUERY_MUST_NAME_A_DATASTORE.to_string());
        };

        // The window the reading scans, over the statement AND the definitions it reads
        // through: a view carries the window of its own scan, so a query over one needs no
        // second window of its own. The refusal names the datastore the scan would have read,
        // which is the table the reading reached.
        if !reach.bounds_a_window {
            return Err(time_range_not_bounded_message(&datastore));
        }

        Ok(self.scan_telemetry(&statement))
    }
}

/// What reading a statement through the store found.
#[derive(Debug, Default, Clone)]
struct Reach {
    /// The first of the account's datastores the reading reaches, which is the table a
    /// refusal of what that reading would have scanned names; `None` when it reaches none.
    datastore: Option<String>,
    /// Whether anything the reading passes through bounds the window it scans.
    bounds_a_window: bool,
}

/// ONE request's reading of the views the store holds, and the budget that bounds it.
///
/// Reading a name means reading the definition of every view behind it, and a query string
/// names as many as its modelled `@length(1..64000)` leaves room for, each of which may name
/// more: the work is the PRODUCT of what the caller writes and what the account has defined.
/// This bounds that product — the budget is per REQUEST and is shared by every name the
/// query carries, so one query string reads at most [`MAX_VIEW_DEFINITIONS_READ`] view
/// definitions however it is written, and one reading answers every rule rather than walking
/// the same views once per rule. [`MAX_VIEW_BINDING_DEPTH`] and the path below bound ONE
/// descent; this is what bounds how many descents there are.
///
/// That bound is also what the STORE's lock is held for: the whole reading is at most
/// [`MAX_VIEW_DEFINITIONS_READ`] readings of a `@length(1..10000)` definition, so the span
/// one request holds the lock for does not depend on how much the caller wrote.
struct Reading<'store> {
    /// The store the reading resolves against.
    store: &'store super::ComAmazonawsCloudwatchomniCloudwatchomnifrontendState,
    /// How many view definitions this request may still read.
    definitions_left: usize,
}

impl Reading<'_> {
    /// The definition of the view `named`, read as the one query it is, or `None` when the
    /// store holds no such view, its definition is not one query, or this request has spent
    /// its budget.
    ///
    /// A definition this request cannot afford to read reads as a name that does not
    /// resolve, the same answer a depth beyond [`MAX_VIEW_BINDING_DEPTH`] gets: a bound the
    /// service hits is a reading it did not complete, never a reading it guessed at.
    fn definition_of(&mut self, named: &str) -> Option<Statement> {
        let view = self.store.views.get(named)?;
        if self.definitions_left == 0 {
            return None;
        }
        self.definitions_left -= 1;
        super::one_query_of(&view.definition)
    }

    /// What reading `statement` through the store finds, or the name it stopped on.
    ///
    /// A datastore answers to its own name. A view answers through its definition, so both
    /// what the reading reaches and the name it stops on may come from INSIDE a view rather
    /// than from the view itself — which is what makes a redefinition change what a query
    /// over that view reads. `on_path` carries the views the current descent is inside, so a
    /// cycle two views define between them stops the reading while two names reading one
    /// third view each read it.
    fn reading_of(
        &mut self,
        statement: &Statement,
        depth: usize,
        on_path: &mut HashSet<String>,
    ) -> Result<Reach, String> {
        let mut reach = Reach {
            datastore: None,
            bounds_a_window: bounds_a_range(statement),
        };
        for named in read_tables(statement) {
            if is_datastore(&named) {
                // The first datastore the reading names is the one a refusal reports, so a
                // reading that reaches several keeps the one it reached first.
                if reach.datastore.is_none() {
                    reach.datastore = Some(named);
                }
                continue;
            }
            // A name this descent is already inside, or one it cannot afford to read, is
            // where the reading stopped — as is a name nothing of this account answers to.
            if depth >= MAX_VIEW_BINDING_DEPTH || !on_path.insert(named.clone()) {
                return Err(named);
            }
            let read = match self.definition_of(&named) {
                Some(inside) => self.reading_of(&inside, depth + 1, on_path),
                None => Err(named.clone()),
            };
            on_path.remove(&named);
            let inside = read?;
            if reach.datastore.is_none() {
                reach.datastore = inside.datastore;
            }
            reach.bounds_a_window |= inside.bounds_a_window;
        }
        Ok(reach)
    }

}

/// Whether `named` is one of the account's telemetry datastores.
fn is_datastore(named: &str) -> bool {
    TELEMETRY_DATASTORES.contains(&named)
}

/// The rows `parsed` answers over an EMPTY input: the one row an aggregation folds no
/// records into, and no rows at all for a statement that reports the records it matched.
///
/// Standard SQL: a statement whose select list aggregates and that groups by nothing has the
/// whole input as its one group, so it answers exactly one row however many records the
/// input held — `count` over no records is 0 — while a statement that reports records, or
/// one that groups, answers one row per record or per group and so answers none. `Row` is a
/// map of strings, so a column whose value is null carries no entry in it: `count` is the
/// aggregate with a value over no records, and the others have none.
///
/// Each column is named as the statement names it — its alias when it carries one, and
/// otherwise the expression as the statement wrote it.
fn aggregated_rows(parsed: &Query) -> Vec<HashMap<String, String>> {
    let SetExpr::Select(select) = parsed.body.as_ref() else {
        // A set operation over empty inputs is the union of what each side answers; this
        // one is reached only through [`scan_telemetry`], where the sides answer nothing.
        return Vec::new();
    };
    // A grouped statement answers one row per group, and an empty input has no groups.
    let grouped = match &select.group_by {
        GroupByExpr::All(_) => true,
        GroupByExpr::Expressions(expressions, _) => !expressions.is_empty(),
    };
    if grouped || !select.projection.iter().any(is_aggregated_item) {
        return Vec::new();
    }
    let mut row: HashMap<String, String> = HashMap::new();
    for item in &select.projection {
        let (expression, column) = match item {
            SelectItem::UnnamedExpr(expression) => (expression, expression.to_string()),
            SelectItem::ExprWithAlias { expr, alias } => (expr, alias.value.clone()),
            // A wildcard reports the records of its input, which an aggregation has folded.
            _ => continue,
        };
        if let Some(value) = aggregate_over_no_records(expression) {
            row.insert(column, value);
        }
    }
    vec![row]
}

/// Whether one select item AGGREGATES its input rather than reporting a record of it.
///
/// An aggregate is a call to one of the functions SQL aggregates with
/// ([`SQL_AGGREGATES`]); any other call — a scalar function over a record's own fields, like
/// `lower(service)` — reports a record, so a statement carrying only those answers one row
/// per record and none at all over an empty input.
fn is_aggregated_item(item: &SelectItem) -> bool {
    let expression = match item {
        SelectItem::UnnamedExpr(expression) => expression,
        SelectItem::ExprWithAlias { expr, .. } => expr,
        _ => return false,
    };
    aggregate_name(expression).is_some()
}

/// The value an aggregate expression folds NO records into, or `None` when it has none —
/// which is also the answer for an expression that is not a bare aggregate call.
///
/// `count` counts the records it was given, so over none it is zero. Every other aggregate
/// — a sum, an average, a least or a greatest — is OF the records it was given, and there is
/// no such value over none, which SQL answers as null. An aggregate inside a larger
/// expression (`count(*) + 1`, `coalesce(sum(x), 0)`) is a computation over that null and is
/// answered as one too: no entry rather than a value this does not compute.
fn aggregate_over_no_records(expression: &Expr) -> Option<String> {
    let named = aggregate_name(expression)?;
    (named == COUNT_AGGREGATE).then(|| "0".to_string())
}

/// The aggregate `expression` calls, when it is a call to one.
fn aggregate_name(expression: &Expr) -> Option<String> {
    let Expr::Function(function) = expression else {
        return None;
    };
    let named = function
        .name
        .0
        .last()
        .and_then(ObjectNamePart::as_ident)
        .map(|ident| ident.value.to_ascii_lowercase())?;
    SQL_AGGREGATES
        .contains(&named.as_str())
        .then_some(named)
}

/// The aggregate functions a statement of this query language folds its input with.
///
/// SOURCE: the set-function specification of SQL itself — `COUNT`, `SUM`, `AVG`, `MIN`,
/// `MAX`, the two standard deviations and the two variances — rather than any member of this
/// service's model, which names no function at all. A call to anything else is a computation
/// over one record rather than over the set of them.
const SQL_AGGREGATES: &[&str] = &[
    COUNT_AGGREGATE,
    "sum",
    "avg",
    "min",
    "max",
    "stddev",
    "stddev_pop",
    "stddev_samp",
    "var_pop",
    "var_samp",
    "variance",
];

/// The one aggregate with a value over no records at all.
const COUNT_AGGREGATE: &str = "count";

/// The tables `statement` reads: every relation it names, at any depth, less the names it
/// defined for itself in a `WITH` clause.
///
/// A dotted name is read as the name it spells (`view.errors` is one view, not a table
/// `errors` in a schema `view`), and a quoted identifier reads as its value, so a view
/// addressed as `"view"."errors"` resolves like the bare name.
fn read_tables(statement: &Statement) -> Vec<String> {
    let mut walk = TableWalk::default();
    let _ = statement.visit(&mut walk);
    walk.relations
        .into_iter()
        .filter(|named| !walk.defined.contains(named))
        .collect()
}

/// The relations a statement names, and the names it defines for itself.
#[derive(Debug, Default)]
struct TableWalk {
    /// Every relation named, in the order the walk met them, each once.
    relations: Vec<String>,
    /// The names a `WITH` clause defined, which no table has to resolve.
    defined: HashSet<String>,
    /// The relations already recorded, so one named twice is recorded once.
    seen: HashSet<String>,
}

impl Visitor for TableWalk {
    /// The walk never stops early: every relation of the statement is read.
    type Break = ();

    fn pre_visit_query(&mut self, query: &Query) -> ControlFlow<Self::Break> {
        for cte in query.with.iter().flat_map(|with| with.cte_tables.iter()) {
            self.defined.insert(cte.alias.name.value.clone());
        }
        ControlFlow::Continue(())
    }

    fn pre_visit_relation(&mut self, relation: &ObjectName) -> ControlFlow<Self::Break> {
        let named = dotted_name(relation);
        if self.seen.insert(named.clone()) {
            self.relations.push(named);
        }
        ControlFlow::Continue(())
    }
}

/// The name an `ObjectName` spells: its identifier parts' values joined by the period that
/// separated them.
fn dotted_name(relation: &ObjectName) -> String {
    let parts: Vec<String> = relation
        .0
        .iter()
        .map(|part| {
            ObjectNamePart::as_ident(part)
                .map_or_else(|| part.to_string(), |ident| ident.value.clone())
        })
        .collect();
    parts.join(".")
}

/// Whether `statement` bounds the window a scan reads: some field constrained from BELOW
/// and from ABOVE.
///
/// Decided on the FORM of the constraint rather than on the name of the field it is on, so
/// whichever field a dataset carries its instants in, a `BETWEEN` over it and a pair of
/// comparisons around it both bound the scan, and a predicate that selects values without
/// bounding a range does not.
fn bounds_a_range(statement: &Statement) -> bool {
    let mut walk = RangeWalk::default();
    let _ = statement.visit(&mut walk);
    walk.bounded
        .values()
        .any(|bounds| bounds.below && bounds.above)
}

/// Which directions each field of a statement is bounded in.
#[derive(Debug, Default)]
struct RangeWalk {
    /// Field name -> the bounds the statement puts on it.
    bounded: HashMap<String, Bounds>,
}

/// The two sides a field can be bounded on.
#[derive(Debug, Default, Clone, Copy)]
struct Bounds {
    /// A lower bound: `field >= x`, `field > x` or a `BETWEEN`'s low end.
    below: bool,
    /// An upper bound: `field <= x`, `field < x` or a `BETWEEN`'s high end.
    above: bool,
}

impl RangeWalk {
    /// Record that `field` is bounded below, above, or both.
    fn record(&mut self, field: String, below: bool, above: bool) {
        let bounds = self.bounded.entry(field).or_default();
        bounds.below |= below;
        bounds.above |= above;
    }
}

impl Visitor for RangeWalk {
    /// The walk never stops early: every expression of the statement is read.
    type Break = ();

    fn pre_visit_expr(&mut self, expr: &Expr) -> ControlFlow<Self::Break> {
        match expr {
            // `field BETWEEN low AND high` bounds the field on both sides at once; the
            // negated form excludes a range rather than bounding one.
            Expr::Between {
                expr,
                negated: false,
                ..
            } => {
                if let Some(field) = field_name(expr) {
                    self.record(field, true, true);
                }
            }
            Expr::BinaryOp { left, op, right } => {
                let (below, above) = match op {
                    BinaryOperator::Gt | BinaryOperator::GtEq => (true, false),
                    BinaryOperator::Lt | BinaryOperator::LtEq => (false, true),
                    _ => (false, false),
                };
                if below || above {
                    // `field > x` bounds the field below and `x > field` bounds it above:
                    // which side the field stands on decides which bound it gets.
                    if let Some(field) = field_name(left) {
                        self.record(field, below, above);
                    } else if let Some(field) = field_name(right) {
                        self.record(field, above, below);
                    }
                }
            }
            _ => {}
        }
        ControlFlow::Continue(())
    }
}

/// The field an expression names, when it names one: an identifier, bare or qualified.
fn field_name(expr: &Expr) -> Option<String> {
    match expr {
        Expr::Identifier(ident) => Some(ident.value.clone()),
        Expr::CompoundIdentifier(parts) => parts
            .last()
            .map(|ident| ident.value.clone())
            .filter(|value| !value.is_empty()),
        Expr::Nested(inner) => field_name(inner),
        _ => None,
    }
}

/// A fresh query id.
///
/// The model states no format for it beyond `@length(1..64)` and `^[a-z0-9-]+$` on
/// `StartTelemetryQueryResponse$queryId`; every other id this backend mints and documents no
/// prefix for is a v4 UUID, and a canonical lowercase UUID is 36 characters drawn from
/// exactly that character class, so that is what this mints — as a session id is
/// ([`super::mint_query_session_id`]).
pub fn mint_telemetry_query_id() -> String {
    super::fresh_uuid()
}

/// The prefix a result-row page token carries, so a token minted for one collection cannot
/// be replayed against another.
const TELEMETRY_QUERY_ROW_PAGE_TOKEN_PREFIX: &str = "telemetry-query-rows:";

/// What a result-row page token is minted under: the collection AND the query whose rows it
/// resumes, so a token minted while paging one query's results names no resume point in
/// another's.
fn telemetry_query_row_page_scope(query_id: &str) -> String {
    format!("{TELEMETRY_QUERY_ROW_PAGE_TOKEN_PREFIX}{query_id}:")
}

/// Mint the opaque `nextToken` that resumes a read of `query_id`'s results after `rows` rows.
pub fn encode_telemetry_query_row_page_token(query_id: &str, rows: u64) -> String {
    super::encode_page_token(&telemetry_query_row_page_scope(query_id), rows)
}

/// Read a result-row `nextToken` back, or `None` when it is not one this service minted for a
/// read of `query_id`'s results — a token of another query's results among them.
pub fn decode_telemetry_query_row_page_token(query_id: &str, token: &str) -> Option<u64> {
    super::decode_page_token(&telemetry_query_row_page_scope(query_id), token)
}

#[cfg(test)]
mod tests;
