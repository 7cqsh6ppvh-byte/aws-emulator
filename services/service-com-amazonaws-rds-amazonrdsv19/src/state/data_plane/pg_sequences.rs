// SPDX-License-Identifier: CC0-1.0

//! The SEQUENCE objects of a PostgreSQL database: the generators `CREATE SEQUENCE` defines,
//! the counters a `SERIAL` column is backed by, and the functions that draw from them.
//!
//! A PostgreSQL sequence is "a special single-row table" whose value a client draws with
//! `nextval('<name>')` — "advance the sequence object to its next value and return that value"
//! — and reads back with `currval` and `lastval`. It is how a PostgreSQL schema generates
//! keys: `CREATE SEQUENCE s START 100 INCREMENT 10` hands out 100, 110, …, and a `SERIAL`
//! column is "a notational convenience for creating … an integer column … with its default
//! values assigned from a sequence generator" ("Numeric Types").
//!
//! The embedded engine has no such object, so the sequences are state of THIS engine, held
//! here beside its databases: one generator per (database, name), with the parameters the
//! statement declared and the last value it handed out. The functions below are registered on
//! every one of the engine's connections ([`super::sql_engine`]), so a statement that calls
//! one — in a `SELECT`, in an `INSERT`, or as the DEFAULT of a column — is planned and run by
//! the engine like any other, and the value it writes is the generator's own.
//!
//! A sequence is NOT transactional, exactly as PostgreSQL's is not: "because sequences are
//! non-transactional, changes made by `setval` are not undone if the transaction rolls back",
//! and a number `nextval` handed out is never handed out again. That is why the generators live
//! beside the databases rather than inside one.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use ::rusqlite::functions::FunctionFlags;
use ::rusqlite::types::ValueRef;
use ::rusqlite::Connection;
use ::sqlparser::tokenizer::Token;

use super::sql_engine::{EngineError, EngineErrorKind, ResultSet, ServerView};
use super::wire_session::{SessionFacts, StatementAnswer};
use super::EngineWire;

/// `nextval(<name>)`: the next value of the sequence, which it advances to.
pub const NEXTVAL_FUNCTION: &str = "nextval";

/// `currval(<name>)`: the value `nextval` most recently handed out for that sequence.
pub const CURRVAL_FUNCTION: &str = "currval";

/// `lastval()`: the value `nextval` most recently handed out, whichever sequence it was from.
pub const LASTVAL_FUNCTION: &str = "lastval";

/// `setval(<name>, <value> [, <is_called>])`: the value the sequence is set to.
pub const SETVAL_FUNCTION: &str = "setval";

/// The functions this module registers, each with how many arguments it takes (-1 for a
/// variable number).
const FUNCTIONS: [(&str, i32); 4] = [
    (NEXTVAL_FUNCTION, 1),
    (CURRVAL_FUNCTION, 1),
    (LASTVAL_FUNCTION, 0),
    (SETVAL_FUNCTION, -1),
];

/// Whether `function` is one of them, which is what admits it on the engine's connection
/// ([`super::sql_engine`]'s authorizer) and what makes it a function only a PostgreSQL
/// session has ([`super::dialect::dialect_refusal`]).
#[must_use]
pub fn is_engine_function(function: &str) -> bool {
    FUNCTIONS
        .iter()
        .any(|(known, _)| known.eq_ignore_ascii_case(function))
}

/// The type the wire reports for a column one of them produced: a sequence's value is a
/// `bigint`, which is the type PostgreSQL's own functions return.
#[must_use]
pub fn function_result_type(function: &str) -> Option<&'static str> {
    is_engine_function(function).then_some("bigint")
}

/// How many sequences one database may hold.
///
/// The emulator's own bound: a client names the sequences, so the generators one database
/// holds are bounded rather than growing with whatever a session creates. Far above the
/// generators a schema has (one per generated key) and far below where holding them matters.
const MAX_SEQUENCES_PER_DATABASE: usize = 1_024;

/// One sequence generator, with the parameters its statement declared.
///
/// Source: the `CREATE SEQUENCE` reference — `INCREMENT BY`, `MINVALUE`, `MAXVALUE`, `START
/// WITH`, `CYCLE` — and the defaults it publishes: "the default starting value is `minvalue`
/// for ascending sequences and `maxvalue` for descending ones", with the bounds of `bigint` as
/// the unstated maximum and minimum.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sequence {
    /// The name the statement created it under, as it was written.
    name: String,
    increment: i64,
    minimum: i64,
    maximum: i64,
    start: i64,
    cycle: bool,
    /// Whether this generator belongs to an IDENTITY column declared GENERATED ALWAYS, whose
    /// values are the SERVER's to assign: "the clauses `ALWAYS` and `BY DEFAULT` determine how
    /// user-supplied values are handled … in an `ALWAYS` column, a user-supplied value is only
    /// accepted if the `INSERT` statement specifies `OVERRIDING SYSTEM VALUE`" (`CREATE
    /// TABLE`), which is what [`SequenceStore::assigns_the_value_itself`] answers.
    always_the_servers: bool,
    /// The last value handed out, where one has been handed out at all: the first `nextval`
    /// answers `start`.
    last: Option<i64>,
}

impl Sequence {
    /// A sequence with every parameter at its default, ascending by one from one.
    fn ascending(name: &str) -> Self {
        Self {
            name: name.to_string(),
            increment: 1,
            minimum: 1,
            maximum: i64::MAX,
            start: 1,
            cycle: false,
            always_the_servers: false,
            last: None,
        }
    }

    /// The value a `nextval` hands out, and the generator advanced to it.
    fn advanced(&mut self) -> Result<i64, EngineError> {
        let next = match self.last {
            None => self.start,
            Some(last) => {
                let candidate = last.checked_add(self.increment);
                match candidate {
                    Some(candidate) if self.increment > 0 && candidate <= self.maximum => candidate,
                    Some(candidate) if self.increment < 0 && candidate >= self.minimum => candidate,
                    // Past the end of the range: a cycling sequence starts again at the other
                    // end, and one declared `NO CYCLE` is exhausted.
                    _ if self.cycle && self.increment > 0 => self.minimum,
                    _ if self.cycle => self.maximum,
                    _ => return Err(self.exhausted()),
                }
            }
        };
        self.last = Some(next);
        Ok(next)
    }

    /// What PostgreSQL tells a client whose sequence has run out: "reached maximum value of
    /// sequence" for an ascending one and the minimum for a descending one, each naming the
    /// bound it reached.
    fn exhausted(&self) -> EngineError {
        let message = match self.increment > 0 {
            true => format!(
                "nextval: reached maximum value of sequence \"{}\" ({})",
                self.name, self.maximum
            ),
            false => format!(
                "nextval: reached minimum value of sequence \"{}\" ({})",
                self.name, self.minimum
            ),
        };
        // `sequence_generator_limit_exceeded`.
        EngineError::new(EngineErrorKind::LimitExceeded, message).with_sqlstate("2200H")
    }
}

/// The sequences one engine's databases hold: one generator per (database, name).
///
/// Shared with the functions registered on every connection of that engine, which is how a
/// statement draws from a generator; see this module's own notes on why they live here.
#[derive(Debug, Default)]
pub struct SequenceStore {
    held: Mutex<BTreeMap<(String, String), Sequence>>,
    /// The value `nextval` most recently handed out on this engine, whichever sequence it came
    /// from, which is what `lastval()` answers.
    last: Mutex<Option<i64>>,
}

impl SequenceStore {
    /// The key one sequence is held under: the database and the name, each resolved the way
    /// the engines resolve an unquoted name.
    fn key(database: &str, name: &str) -> (String, String) {
        (
            database.to_ascii_lowercase(),
            name.trim_matches('"').to_ascii_lowercase(),
        )
    }

    /// Whether `database` holds a sequence named `name`.
    #[must_use]
    pub fn holds(&self, database: &str, name: &str) -> bool {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(&Self::key(database, name))
    }

    /// Create the sequence `sequence` in `database`, answering whether it was created — `false`
    /// for a name the database already holds one under, which is the caller's to refuse.
    fn create(&self, database: &str, sequence: Sequence) -> Result<bool, EngineError> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let key = Self::key(database, &sequence.name);
        if held.contains_key(&key) {
            return Ok(false);
        }
        if held.len() >= MAX_SEQUENCES_PER_DATABASE {
            return Err(EngineError::new(
                EngineErrorKind::LimitExceeded,
                format!(
                    "this endpoint serves at most {MAX_SEQUENCES_PER_DATABASE} sequences per \
                     database"
                ),
            ));
        }
        held.insert(key, sequence);
        Ok(true)
    }

    /// Create the sequence a column that GENERATES ITS KEY is backed by, where the database
    /// does not hold one under that name yet; see [`implicit_sequence_name`].
    ///
    /// `start` and `increment` are the generator's own parameters where the declaration names
    /// them — an identity column's `START WITH` and `INCREMENT BY` — and the sequence's
    /// defaults where it does not, which is every `SERIAL` column (the notation names no
    /// parameter of its generator).
    ///
    /// `always_the_servers` is whether the column it belongs to was declared GENERATED ALWAYS,
    /// whose values are the server's to assign ([`Self::assigns_the_value_itself`]).
    pub fn create_implicit(
        &self,
        database: &str,
        name: &str,
        start: Option<i64>,
        increment: Option<i64>,
        always_the_servers: bool,
    ) -> Result<(), EngineError> {
        let mut sequence = Sequence::ascending(name);
        sequence.always_the_servers = always_the_servers;
        if let Some(increment) = increment {
            sequence.increment = increment;
        }
        if let Some(start) = start {
            sequence.start = start;
            // "The default starting value is `minvalue` for ascending sequences": a start
            // BELOW the default minimum moves the minimum with it, so the generator can hand
            // out the value it was declared to start at.
            sequence.minimum = sequence.minimum.min(start);
            sequence.maximum = sequence.maximum.max(start);
        }
        self.create(database, sequence).map(|_| ())
    }

    /// Whether the column the sequence `name` belongs to has its values assigned by the SERVER
    /// — an IDENTITY column declared GENERATED ALWAYS — so a value the client supplies for it
    /// is not accepted ([`super::pg_identity`]).
    ///
    /// `false` for a column whose generator the database holds under another rule (a `SERIAL`
    /// column, an identity column declared BY DEFAULT) and for a name it holds no sequence
    /// under at all: neither says the server assigns that column.
    #[must_use]
    pub fn assigns_the_value_itself(&self, database: &str, name: &str) -> bool {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&Self::key(database, name))
            .is_some_and(|sequence| sequence.always_the_servers)
    }

    /// Remove the sequence `name` from `database`, answering whether it held one.
    fn remove(&self, database: &str, name: &str) -> bool {
        self.held
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&Self::key(database, name))
            .is_some()
    }

    /// Change the sequence `name` of `database` with `change`, or `Err` where it holds none.
    fn change(
        &self,
        database: &str,
        name: &str,
        change: impl FnOnce(&mut Sequence) -> Result<i64, EngineError>,
    ) -> Result<i64, EngineError> {
        let mut held = self.held.lock().unwrap_or_else(PoisonError::into_inner);
        let sequence = held
            .get_mut(&Self::key(database, name))
            .ok_or_else(|| relation_missing(name))?;
        change(sequence)
    }

    /// The next value of the sequence `name` in `database`, which it advances to.
    fn next(&self, database: &str, name: &str) -> Result<i64, EngineError> {
        let next = self.change(database, name, Sequence::advanced)?;
        *self.last.lock().unwrap_or_else(PoisonError::into_inner) = Some(next);
        Ok(next)
    }

    /// The value `nextval` most recently handed out for the sequence `name` in `database`.
    fn current(&self, database: &str, name: &str) -> Result<i64, EngineError> {
        self.change(database, name, |sequence| {
            sequence.last.ok_or_else(|| not_yet_defined(&sequence.name))
        })
    }

    /// The value `nextval` most recently handed out on this engine, whichever sequence it was.
    fn last_value(&self) -> Result<i64, EngineError> {
        self.last
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .ok_or_else(|| {
                EngineError::new(
                    EngineErrorKind::UndefinedObject,
                    "lastval is not yet defined in this session",
                )
                .with_sqlstate("55000")
            })
    }

    /// Set the sequence `name` of `database` to `value`.
    ///
    /// `is_called` is `setval`'s own third argument: with it true — the default — "the next
    /// `nextval` will advance the sequence before returning a value", so the value given is the
    /// one already handed out; with it false the next `nextval` returns exactly that value.
    fn set(
        &self,
        database: &str,
        name: &str,
        value: i64,
        is_called: bool,
    ) -> Result<i64, EngineError> {
        self.change(database, name, |sequence| {
            sequence.last = match is_called {
                true => Some(value),
                false => None,
            };
            if !is_called {
                sequence.start = value;
            }
            Ok(value)
        })
    }
}

/// What PostgreSQL tells a client that named a sequence the database does not hold: a sequence
/// is a relation, and an undefined one is reported as such.
fn relation_missing(name: &str) -> EngineError {
    EngineError::new(
        EngineErrorKind::UndefinedObject,
        format!("relation \"{}\" does not exist", name.trim_matches('"')),
    )
    .with_sqlstate("42P01")
}

/// What `currval` tells a client that has drawn no value from that sequence yet.
fn not_yet_defined(name: &str) -> EngineError {
    EngineError::new(
        EngineErrorKind::UndefinedObject,
        format!("currval of sequence \"{name}\" is not yet defined in this session"),
    )
    // `object_not_in_prerequisite_state`.
    .with_sqlstate("55000")
}

/// The name of the sequence a `SERIAL` column is backed by: "`<table>_<column>_seq`", which is
/// the name PostgreSQL's own `serial` expansion gives it.
#[must_use]
pub fn implicit_sequence_name(table: &str, column: &str) -> String {
    format!("{table}_{column}_seq")
}

/// Register the sequence functions on `conn`, each drawing from the generators of the engine
/// the statement is running on ([`ServerView::sequences`]) and from the database it is running
/// in ([`ServerView::database`]).
pub fn register_sequence_functions(
    conn: &Connection,
    view: &Arc<Mutex<ServerView>>,
) -> Result<(), EngineError> {
    /// The generators and the database one call draws from, or the refusal a call made outside
    /// any engine answers with.
    fn drawing_from(
        view: &Arc<Mutex<ServerView>>,
    ) -> Result<(Arc<SequenceStore>, String), ::rusqlite::Error> {
        let view = view.lock().unwrap_or_else(PoisonError::into_inner);
        match (&view.sequences, view.database.clone()) {
            (Some(sequences), database) => Ok((Arc::clone(sequences), database)),
            (None, _) => Err(::rusqlite::Error::UserFunctionError(
                "the sequences of this database are not reachable".into(),
            )),
        }
    }

    /// The sequence's own name, as the argument names it.
    fn named(value: ValueRef<'_>) -> Result<String, ::rusqlite::Error> {
        match value {
            ValueRef::Text(bytes) | ValueRef::Blob(bytes) => {
                Ok(String::from_utf8_lossy(bytes).into_owned())
            }
            _ => Err(::rusqlite::Error::UserFunctionError(
                "the sequence is named by its own text".into(),
            )),
        }
    }

    /// The engine's own form of a refusal, carrying the sentence the client reads.
    fn failed(error: EngineError) -> ::rusqlite::Error {
        ::rusqlite::Error::UserFunctionError(error.message.into())
    }

    let advancing = Arc::clone(view);
    conn.create_scalar_function(
        NEXTVAL_FUNCTION,
        1,
        // Flagged INNOCUOUS, which is what lets a COLUMN DEFAULT draw from a sequence: the
        // engine's connections run with its untrusted-schema setting on
        // ([`super::sql_engine`]), under which only a function marked so may be named in a
        // schema structure — and a draw reaches nothing outside this engine's own generators,
        // which is where the value it hands back comes from.
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_INNOCUOUS,
        move |context| {
            let (sequences, database) = drawing_from(&advancing)?;
            let name = named(context.get_raw(0))?;
            sequences.next(&database, &name).map_err(failed)
        },
    )
    .map_err(unavailable)?;

    let reading = Arc::clone(view);
    conn.create_scalar_function(
        CURRVAL_FUNCTION,
        1,
        FunctionFlags::SQLITE_UTF8,
        move |context| {
            let (sequences, database) = drawing_from(&reading)?;
            let name = named(context.get_raw(0))?;
            sequences.current(&database, &name).map_err(failed)
        },
    )
    .map_err(unavailable)?;

    let latest = Arc::clone(view);
    conn.create_scalar_function(LASTVAL_FUNCTION, 0, FunctionFlags::SQLITE_UTF8, move |_| {
        let (sequences, _) = drawing_from(&latest)?;
        sequences.last_value().map_err(failed)
    })
    .map_err(unavailable)?;

    let setting = Arc::clone(view);
    conn.create_scalar_function(
        SETVAL_FUNCTION,
        -1,
        FunctionFlags::SQLITE_UTF8,
        move |context| {
            if !matches!(context.len(), 2 | 3) {
                return Err(::rusqlite::Error::UserFunctionError(
                    "setval takes a sequence and a value, and whether that value counts as \
                     already handed out"
                        .into(),
                ));
            }
            let (sequences, database) = drawing_from(&setting)?;
            let name = named(context.get_raw(0))?;
            let value = context.get::<i64>(1)?;
            let is_called = context.len() < 3 || context.get::<i64>(2)? != 0;
            sequences
                .set(&database, &name, value, is_called)
                .map_err(failed)
        },
    )
    .map_err(unavailable)?;
    Ok(())
}

/// Serve the SEQUENCE statements of a PostgreSQL server: the generators a client creates,
/// changes and drops, which are objects of this engine rather than rows of one of its tables.
///
/// `None` means the statement is not one of them, and is the engine's to run.
pub fn sequence_statement(
    database: &super::sql_engine::InstanceDatabase,
    facts: &SessionFacts,
    words: &[String],
    tokens: &[Token],
) -> Result<Option<StatementAnswer>, EngineError> {
    if facts.wire != EngineWire::Postgres {
        return Ok(None);
    }
    let verb = words.first().map(String::as_str).unwrap_or_default();
    if words.get(1).map(String::as_str) != Some("SEQUENCE") {
        return Ok(None);
    }
    if !matches!(verb, "CREATE" | "ALTER" | "DROP") {
        return Ok(None);
    }
    let statement = parsed(tokens);
    let [name, ..] = statement.names.as_slice() else {
        return Err(EngineError::new(
            EngineErrorKind::Syntax,
            format!("syntax error at or near \"{verb} SEQUENCE\""),
        ));
    };
    let sequences = database.sequences();
    let tag = format!("{verb} SEQUENCE");
    match verb {
        "CREATE" => {
            let mut sequence = Sequence::ascending(name);
            statement.declared(&mut sequence);
            if !sequences.create(&facts.database, sequence)? {
                if statement.if_not_exists {
                    return Ok(Some(StatementAnswer::new(tag, ResultSet::default())));
                }
                return Err(EngineError::new(
                    EngineErrorKind::DuplicateObject,
                    format!("relation \"{name}\" already exists"),
                )
                .with_sqlstate("42P07"));
            }
        }
        "ALTER" => {
            if !sequences.holds(&facts.database, name) {
                if statement.if_exists {
                    return Ok(Some(StatementAnswer::new(tag, ResultSet::default())));
                }
                return Err(sequence_missing(name));
            }
            sequences.change(&facts.database, name, |sequence| {
                statement.declared(sequence);
                // `RESTART [WITH <value>]`: "the sequence will be restarted at its original
                // start value" unless the statement names another, and the next `nextval`
                // answers that value.
                if statement.restart {
                    if let Some(restart) = statement.restart_with {
                        sequence.start = restart;
                    }
                    sequence.last = None;
                }
                Ok(0)
            })?;
        }
        _ => {
            for name in &statement.names {
                if !sequences.remove(&facts.database, name) && !statement.if_exists {
                    return Err(sequence_missing(name));
                }
            }
        }
    }
    Ok(Some(StatementAnswer::new(tag, ResultSet::default())))
}

/// What PostgreSQL tells a client whose statement names a sequence the database has not got.
fn sequence_missing(name: &str) -> EngineError {
    EngineError::new(
        EngineErrorKind::UndefinedObject,
        format!("sequence \"{name}\" does not exist"),
    )
    .with_sqlstate("42P01")
}

/// What a `CREATE`/`ALTER`/`DROP SEQUENCE` names.
#[derive(Debug, Default)]
struct SequenceStatement {
    /// The sequences it names, in the order it named them.
    names: Vec<String>,
    increment: Option<i64>,
    minimum: Option<i64>,
    maximum: Option<i64>,
    start: Option<i64>,
    cycle: Option<bool>,
    restart: bool,
    restart_with: Option<i64>,
    if_not_exists: bool,
    if_exists: bool,
}

impl SequenceStatement {
    /// Write what this statement DECLARED onto `sequence`, leaving every parameter it did not
    /// name as it was.
    ///
    /// The order follows `CREATE SEQUENCE`'s own defaults: the bounds of the type where the
    /// statement named none, and a start value of `minvalue` for an ascending sequence and
    /// `maxvalue` for a descending one.
    fn declared(&self, sequence: &mut Sequence) {
        if let Some(increment) = self.increment.filter(|increment| *increment != 0) {
            sequence.increment = increment;
            let descending = increment < 0;
            sequence.minimum = match descending {
                true => i64::MIN,
                false => 1,
            };
            sequence.maximum = match descending {
                true => -1,
                false => i64::MAX,
            };
            sequence.start = match descending {
                true => sequence.maximum,
                false => sequence.minimum,
            };
        }
        if let Some(minimum) = self.minimum {
            sequence.minimum = minimum;
            if sequence.increment > 0 {
                sequence.start = minimum;
            }
        }
        if let Some(maximum) = self.maximum {
            sequence.maximum = maximum;
            if sequence.increment < 0 {
                sequence.start = maximum;
            }
        }
        if let Some(start) = self.start {
            sequence.start = start;
        }
        if let Some(cycle) = self.cycle {
            sequence.cycle = cycle;
        }
    }
}

/// Read a `CREATE`/`ALTER`/`DROP SEQUENCE`: the sequences it names and the parameters it
/// declares.
///
/// The parameters are the ones `CREATE SEQUENCE` publishes, each written as its keyword and a
/// number (`INCREMENT [BY] <n>`, `START [WITH] <n>`, `MINVALUE <n>`, `MAXVALUE <n>`,
/// `RESTART [WITH <n>]`, `CYCLE` / `NO CYCLE`); the words a statement may carry that this
/// server has no state behind (`CACHE`, `AS <type>`, `OWNED BY`) name nothing here.
fn parsed(tokens: &[Token]) -> SequenceStatement {
    /// The keywords that are the statement's own rather than a sequence's name.
    const KEYWORDS: [&str; 20] = [
        "CREATE", "ALTER", "DROP", "SEQUENCE", "IF", "NOT", "EXISTS", "TEMPORARY", "TEMP",
        "UNLOGGED", "INCREMENT", "BY", "MINVALUE", "MAXVALUE", "START", "WITH", "RESTART",
        "CYCLE", "CASCADE", "RESTRICT",
    ];

    let mut statement = SequenceStatement::default();
    let mut naming: Option<&'static str> = None;
    let mut negated = false;
    let mut no = false;
    let mut after_create = false;
    for token in tokens.iter().filter(|token| !matches!(token, Token::Whitespace(_))) {
        // A number is the value of whichever parameter is waiting for one.
        if let Token::Number(written, _) = token {
            let value = written.parse::<i64>().ok().map(|value| match negated {
                true => -value,
                false => value,
            });
            negated = false;
            match (naming.take(), value) {
                (Some("INCREMENT"), value) => statement.increment = value,
                (Some("MINVALUE"), value) => statement.minimum = value,
                (Some("MAXVALUE"), value) => statement.maximum = value,
                (Some("START"), value) => statement.start = value,
                (Some("RESTART"), value) => statement.restart_with = value,
                _ => {}
            }
            continue;
        }
        if matches!(token, Token::Minus) {
            negated = true;
            continue;
        }
        let keyword = match token {
            Token::Word(word) if word.quote_style.is_none() => {
                Some(word.value.to_ascii_uppercase())
            }
            _ => None,
        };
        match keyword.as_deref() {
            Some("CREATE" | "ALTER" | "DROP") => after_create = true,
            Some("NOT") => no = true,
            Some("EXISTS") => {
                if no {
                    statement.if_not_exists = true;
                } else {
                    statement.if_exists = true;
                }
                no = false;
            }
            Some("NO") => no = true,
            Some("CYCLE") => {
                statement.cycle = Some(!no);
                no = false;
            }
            Some("INCREMENT") => naming = Some("INCREMENT"),
            Some("MINVALUE") => {
                naming = Some("MINVALUE");
                if no {
                    statement.minimum = None;
                    naming = None;
                    no = false;
                }
            }
            Some("MAXVALUE") => {
                naming = Some("MAXVALUE");
                if no {
                    statement.maximum = None;
                    naming = None;
                    no = false;
                }
            }
            Some("START") => naming = Some("START"),
            Some("RESTART") => {
                statement.restart = true;
                naming = Some("RESTART");
            }
            Some(word) if KEYWORDS.contains(&word) => {}
            _ => {
                // Anything else after the leading verb is a name the statement names: the
                // sequence itself, or another one of a `DROP` naming several.
                if after_create && naming.is_none() {
                    if let Some(name) = sequence_name(token) {
                        statement.names.push(name);
                    }
                }
            }
        }
    }
    statement
}

/// The name a token names a sequence by, unqualified: the schema a client may write in front
/// of it is the one schema this server's objects live in.
fn sequence_name(token: &Token) -> Option<String> {
    let written = match token {
        Token::Word(word) => word.value.clone(),
        Token::SingleQuotedString(value) | Token::DoubleQuotedString(value) => value.clone(),
        _ => return None,
    };
    let unqualified = written
        .rsplit('.')
        .next()
        .unwrap_or(&written)
        .trim_matches('"')
        .to_string();
    (!unqualified.is_empty()).then_some(unqualified)
}

/// What a connection the engine will not register a function on is reported as.
fn unavailable(error: ::rusqlite::Error) -> EngineError {
    EngineError::new(EngineErrorKind::Internal, error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ::sqlparser::dialect::PostgreSqlDialect;
    use ::sqlparser::tokenizer::Tokenizer;

    /// The sequence a `CREATE SEQUENCE` declares, read as the wire reads the statement.
    fn created(sql: &str) -> Sequence {
        let tokens = Tokenizer::new(&PostgreSqlDialect {}, sql)
            .tokenize()
            .expect("the statement tokenizes");
        let statement = parsed(&tokens);
        let name = statement
            .names
            .first()
            .cloned()
            .expect("the statement names its sequence");
        let mut sequence = Sequence::ascending(&name);
        statement.declared(&mut sequence);
        sequence
    }

    /// The values a sequence hands out, `count` of them.
    fn drawn(sequence: &mut Sequence, count: usize) -> Vec<Result<i64, String>> {
        (0..count)
            .map(|_| sequence.advanced().map_err(|error| error.message))
            .collect()
    }

    /// RULE: a sequence hands out its start value first and then advances by its increment,
    /// each parameter taken from the statement that declared it and the rest from the
    /// defaults `CREATE SEQUENCE` publishes.
    ///
    /// The rows span what the rule generalises over: which parameters the statement names, the
    /// two spellings of each, an ascending and a descending sequence, and a sequence declared
    /// with no parameters at all.
    #[test]
    fn a_sequence_hands_out_its_start_value_and_then_advances_by_its_increment() {
        let rows: &[(&str, &str, Vec<i64>)] = &[
            (
                "a start and an increment",
                "CREATE SEQUENCE s START 100 INCREMENT 10",
                vec![100, 110, 120],
            ),
            (
                "the same, written with the optional words",
                "CREATE SEQUENCE s INCREMENT BY 10 START WITH 100",
                vec![100, 110, 120],
            ),
            ("no parameters at all", "CREATE SEQUENCE s", vec![1, 2, 3]),
            (
                "a minimum value, which an ascending sequence starts at",
                "CREATE SEQUENCE s MINVALUE 5",
                vec![5, 6, 7],
            ),
            (
                "a descending sequence, which starts at its maximum",
                "CREATE SEQUENCE s INCREMENT -1 MAXVALUE -2",
                vec![-2, -3, -4],
            ),
            (
                "a qualified name",
                "CREATE SEQUENCE public.s START 7",
                vec![7, 8, 9],
            ),
        ];
        for (case, sql, expected) in rows {
            let mut sequence = created(sql);
            let drawn: Vec<i64> = drawn(&mut sequence, expected.len())
                .into_iter()
                .map(|value| value.unwrap_or_else(|error| panic!("case {case:?}: {error}")))
                .collect();
            assert_eq!(
                drawn, *expected,
                "case {case:?}: expected {expected:?}, got {drawn:?}"
            );
        }
    }

    /// RULE: a sequence that reaches the end of its range is exhausted, naming the bound it
    /// reached — unless it was declared to cycle, in which case it starts again at the other
    /// end.
    #[test]
    fn a_sequence_at_the_end_of_its_range_is_exhausted_unless_it_cycles() {
        let mut bounded = created("CREATE SEQUENCE s START 1 MAXVALUE 2");
        let exhausting = drawn(&mut bounded, 3);
        assert_eq!(
            exhausting[..2],
            [Ok(1), Ok(2)],
            "the values inside the range are handed out, got {exhausting:?}"
        );
        let refusal = exhausting[2]
            .clone()
            .expect_err("the sequence is exhausted");
        assert_eq!(
            refusal, "nextval: reached maximum value of sequence \"s\" (2)",
            "expected the exhausted sentence, got {refusal:?}"
        );
        let mut cycling = created("CREATE SEQUENCE s START 1 MAXVALUE 2 CYCLE");
        let cycled = drawn(&mut cycling, 3);
        assert_eq!(
            cycled,
            [Ok(1), Ok(2), Ok(1)],
            "a cycling sequence starts again at its minimum, got {cycled:?}"
        );
    }

    /// RULE: a sequence belongs to its own database and name, so two databases can hold a
    /// sequence of the same name and the values one hands out never come from the other.
    #[test]
    fn a_sequence_belongs_to_its_own_database_and_name() {
        let store = SequenceStore::default();
        for database in ["appdb", "otherdb"] {
            store
                .create(database, Sequence::ascending("shared"))
                .expect("the sequence is created");
        }
        assert_eq!(
            store.next("appdb", "shared").ok(),
            Some(1),
            "the first value of one database's sequence"
        );
        assert_eq!(
            store.next("appdb", "shared").ok(),
            Some(2),
            "and the second"
        );
        assert_eq!(
            store.next("otherdb", "shared").ok(),
            Some(1),
            "the other database's sequence of the same name is its own"
        );
        // A name resolved the way the engines resolve one, and a name the database has not got.
        assert_eq!(
            store.next("APPDB", "SHARED").ok(),
            Some(3),
            "a name is resolved ignoring case"
        );
        let refusal = store
            .next("appdb", "missing")
            .expect_err("the database holds no such sequence");
        assert_eq!(
            refusal.message, "relation \"missing\" does not exist",
            "expected the undefined-relation sentence, got {refusal:?}"
        );
    }

    /// RULE: `currval` answers the value `nextval` most recently handed out for that sequence,
    /// and is not defined before one has been; `setval` moves the generator, and what the next
    /// `nextval` answers follows from whether that value counts as already handed out.
    #[test]
    fn currval_and_setval_follow_the_values_handed_out() {
        let store = SequenceStore::default();
        store
            .create("appdb", Sequence::ascending("s"))
            .expect("the sequence is created");
        let refusal = store
            .current("appdb", "s")
            .expect_err("no value has been drawn yet");
        assert_eq!(
            refusal.message, "currval of sequence \"s\" is not yet defined in this session",
            "expected the undefined-currval sentence, got {refusal:?}"
        );
        assert_eq!(store.next("appdb", "s").ok(), Some(1), "the first value");
        assert_eq!(
            store.current("appdb", "s").ok(),
            Some(1),
            "currval is the value handed out"
        );
        assert_eq!(store.last_value().ok(), Some(1), "and so is lastval");
        // `setval(s, 10)`: the value counts as handed out, so the next value is past it.
        store
            .set("appdb", "s", 10, true)
            .expect("the sequence is set");
        assert_eq!(store.next("appdb", "s").ok(), Some(11), "the value after it");
        // `setval(s, 20, false)`: the next value is exactly the one set.
        store
            .set("appdb", "s", 20, false)
            .expect("the sequence is set");
        assert_eq!(store.next("appdb", "s").ok(), Some(20), "the value itself");
    }

    /// RULE: the sequence a `SERIAL` column is backed by is named after the table and the
    /// column, which is the name PostgreSQL's own expansion gives it.
    #[test]
    fn an_implicit_sequence_is_named_after_its_table_and_column() {
        for (case, table, column, expected) in [
            ("a plain column", "docs", "id", "docs_id_seq"),
            ("another column of it", "docs", "version", "docs_version_seq"),
            ("a table with an underscore", "s2r_keys", "id", "s2r_keys_id_seq"),
        ] {
            let actual = implicit_sequence_name(table, column);
            assert_eq!(
                actual, expected,
                "case {case:?}: expected {expected:?}, got {actual:?}"
            );
        }
    }
}
