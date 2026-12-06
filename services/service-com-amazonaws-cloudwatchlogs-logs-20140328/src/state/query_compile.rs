// SPDX-License-Identifier: CC0-1.0

//! Compiling a CloudWatch Logs Insights QL query string, which is what decides whether
//! `StartQuery` accepts one or refuses it with `MalformedQueryException` ("The query string
//! is not valid. Details about this error are displayed in a QueryCompileError object").
//!
//! A query is a PIPELINE: commands separated by `|`, each reading the records the previous
//! one produced. This module parses that pipeline far enough to answer the one question the
//! API asks of it — does the query compile? — and to say WHERE it stopped when it does not,
//! which is the `QueryCompileError$location` the error carries.
//!
//! What it judges, and nothing else:
//!
//! * the pipeline's shape: a query with no command at all, a stage that is empty, or a `|`
//!   followed by a word that is no command of the language ([`COMMANDS`]), is not a query;
//! * the command of each stage: it has to be one of the commands the query language defines;
//! * the operand of each stage: a command the language writes with one
//!   ([`COMMANDS_TAKING_AN_OPERAND`]) is not a command without it, so a query that ends — or
//!   reaches the next stage separator — before the operand it owes does not compile;
//! * the regular expression a `parse` or `filter` command carries: it is parsed in the form
//!   the compiler reads it in ([`regex_diagnostic`]), so an expression that is not a regular
//!   expression at all — an unclosed group, a dangling quantifier — is refused with the
//!   compile failure of that expression;
//! * the ephemeral fields the pipeline defines: a command may not DEFINE a field name an
//!   earlier command of the same pipeline already defined — with an `as` clause, with a named
//!   capture group of a `parse` expression, or by naming it as an item of a `fields`
//!   projection, which declares the fields of the records that stage produces — because the
//!   two definitions would name one field. A command that merely READS a field (`display`,
//!   `stats`, `sort`, `filter`, `dedup`) declares nothing;
//! * the functions each stage CALLS, which have to be functions the language defines, each
//!   given the number of arguments it takes ([`functions`]);
//! * a `limit` command's count, which is a positive integer — written on its own, or after the
//!   `any` keyword that asks for that many of the matching records rather than for the first
//!   that many of an order;
//! * the clause an `unnest` command puts one element of its list under, which that command
//!   requires (`unnest <listField> into <target>`);
//! * the operand of a `filterIndex` command, which compares a field a log group indexes with a
//!   value and so is no place for a function call;
//! * the commands the language writes with no operand at all
//!   ([`COMMANDS_TAKING_NO_OPERAND`]), which act on the records the stage before them produced:
//!   a stage that writes anything after such a command word is a stage the parser cannot read,
//!   so it stops at the first symbol of that text;
//! * where an `anomaly` command stands, which is after the `pattern` command whose clusters it
//!   reports the anomalous ones among;
//! * the lookup table each `lookup` command reads, which that command's first argument names
//!   and which the caller resolves against the account's lookup tables
//!   ([`CompiledQuery::lookup_tables`]).
//!
//! It judges nothing about the DATA: which fields a record carries, and whether a filter
//! expression selects anything, are questions about log events rather than about the query
//! string.
//!
//! WHAT BOUNDS IT: the only input is the query string, which the model constrains to
//! `@length(0..10000)` (`QueryString`) and the request walk refuses outside that before any
//! handler runs — so every scan here is linear or near-linear in at most ten thousand
//! characters, with no recursion anywhere and no state that outlives one call. The one thing
//! a query could otherwise grow without a bound of its own is the regular expression it
//! carries, which is PARSED — never built into a matcher here, and never run over any data —
//! under the parser's own nest limit ([`regex_diagnostic`]).
//!
//! [`COMMANDS`] is the closed set of commands the query language defines today. A query
//! using a command the language adds later is refused here until that command is added to
//! that one list — which is the deliberate trade: a word that is no command is the most
//! common malformed query there is, and refusing it is what `MalformedQueryException` is for.

use std::collections::BTreeSet;

/// The functions a query may call, and finding a call to one the language does not define.
mod functions;

/// The form the compiler reads a regular-expression literal in, and the compile failure of one
/// that is not a regular expression.
mod regex_diagnostic;

/// Why a query string does not compile, and where in the string the compiler stopped.
///
/// The offsets are CHARACTER offsets into the query string, which is what
/// `QueryCompileErrorLocation`'s `startCharOffset` / `endCharOffset` carry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryCompileFailure {
    /// What is wrong, as the compile error reports it.
    pub message: String,
    /// The sentence the REFUSAL states, for a fault that is not a symbol the compiler stopped
    /// on: a semantic fault — a call to a function the language does not define — parses
    /// fine, so naming an unexpected symbol would misreport which rule the query broke.
    /// `None` for a syntax fault, which the caller states as the symbol it stopped at and
    /// where that symbol sits.
    pub refusal: Option<String>,
    /// The first character of the text at fault.
    pub start_char_offset: usize,
    /// One past its last character.
    pub end_char_offset: usize,
}

/// One stage of a compiled pipeline: the command it runs and the text it runs it over.
///
/// The commands of a pipeline decide whether a query COMPILES, which is all `StartQuery`
/// asks; running one also needs the arguments each command was given, so a stage carries
/// both and whoever EXECUTES the pipeline reads it here rather than splitting the query
/// string a second time.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompiledStage {
    /// The stage's command, lowercased — one of [`COMMANDS`] for a query that compiled.
    pub command: String,
    /// Everything after the command, exactly as the query string wrote it.
    pub arguments: String,
}

/// What a query string compiled to: the facts `StartQuery` needs about an accepted query.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CompiledQuery {
    /// The command of each stage of the pipeline, in order, lowercased.
    pub commands: Vec<String>,
    /// The same stages, each with the arguments its command was given, for a caller that
    /// RUNS the pipeline rather than only accepting it.
    pub stages: Vec<CompiledStage>,
    /// The ephemeral fields the pipeline defines, in no particular order.
    pub defined_fields: BTreeSet<String>,
    /// The lookup tables the pipeline's `lookup` commands read, each named once and in the
    /// order the pipeline names them. The query string says only which table a stage reads;
    /// whether the account HOLDS that table is a question about state, so the caller resolves
    /// these names against the stored lookup tables.
    pub lookup_tables: Vec<String>,
}

impl CompiledQuery {
    /// Whether the query reports the ANOMALOUS patterns of its window, which is what the
    /// `anomaly` command does — so the window it is asked over is judged against the log data
    /// the groups hold for it, the anomalous patterns of a window being the ones that stand out
    /// against the window's own history.
    pub fn detects_anomalies(&self) -> bool {
        self.commands.iter().any(|command| command == ANOMALY)
    }
}

/// The commands the query language defines, each spelled as a query spells it.
///
/// SOURCE from `StartQuery`'s own documentation ("the queryString must include a SOURCE
/// command to select log groups for the query"); the rest from the CloudWatch Logs Insights
/// query syntax `StartQuery` refers to ("For more information, see CloudWatch Logs Insights
/// Query Syntax"), which defines the query commands `display`, `fields`, `filter`,
/// `filterIndex`, `stats`, `sort`, `limit`, `parse`, `pattern`, `anomaly`, `diff`, `dedup`,
/// `unmask` and `unnest`.
pub const COMMANDS: [&str; 16] = [
    SOURCE, "display", "fields", "filter", FILTER_INDEX, "stats", "sort", "limit", "parse",
    PATTERN, ANOMALY, DIFF, "dedup", "unmask", LOOKUP, UNNEST,
];

/// The command that selects the log groups a query reads, as `StartQuery` spells it.
pub const SOURCE: &str = "source";

/// The command that creates ephemeral fields from a regular expression or a glob pattern.
const PARSE: &str = "parse";

/// The command that selects records, which can match them against a regular expression
/// (`filter @message like /pattern/`).
const FILTER: &str = "filter";

/// The command that selects records on a field a log group INDEXES, which it compares with a
/// value or with a list of values (`filterIndex <field> = <value>`, `filterIndex <field> in
/// [<value>, …]`). Lowercased, the way a command is matched.
const FILTER_INDEX: &str = "filterindex";

/// The command that gets specific fields, or defines a new ephemeral field.
const FIELDS: &str = "fields";

/// The command that clusters the records by the shape of a field's text.
const PATTERN: &str = "pattern";

/// The command that reports the anomalous patterns of the query's window, which reads the
/// clusters a `pattern` command produced.
const ANOMALY: &str = "anomaly";

/// The text an `anomaly` command standing before the `pattern` command it reads is refused
/// with, after the prefix every compile failure of this service opens with
/// ([`COMPILE_ERROR_PREFIX`]): WHAT failed to compile, then the rule it broke. Fixed text — it
/// names neither the stage's place in the pipeline nor anything else of the query.
const ANOMALY_AFTER_PATTERN_MESSAGE: &str =
    "Anomaly compilation Failed : Anomaly operation has to be used after Pattern";

/// The command that compares the stage's records with the records of the previous period,
/// which the query syntax writes on its own.
const DIFF: &str = "diff";

/// The commands the language writes with NO operand at all, each spelled as [`COMMANDS`]
/// spells it.
///
/// Source: the CloudWatch Logs Insights query syntax `StartQuery` refers to, the same document
/// [`COMMANDS`] is read off, which writes each of these as the command word ALONE — `anomaly`
/// reports the anomalous ones among the clusters the stage before it produced, and `diff`
/// compares the stage's records with the previous period's. Each acts on the records it is
/// handed, so there is nothing for a caller to write after the word and the grammar admits
/// nothing there ([`extra_operand_failure`]).
const COMMANDS_TAKING_NO_OPERAND: [&str; 2] = [ANOMALY, DIFF];

/// The command that emits one record per element of a list field, under the name its `into`
/// clause gives that element (`unnest <listField> into <target>`).
const UNNEST: &str = "unnest";

/// The keyword that names the field one element of an unnested list is put under.
const INTO: &str = "into";

/// The keyword a row bound may be written with, which asks for that many matching records
/// rather than the first that many of an order (`limit any <n>`).
const ANY: &str = "any";

/// The command that bounds how many records the pipeline returns.
const LIMIT: &str = "limit";

/// The command that enriches each record of the pipeline from a lookup table — the reference
/// data `CreateLookupTable` uploads — by joining the table's rows on a key of the record:
/// `lookup <lookupTableName> <keyField>[ AS <tableKeyField>] [OUTPUT <tableField>[ AS
/// <newField>], …]`.
const LOOKUP: &str = "lookup";

/// The keyword that opens the list of lookup-table columns a `lookup` command joins onto each
/// record.
const OUTPUT: &str = "output";

/// The keyword that names the field a command's expression is assigned to.
const AS: &str = "as";

/// One stage of the pipeline: its text and where that text starts.
#[derive(Debug, Clone)]
struct Stage {
    text: String,
    start_char_offset: usize,
}

/// Compile `query`, answering what it compiled to or why it does not compile.
///
/// This is the whole of the `MalformedQueryException` decision for a Logs Insights QL query
/// string: a query this answers `Ok` for is accepted, and one it answers `Err` for is
/// refused with the failure's message and location in the `QueryCompileError`.
///
/// The compiler reads the WHOLE pipeline: a stage it cannot read does not stop it, because it
/// resynchronises at the stage separator that closes that stage and reads the stages after it
/// too. What a refusal states is therefore the LAST fault it found, so a query broken in more
/// than one place is reported at the last of them — recorded behaviour, and the reason a
/// refusal points a caller at the end of its pipeline rather than at the first stage it has
/// already read past. A stage that does not compile contributes no command and no field to
/// what the pipeline carries, so the stages after it are read as continuing the pipeline the
/// readable stages built.
pub fn compile(query: &str) -> Result<CompiledQuery, QueryCompileFailure> {
    let stages = split_pipeline(query);
    if stages.is_empty() {
        return Err(QueryCompileFailure {
            message: "The query string is empty.".to_string(),
            refusal: None,
            start_char_offset: 0,
            end_char_offset: query.chars().count(),
        });
    }
    let mut compiled = CompiledQuery::default();
    let mut last_failure: Option<QueryCompileFailure> = None;
    for stage in &stages {
        if let Err(failure) = compile_stage(&mut compiled, query, stage) {
            last_failure = Some(failure);
        }
    }
    match last_failure {
        Some(failure) => Err(failure),
        None => Ok(compiled),
    }
}

/// Read ONE stage of the pipeline into `compiled`, or answer why that stage does not compile.
///
/// Every rule this module judges a stage by is here; which stage's fault a refusal STATES is
/// [`compile`]'s, the stages being read one after another.
fn compile_stage(
    compiled: &mut CompiledQuery,
    query: &str,
    stage: &Stage,
) -> Result<(), QueryCompileFailure> {
    {
        let trimmed = stage.text.trim();
        if trimmed.is_empty() {
            // A stage with no command in it is the compiler running out of input where a
            // command was required, so it stopped at the END of what it had read: the
            // location is the zero-width position there rather than the blank run it
            // scanned, which is what lets the refusal name the end of the query as the
            // symbol it stopped on.
            let at = stage.start_char_offset + stage.text.chars().count();
            return Err(QueryCompileFailure {
                message: "The query has an empty command.".to_string(),
                refusal: None,
                start_char_offset: at,
                end_char_offset: at,
            });
        }
        let command_offset = stage.start_char_offset + leading_blank_chars(&stage.text);
        let command: String = trimmed
            .chars()
            .take_while(|character| !character.is_whitespace())
            .collect();
        let lowercased = command.to_lowercase();
        let arguments = &trimmed[command.len()..];
        let arguments_offset = command_offset + command.chars().count();
        if !COMMANDS.contains(&lowercased.as_str()) {
            // A query is a PIPELINE of commands, and a stage whose word is no command of the
            // language is a stage the compiler cannot read. It reads ON from the separator all
            // the same, and this stage may hold separators the split never cut at — a `|`
            // followed by another word that is no command either, or by nothing at all — so
            // the fault STATED is the last of them and the command word only when it is the
            // last fault the stage holds ([`unseparated_command`], [`compile`]).
            return Err(unseparated_command(arguments, arguments_offset).unwrap_or(
                QueryCompileFailure {
                    message: format!("The command {command} is not a valid query command."),
                    refusal: None,
                    start_char_offset: command_offset,
                    end_char_offset: command_offset + command.chars().count(),
                },
            ));
        }
        // A `|` left INSIDE a stage separates this command from a word that is no command of
        // the query language — the split above only separates stages at a command — so the
        // word after it is what the query got wrong.
        if let Some(failure) = unseparated_command(arguments, arguments_offset) {
            return Err(failure);
        }
        // A command of the language is the command WORD plus what it acts on, so a stage
        // holding the word alone is a command the query never finished writing: the compiler
        // stops where the operand was owed ([`missing_operand_failure`]) rather than accepting
        // a stage that commands nothing.
        if COMMANDS_TAKING_AN_OPERAND.contains(&lowercased.as_str()) && arguments.trim().is_empty()
        {
            // The command is named as the QUERY spells it, the way the unknown-command
            // failure above names the word it stopped on.
            return Err(missing_operand_failure(query, &command, arguments_offset));
        }
        // A command the language writes on its own takes nothing after the word, so a stage
        // that wrote something there is a stage the parser cannot read: it stops at the first
        // symbol of that text ([`extra_operand_failure`]). This is a SYNTAX fault and is
        // judged before any rule about where the command may stand, which is a question about
        // a stage the parser did read.
        if COMMANDS_TAKING_NO_OPERAND.contains(&lowercased.as_str()) {
            if let Some(failure) = extra_operand_failure(&command, arguments, arguments_offset) {
                return Err(failure);
            }
        }
        if lowercased == PARSE || lowercased == FILTER {
            check_regex_pattern(&lowercased, arguments, arguments_offset)?;
        }
        if lowercased == LIMIT {
            check_limit_count(arguments, arguments_offset)?;
        }
        // A `filterIndex` command selects on a field an index is kept over, so its operand
        // compares that field with a VALUE: a call computes a value per record, which no index
        // holds, so the command cannot be answered from one and the query does not compile.
        if lowercased == FILTER_INDEX {
            functions::index_filter_call(arguments, arguments_offset)?;
        }
        // An `unnest` command names the field whose list it walks AND the field one element is
        // put under, so a stage that never wrote the `into` clause is a command the query did
        // not finish writing — the compiler stops where that clause was owed.
        if lowercased == UNNEST {
            unnest_target(query, arguments, arguments_offset)?;
        }
        // `anomaly` reports the anomalous ones AMONG THE PATTERNS of the window, so it reads
        // the clusters the `pattern` command before it produced: it is a command OVER those
        // clusters, so the stage it follows has to be that command — after anything else, and
        // with no such command in the pipeline at all, there are no clusters in hand for it to
        // report the anomalous ones among, and the command does not compile.
        if lowercased == ANOMALY
            && compiled.commands.last().map(String::as_str) != Some(PATTERN)
        {
            // Such a query PARSES: `anomaly` is a command of the language and the word is a
            // legal command word where it stands, so the diagnostic is the COMPILE FAILURE of
            // that command rather than a symbol the parser stopped on — the form this service
            // states a compile failure in ([`COMPILE_ERROR_PREFIX`]): what failed to compile,
            // then the rule it broke. The location is the clause at fault, which is the
            // command word: this command acts on the records the stage before it produced and
            // carries no operand.
            let (start_char_offset, end_char_offset) =
                (command_offset, command_offset + command.chars().count());
            return Err(QueryCompileFailure {
                message: ANOMALY_AFTER_PATTERN_MESSAGE.to_string(),
                refusal: Some(format!("{COMPILE_ERROR_PREFIX}{ANOMALY_AFTER_PATTERN_MESSAGE}")),
                start_char_offset,
                end_char_offset,
            });
        }
        // A `lookup` command reads one lookup table, which its first argument names. The name
        // is collected here and resolved against state by the caller, so a table this
        // account does hold makes the query a query of it.
        if lowercased == LOOKUP {
            let table = lookup_table_name(arguments, arguments_offset)?;
            if !compiled.lookup_tables.contains(&table) {
                compiled.lookup_tables.push(table);
            }
        }
        // The whole COMMAND, as a span: the command word through the last character of what
        // it acts on. It is the clause a compile failure about the command itself points at
        // ([`already_defined_failure`], a call given arguments its function does not take).
        let clause = (command_offset, command_offset + trimmed.chars().count());
        // Every function a stage calls has to be one the language defines and has to be given
        // the arguments that function takes: a call to a name it defines none for computes
        // nothing, and neither does one handed a number of arguments its function does not
        // take, so the query cannot be compiled. The `SOURCE`
        // command is not read for calls — the `logGroups(…)` inside it SELECTS log groups and
        // is no function of the query language.
        if lowercased != SOURCE {
            if let Some(failure) =
                functions::function_call_failure(&lowercased, arguments, arguments_offset, clause)
            {
                return Err(failure);
            }
        }
        // A `fields` command DECLARES the fields of the records its stage produces, so an item
        // of its projection that names an EPHEMERAL field an earlier command of the pipeline
        // created declares that one field a second time. The fields of the log events
        // themselves are not declared by naming them: only a name the pipeline itself created
        // is already defined.
        for field in projected_fields(&lowercased, arguments) {
            if compiled.defined_fields.contains(&field) {
                return Err(already_defined_failure(&field, clause));
            }
        }
        // A command DEFINES an ephemeral field by naming it in an `as` clause, or with a named
        // capture group of a `parse` expression — and a field an earlier command of the same
        // pipeline already defined cannot be defined again, because the two definitions would
        // name one field. A command that only READS a field (`display`, `stats`, `sort`,
        // `filter`, `dedup`) reads the one the pipeline already carries and declares nothing.
        for field in defined_fields(&lowercased, arguments) {
            if !compiled.defined_fields.insert(field.clone()) {
                return Err(already_defined_failure(&field, clause));
            }
        }
        compiled.stages.push(CompiledStage {
            command: lowercased.clone(),
            arguments: arguments.to_string(),
        });
        compiled.commands.push(lowercased);
    }
    Ok(())
}

/// The commands that take an OPERAND, each spelled as [`COMMANDS`] spells it.
///
/// Source: the CloudWatch Logs Insights query syntax `StartQuery` refers to, the same
/// document [`COMMANDS`] is read off — which writes each of these as the command word
/// followed by what it acts on: the log groups `SOURCE` selects, the fields `display`,
/// `fields` and `dedup` name, the expression `filter` selects records by, the aggregation
/// `stats` computes, the field `sort` orders by, the pattern `parse` extracts with, the field
/// `pattern` clusters, the field `unmask` reveals, the indexed comparison `filterIndex`
/// selects by and the list field `unnest` walks. None of those operands is optional, so
/// a stage holding one of these words alone commands nothing.
///
/// Four commands of [`COMMANDS`] are deliberately absent: `diff` and `anomaly`, which that
/// syntax writes on their own (`diff` compares the stage's records with the previous period
/// and `anomaly` reads the patterns the stage before it produced), and `limit` and `lookup`,
/// whose own required argument is judged by the check that reads it ([`check_limit_count`],
/// [`lookup_table_name`]) and reported in the terms that check states.
const COMMANDS_TAKING_AN_OPERAND: [&str; 12] = [
    SOURCE,
    "display",
    FIELDS,
    FILTER,
    FILTER_INDEX,
    "stats",
    "sort",
    PARSE,
    PATTERN,
    "dedup",
    "unmask",
    UNNEST,
];

/// The failure a command whose operand the query never wrote is refused with: the compiler
/// stopped where that operand was owed, which is `at`.
///
/// What stands at `at` decides the span. When nothing but blank space follows it in the whole
/// query, the compiler ran out of INPUT: the span is the zero-width position at the END of the
/// query string, which is what names the end of the query as the symbol it stopped on — the
/// convention the empty-stage branch of [`compile`] reports an exhausted query with, so one
/// query that ends early and another that ends early further along are placed the same way,
/// each at its own end. When a symbol DOES stand there — the `|` opening the next stage of a
/// pipeline whose earlier command is the incomplete one — that symbol is what the query got
/// wrong, so the span covers it, and ONE token of it: a token is a run of word characters
/// ([`is_word_character`]), and any other character is a token of its own, so a separator
/// written against the next command (`fields |sort x`) is named as the one character it is.
fn missing_operand_failure(query: &str, command: &str, at: usize) -> QueryCompileFailure {
    let message = format!("The {command} command requires an argument.");
    let characters: Vec<char> = query.chars().collect();
    let mut index = at.min(characters.len());
    while characters
        .get(index)
        .is_some_and(|character| character.is_whitespace())
    {
        index += 1;
    }
    let symbol: String = match characters.get(index) {
        None => String::new(),
        Some(first) if !is_word_character(*first) => first.to_string(),
        Some(_) => characters[index..]
            .iter()
            .take_while(|character| is_word_character(**character))
            .collect(),
    };
    if symbol.is_empty() {
        return QueryCompileFailure {
            message,
            refusal: None,
            start_char_offset: characters.len(),
            end_char_offset: characters.len(),
        };
    }
    QueryCompileFailure {
        message,
        refusal: None,
        start_char_offset: index,
        end_char_offset: index + symbol.chars().count(),
    }
}

/// The failure a command the language writes with NO operand is refused with when a stage
/// wrote one all the same — `None` for a stage that wrote nothing after the command word,
/// which is every stage of such a command that compiles.
///
/// The command word itself is a legal command word where it stands, so the compiler reads it
/// and stops at the first SYMBOL after it: the grammar admits only the end of the query or the
/// separator opening the next stage there, and a separator is never left inside a stage
/// ([`split_pipeline`]). A symbol is one token — a run of the characters a NAME is written from
/// ([`is_name_character`], which is what a command word is read by too, [`command_follows`]) or
/// any other character on its own, so the sigil opening a field reference is named as the one
/// character it is. The span is that symbol, which is what the refusal names and places.
fn extra_operand_failure(
    command: &str,
    arguments: &str,
    arguments_offset: usize,
) -> Option<QueryCompileFailure> {
    let characters: Vec<char> = arguments.chars().collect();
    let at = characters
        .iter()
        .position(|character| !character.is_whitespace())?;
    let symbol: usize = if is_name_character(characters[at]) {
        characters[at..]
            .iter()
            .take_while(|character| is_name_character(**character))
            .count()
    } else {
        1
    };
    Some(QueryCompileFailure {
        // The command is named as the QUERY spells it, the way every other failure about a
        // command of this module names the word it stopped on.
        message: format!("The {command} command takes no argument."),
        refusal: None,
        start_char_offset: arguments_offset + at,
        end_char_offset: arguments_offset + at + symbol,
    })
}

/// Whether `character` is part of a NAME of the query language — a command word, a bare field
/// name — rather than a token of its own. The sigil a system field's name opens with is not one
/// of them, which is how a command word is read ([`command_follows`], [`split_stages`]).
fn is_name_character(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

/// Whether `character` is part of a WORD of the query language — a command, a field name, a
/// number — rather than a token of its own. The word characters are the ones a field name is
/// written from ([`is_field_name`]), so a name and the command before it tokenize alike.
fn is_word_character(character: char) -> bool {
    character.is_alphanumeric() || matches!(character, '@' | '_' | '.')
}

/// How many characters of leading blank space `text` opens with.
fn leading_blank_chars(text: &str) -> usize {
    text.chars()
        .take_while(|character| character.is_whitespace())
        .count()
}

/// Split `query` into its pipeline stages.
///
/// A pipeline stage BEGINS with a command, so a `|` separates two stages exactly when a
/// command follows it. Every other `|` belongs to the command it sits inside — the
/// alternation of a regular expression (`filter @message like /WARN|ERROR/`) is written with
/// one, and so is a quoted string — and is left where it is. A `|` that is followed by a word
/// which is no command of the language is then the query's own mistake, reported by
/// [`unseparated_command`] against the stage it was left in.
fn split_pipeline(query: &str) -> Vec<Stage> {
    split_pipeline_of(query, &COMMANDS)
}

/// [`split_pipeline`] over the command vocabulary `commands`, which is what a pipeline's
/// stage separators are recognised by. The Logs Insights QL commands are [`COMMANDS`];
/// another pipelined query language passes its own.
fn split_pipeline_of(query: &str, commands: &[&str]) -> Vec<Stage> {
    let characters: Vec<char> = query.chars().collect();
    let mut stages: Vec<Stage> = Vec::new();
    let mut current = String::new();
    let mut stage_start = 0usize;
    let mut index = 0usize;
    while index < characters.len() {
        let character = characters[index];
        // A quoted string travels whole: a `|` inside one is part of the string, and so is a
        // word that looks like a command.
        if character == '"' || character == '\'' {
            let (literal, next) = scan_quoted(&characters, index, character);
            current.push_str(&literal);
            index = next;
            continue;
        }
        // A regular-expression literal travels whole too, and the quotes INSIDE one are
        // characters of the expression rather than string delimiters — a pattern that matches
        // quoted text (`/"tag": "(?<tg>[^"]+)"/`) carries an odd number of them, so reading
        // them as a string would leave one open and swallow every separator after it, and a
        // `|` inside one is the expression's own alternation rather than a stage separator. A
        // `/` opens a literal exactly where the command carrying it writes its pattern
        // ([`opens_a_pattern`], the same places [`command_regex_literals`] reads one), so a `/`
        // the query means as DIVISION opens none and cannot pair with a `/` standing later in
        // the stage.
        if character == REGEX_DELIMITER && opens_a_pattern(&current) {
            if let Some(close) = closing_slash(&characters, index) {
                current.extend(characters[index..=close].iter());
                index = close + 1;
                continue;
            }
        }
        if character == '|' && command_follows(&characters, index + 1, commands) {
            stages.push(Stage {
                text: current.clone(),
                start_char_offset: stage_start,
            });
            current.clear();
            stage_start = index + 1;
            index += 1;
            continue;
        }
        current.push(character);
        index += 1;
    }
    stages.push(Stage {
        text: current,
        start_char_offset: stage_start,
    });
    // A query of nothing but blank space holds no command at all, which the caller reports.
    if stages.len() == 1 && stages[0].text.trim().is_empty() {
        return Vec::new();
    }
    stages
}

/// Whether a regular-expression literal opens at the END of `stage_so_far` — the text of the
/// stage read up to the `/` in question.
///
/// Each command that carries a pattern writes it in ONE place, which is the same place
/// [`command_regex_literals`] reads one from, so the splitter and the per-stage reader cannot
/// disagree about what is a pattern:
///
/// * `parse <field> <pattern>` — the pattern is the command's second operand, so a literal
///   opens where the command word and the field have been read and nothing else has;
/// * `filter <expression>` — an expression matches against a pattern with one of the match
///   operators the query language defines, so a literal opens right after `like` or `=~`.
///
/// Everywhere else a `/` is the division operator (`filter (duration/1000) > 1`), which opens
/// no literal at all.
fn opens_a_pattern(stage_so_far: &str) -> bool {
    let mut words = stage_so_far.split_whitespace();
    let Some(command) = words.next().map(str::to_lowercase) else {
        return false;
    };
    if command == PARSE {
        // The field has been read, and the pattern is what follows it.
        return words.next().is_some()
            && words.next().is_none()
            && stage_so_far.ends_with(char::is_whitespace);
    }
    if command != FILTER {
        return false;
    }
    let before = stage_so_far.trim_end();
    before.ends_with(MATCH_OPERATOR)
        || before
            .rsplit(char::is_whitespace)
            .next()
            .is_some_and(|word| word.eq_ignore_ascii_case(LIKE))
}

/// The match operator written as a symbol, which a pattern may follow with no space.
const MATCH_OPERATOR: &str = "=~";

/// Whether a command of the language begins at `from`, after any blank space: the test a `|`
/// is a stage separator by.
fn command_follows(characters: &[char], from: usize, commands: &[&str]) -> bool {
    let mut index = from;
    while characters.get(index).is_some_and(|character| character.is_whitespace()) {
        index += 1;
    }
    let word: String = characters[index.min(characters.len())..]
        .iter()
        .take_while(|character| character.is_alphanumeric() || **character == '_')
        .collect();
    commands.contains(&word.to_lowercase().as_str())
}

/// The stages of a pipelined query written in the command vocabulary `commands`, each as
/// the command it names and the arguments it was given — with nothing judged about either.
///
/// This is the reading an EXECUTOR needs for a query language whose syntax this service does
/// not compile (the OpenSearch languages `StartQuery` also accepts, whose pipelines are
/// separated by `|` the same way), so one splitter serves every pipeline and a `|` inside a
/// quoted string or a regular-expression literal stays where it is in all of them.
///
/// A stage's command is a WORD, so it ends at the first character that is not part of one:
/// `source=logGroups(…)` names the command `source` and is given the rest, whatever
/// whitespace the query string left around the `=`. The command is lowercased, because a
/// command names itself however it is cased; the arguments are handed on EXACTLY as written,
/// because they carry names and values whose case is their own.
pub fn split_stages(query: &str, commands: &[&str]) -> Vec<CompiledStage> {
    split_pipeline_of(query, commands)
        .into_iter()
        .filter_map(|stage| {
            let trimmed = stage.text.trim().to_string();
            if trimmed.is_empty() {
                return None;
            }
            let command: String = trimmed
                .chars()
                .take_while(|character| character.is_alphanumeric() || *character == '_')
                .collect();
            let arguments: String = trimmed.chars().skip(command.chars().count()).collect();
            Some(CompiledStage {
                command: command.to_lowercase(),
                arguments,
            })
        })
        .collect()
}

/// The LAST fault a stage still holds after a `|` the split never cut at: the word that
/// follows such a separator when it is no command of the language — the only way a `|`
/// survives [`split_pipeline`] — or the end of the query when nothing follows it.
///
/// A stage may hold several of them, and the compiler reads on from each separator, so what it
/// answers is the last fault the stage holds and not the first ([`compile`]).
fn unseparated_command(arguments: &str, arguments_offset: usize) -> Option<QueryCompileFailure> {
    let characters: Vec<char> = arguments.chars().collect();
    let end_of_arguments = arguments_offset + characters.len();
    let mut last: Option<QueryCompileFailure> = None;
    let mut read = 0usize;
    loop {
        let Some((_, word_at, word)) = unseparated_pipe(&characters, arguments_offset, read)
        else {
            return last;
        };
        let (start, end) = if word.is_empty() {
            // Nothing follows the separator: the compiler ran out of input where a command was
            // required, so it stopped at the end of what it had read (see the empty-stage
            // branch of `compile`).
            (end_of_arguments, end_of_arguments)
        } else {
            (word_at, word_at + word.chars().count())
        };
        last = Some(QueryCompileFailure {
            message: if word.is_empty() {
                "The query has an empty command.".to_string()
            } else {
                format!("The command {word} is not a valid query command.")
            },
            refusal: None,
            start_char_offset: start,
            end_char_offset: end,
        });
        if word.is_empty() {
            // The stage ended there, so it holds no later separator to read on to.
            return last;
        }
        read = end.saturating_sub(arguments_offset);
    }
}

/// The first `|` AT OR AFTER the character `from` of `characters` that separates no stage — its
/// character offset, the offset of the word that follows it and that word — or `None` when the
/// stage holds no such separator from there on.
///
/// The offsets are absolute, counted from `arguments_offset`; `characters` is the stage's
/// argument text, read once by the caller so a stage holding several separators is scanned once
/// over ([`unseparated_command`]). The word is empty when nothing but blank space follows the
/// separator.
///
/// A `|` inside a regular-expression literal is part of that expression, so the scan skips a
/// `/…/` literal; a `/` with no closing `/` in the same stage is a division operator rather
/// than the start of one. So is a `|` inside a quoted string.
fn unseparated_pipe(
    characters: &[char],
    arguments_offset: usize,
    from: usize,
) -> Option<(usize, usize, String)> {
    let mut index = from;
    while index < characters.len() {
        let character = characters[index];
        if character == '"' || character == '\'' {
            let (literal, next) = scan_quoted(characters, index, character);
            let _ = literal;
            index = next;
            continue;
        }
        if character == '/' {
            if let Some(close) = closing_slash(characters, index) {
                index = close + 1;
                continue;
            }
        }
        if character == '|' {
            // `||` is the OR operator of the query language's expressions, not a stage
            // separator, so a pair of them is read past rather than blamed as a command.
            if characters.get(index + 1) == Some(&'|') {
                index += 2;
                continue;
            }
            let mut after = index + 1;
            while characters
                .get(after)
                .is_some_and(|character| character.is_whitespace())
            {
                after += 1;
            }
            let word: String = characters[after.min(characters.len())..]
                .iter()
                .take_while(|character| !character.is_whitespace())
                .collect();
            return Some((
                arguments_offset + index,
                arguments_offset + after,
                word,
            ));
        }
        index += 1;
    }
    None
}

/// The index of the `/` that closes the literal opening at `open`, or `None` when nothing in
/// the same text closes it.
fn closing_slash(characters: &[char], open: usize) -> Option<usize> {
    let mut index = open + 1;
    while index < characters.len() {
        match characters[index] {
            '\\' => index += 2,
            '/' => return Some(index),
            _ => index += 1,
        }
    }
    None
}

/// Scan the quoted string that opens at `start`, answering its text (delimiters included) and
/// the index just past it. A string nothing closes runs to the end of the query, which is
/// where the command carrying it is judged.
fn scan_quoted(characters: &[char], start: usize, delimiter: char) -> (String, usize) {
    let mut literal = String::from(delimiter);
    let mut index = start + 1;
    while index < characters.len() {
        let character = characters[index];
        literal.push(character);
        // An escaped delimiter is part of the string, so the escape and what follows it are
        // taken together.
        if character == '\\' {
            if let Some(escaped) = characters.get(index + 1) {
                literal.push(*escaped);
                index += 2;
                continue;
            }
        }
        if character == delimiter {
            return (literal, index + 1);
        }
        index += 1;
    }
    (literal, characters.len())
}

/// Check the regular expression a command carries: an expression has to be an expression.
///
/// The expression is compiled with the `regex` crate, so a literal that is not an expression
/// at all — an unclosed group, a dangling quantifier — is refused where it stands. A
/// construct that engine does not IMPLEMENT (a look-around, say) is not evidence that the
/// query is malformed, so it is accepted: this judges the expression's syntax, not the
/// feature set of one engine.
///
/// A `parse` command's pattern is required, so an UNCLOSED literal there is still its
/// pattern and is judged as one; in any other command a `/` that nothing closes is a division
/// operator rather than the start of an expression.
fn check_regex_pattern(
    command: &str,
    arguments: &str,
    arguments_offset: usize,
) -> Result<(), QueryCompileFailure> {
    for literal in command_regex_literals(command, arguments, arguments_offset) {
        if !literal.closed && command != PARSE {
            continue;
        }
        check_one_regex_literal(&literal)?;
    }
    Ok(())
}

/// Check one regular-expression literal.
///
/// A literal that is not a regular expression at all is refused with the COMPILE FAILURE of
/// the expression ([`regex_diagnostic`]) rather than as a symbol the parser stopped on: the
/// literal parses as the literal it is, and what is wrong is inside it — which construct
/// broke, and at which index of the expression the compiler stopped, is the only thing that
/// tells the author where to look.
fn check_one_regex_literal(literal: &RegexLiteral) -> Result<(), QueryCompileFailure> {
    let Some(invalid) = regex_diagnostic::invalid_expression(&literal.pattern) else {
        return Ok(());
    };
    // The text at fault is the literal and the slashes that delimit it: two of them for a
    // literal a `/` closed, one for a literal that runs to the end of the command.
    let slashes = if literal.closed { 2 } else { 1 };
    let detail = invalid.diagnostic();
    Err(QueryCompileFailure {
        refusal: Some(format!("{COMPILE_ERROR_PREFIX}{detail}")),
        message: detail,
        start_char_offset: literal.offset,
        end_char_offset: literal.offset + literal.pattern.chars().count() + slashes,
    })
}

/// The fixed text a refusal for a query the compiler could not build opens with.
pub const COMPILE_ERROR_PREFIX: &str = "Compile Error - ";

/// The WHOLE sentence a compile failure CloudWatch Logs states no diagnosis of its own for is
/// refused with: the query did not compile, and the refusal explains nothing further.
///
/// A fault the service DOES diagnose states its own sentence, which opens with
/// [`COMPILE_ERROR_PREFIX`] and then names what failed to compile and the rule it broke. Where
/// the service states no such sentence, the message is this fixed text alone: it names nothing
/// of the query, so a client reads the same text for every fault of that kind rather than an
/// explanation this emulator would be alone in wording.
pub const QUERY_NOT_COMPILED_MESSAGE: &str = "Query cannot be compiled";

/// A regular-expression literal a command carries.
struct RegexLiteral {
    /// The expression itself, without its slashes.
    pattern: String,
    /// The character offset of its opening slash.
    offset: usize,
    /// Whether a `/` closed it.
    closed: bool,
}

/// The regular-expression literals `command`'s arguments carry, read WHERE that command
/// writes one — so a `/` the command means as division is never read as the start of a
/// pattern.
///
/// Each command that carries a pattern writes it in one place:
///
/// * `parse <field> <pattern>` — the pattern is the command's second operand, so a literal
///   opens at the first character after the field when that character is the delimiter;
/// * `filter <expression>` — an expression matches against a pattern with one of the match
///   operators the query language defines (`like`, `not like`, `=~`), so a literal opens
///   immediately after one of those operators. Everywhere else in an expression a `/` is the
///   division operator (`filter (duration/1000) > (other/1000)`), which is arithmetic rather
///   than a pattern.
fn command_regex_literals(
    command: &str,
    arguments: &str,
    arguments_offset: usize,
) -> Vec<RegexLiteral> {
    let characters: Vec<char> = arguments.chars().collect();
    let operand_starts: Vec<usize> = if command == PARSE {
        // Past the blanks, past the field, past the blanks after it.
        let mut at = skip_blanks(&characters, 0);
        while characters
            .get(at)
            .is_some_and(|character| !character.is_whitespace())
        {
            at += 1;
        }
        vec![skip_blanks(&characters, at)]
    } else {
        match_operator_ends(&characters)
            .into_iter()
            .map(|at| skip_blanks(&characters, at))
            .collect()
    };
    operand_starts
        .into_iter()
        .filter(|at| characters.get(*at) == Some(&REGEX_DELIMITER))
        .filter_map(|at| {
            let operand: String = characters[at..].iter().collect();
            regex_literal(&operand, arguments_offset + at)
        })
        .collect()
}

/// The character a regular-expression literal opens and closes with.
const REGEX_DELIMITER: char = '/';

/// The first character at or after `from` in `characters` that is not blank.
fn skip_blanks(characters: &[char], from: usize) -> usize {
    let mut at = from.min(characters.len());
    while characters
        .get(at)
        .is_some_and(|character| character.is_whitespace())
    {
        at += 1;
    }
    at
}

/// One past the last character of each MATCH operator in `characters` — the places a pattern
/// can open at in an expression.
fn match_operator_ends(characters: &[char]) -> Vec<usize> {
    let mut ends: Vec<usize> = Vec::new();
    let mut index = 0usize;
    while index < characters.len() {
        // `=~`, written as two characters.
        if characters[index] == '=' && characters.get(index + 1) == Some(&'~') {
            ends.push(index + 2);
            index += 2;
            continue;
        }
        if !is_word_character(characters[index]) {
            index += 1;
            continue;
        }
        let start = index;
        while index < characters.len() && is_word_character(characters[index]) {
            index += 1;
        }
        let word: String = characters[start..index].iter().collect();
        // `like` and `not like` both match against the pattern that FOLLOWS the word `like`.
        if word.eq_ignore_ascii_case(LIKE) {
            ends.push(index);
        }
    }
    ends
}

/// The match operator written as a word, which `not` may precede.
const LIKE: &str = "like";

/// The regular-expression literal inside `arguments`, or `None` when the command carries
/// none — a glob pattern in quotes, or no pattern at all.
fn regex_literal(arguments: &str, arguments_offset: usize) -> Option<RegexLiteral> {
    let characters: Vec<char> = arguments.chars().collect();
    let open = characters.iter().position(|character| *character == '/')?;
    let mut pattern = String::new();
    let mut index = open + 1;
    while index < characters.len() {
        let character = characters[index];
        if character == '\\' {
            if let Some(escaped) = characters.get(index + 1) {
                pattern.push(character);
                pattern.push(*escaped);
                index += 2;
                continue;
            }
        }
        if character == '/' {
            return Some(RegexLiteral {
                pattern,
                offset: arguments_offset + open,
                closed: true,
            });
        }
        pattern.push(character);
        index += 1;
    }
    Some(RegexLiteral {
        pattern,
        offset: arguments_offset + open,
        closed: false,
    })
}

/// The lookup table a `lookup` command reads: its first argument, which the command requires
/// (`lookup <lookupTableName> <keyField> …`), so a `lookup` naming none is not a `lookup`.
///
/// A name may be written quoted, which the quotes are not part of.
fn lookup_table_name(
    arguments: &str,
    arguments_offset: usize,
) -> Result<String, QueryCompileFailure> {
    let missing = || QueryCompileFailure {
        message: "The lookup command must name a lookup table.".to_string(),
        refusal: None,
        start_char_offset: arguments_offset,
        end_char_offset: arguments_offset + arguments.chars().count(),
    };
    let token = tokens(arguments).into_iter().next().ok_or_else(missing)?;
    let name = token
        .text
        .trim_matches(|character| matches!(character, '"' | '\'' | ','));
    if name.is_empty() {
        return Err(missing());
    }
    Ok(name.to_string())
}

/// The text of a `lookup` command's `OUTPUT` list, or `None` when the command carries no
/// `OUTPUT` clause — which is optional, a `lookup` without one joining every column of the
/// table.
fn output_clause(arguments: &str) -> Option<String> {
    let keyword = tokens(arguments)
        .into_iter()
        .find(|token| token.text.to_lowercase() == OUTPUT)?;
    let after = keyword.offset + keyword.text.chars().count();
    Some(arguments.chars().skip(after).collect())
}

/// Check a `limit` command's count: "limit — Specify the number of log events returned", so
/// the argument is one positive integer and nothing else.
///
/// The count may be preceded by `any`, which asks for that many of the MATCHING records
/// rather than for the first that many of an order (`limit any <n>`): the keyword says which
/// records the bound takes, and the bound itself is still one positive integer.
fn check_limit_count(
    arguments: &str,
    arguments_offset: usize,
) -> Result<(), QueryCompileFailure> {
    let trimmed = arguments.trim();
    let offset = arguments_offset + leading_blank_chars(arguments);
    let (counted, counted_offset) = match unordered_limit(trimmed) {
        Some((count, after)) => (count, offset + after),
        None => (trimmed, offset),
    };
    let valid = counted.parse::<u64>().is_ok_and(|count| count > 0);
    if valid {
        return Ok(());
    }
    Err(QueryCompileFailure {
        message: format!("The limit {counted} is not a positive number of log events."),
        refusal: None,
        start_char_offset: counted_offset,
        end_char_offset: counted_offset + counted.chars().count(),
    })
}

/// The count of a `limit any <n>` command and how far into `arguments` it starts, or `None`
/// when the arguments do not open with that keyword — a bound written as a count alone.
///
/// The keyword is a WORD of the command, so `anything` is no such keyword and the whole token
/// is judged as the count it is not.
pub fn unordered_limit(arguments: &str) -> Option<(&str, usize)> {
    let trimmed = arguments.trim_start();
    let leading = arguments.chars().count() - trimmed.chars().count();
    let keyword: String = trimmed
        .chars()
        .take_while(|character| !character.is_whitespace())
        .collect();
    if !keyword.eq_ignore_ascii_case(ANY) {
        return None;
    }
    let rest = &trimmed[keyword.len()..];
    let count = rest.trim_start();
    let before_count = rest.chars().count() - count.chars().count();
    Some((
        count.trim_end(),
        leading + keyword.chars().count() + before_count,
    ))
}

/// The field an `unnest` command puts one element of its list under: the name its `into`
/// clause gives it, which the command requires (`unnest <listField> into <target>`).
///
/// A stage that wrote no such clause — or wrote the keyword and no name after it — is a
/// command the query did not finish writing, so the compiler stops where the clause was owed
/// ([`missing_operand_failure`]), the way it stops on any other operand a command still owes.
fn unnest_target(
    query: &str,
    arguments: &str,
    arguments_offset: usize,
) -> Result<String, QueryCompileFailure> {
    let read = tokens(arguments);
    let keyword = read
        .iter()
        .position(|token| token.text.eq_ignore_ascii_case(INTO));
    let owed = |at: usize| missing_operand_failure(query, UNNEST, at);
    let Some(keyword) = keyword else {
        // The clause was owed at the end of what the stage wrote.
        return Err(owed(arguments_offset + arguments.chars().count()));
    };
    let target = read
        .get(keyword + 1)
        .map(|token| trimmed_name(&token.text))
        .filter(|name| is_field_name(name))
        .ok_or_else(|| {
            let after = read[keyword].offset + read[keyword].text.chars().count();
            owed(arguments_offset + after)
        })?;
    Ok(target)
}

/// The list field an `unnest` command walks and the field one element of it is put under, for
/// a caller that RUNS the command — `None` for a stage that names neither, which the compiler
/// has already refused ([`unnest_target`]).
pub fn unnest_clause(arguments: &str) -> Option<(String, String)> {
    let read = tokens(arguments);
    let keyword = read
        .iter()
        .position(|token| token.text.eq_ignore_ascii_case(INTO))?;
    let list = read
        .first()
        .filter(|_| keyword > 0)
        .map(|token| trimmed_name(&token.text))
        .filter(|name| !name.is_empty())?;
    let target = read
        .get(keyword + 1)
        .map(|token| trimmed_name(&token.text))
        .filter(|name| is_field_name(name))?;
    Some((list, target))
}

/// The field an `unnest` command's `into` clause names, as the one-item list of what the
/// stage defines.
fn unnest_into_name(arguments: &str) -> Vec<String> {
    unnest_clause(arguments)
        .map(|(_, target)| vec![target])
        .unwrap_or_default()
}

/// A name as the query string wrote it, without the quoting that lets a field name carry
/// characters a bare name may not.
fn trimmed_name(text: &str) -> String {
    text.trim_matches(|character| matches!(character, '`' | '"' | '\'' | ','))
        .to_string()
}

/// The ephemeral fields the stage DEFINES.
///
/// A field is defined by an `as <name>` clause — which `fields`, `parse`, `stats` and
/// `pattern` all take — by the `into` clause of an `unnest`, which names the field one element
/// of its list is put under, and by a named capture group of a `parse` command's regular
/// expression, which is how that command names the fields it extracts.
///
/// How many names ONE `as` clause defines depends on the command. A glob `parse` extracts
/// several fields with one pattern and names them in a comma-separated list (`parse @message
/// "* *" as a, b`), so every name of that list is defined. Every other command takes a LIST
/// OF ITEMS, each item an expression with an `as` clause of its own (`fields duration / 1000
/// as seconds, svc`), so a comma there ends the clause and starts the next item — the names
/// after the first are the items they belong to, which the stage reads rather than defines.
fn defined_fields(command: &str, arguments: &str) -> Vec<String> {
    let mut defined: Vec<String> = Vec::new();
    if command == PARSE {
        for literal in command_regex_literals(PARSE, arguments, 0) {
            defined.extend(capture_group_names(&literal.pattern));
        }
    }
    // A `lookup` command's two halves name different things. Before `OUTPUT` an `as` clause
    // renames the record's key to a COLUMN OF THE TABLE, which defines no field of the
    // pipeline; inside the `OUTPUT` list an `as` clause does name a new ephemeral field. The
    // columns the `OUTPUT` list itself names are the table's own, joined onto each record, so
    // a pipeline that already names one of them is not defining it twice.
    if command == LOOKUP {
        if let Some(output) = output_clause(arguments) {
            defined.extend(item_alias_names(&output));
        }
        return defined;
    }
    if command == PARSE {
        // The glob form's one clause names every field the pattern extracts.
        defined.extend(alias_names(arguments));
        return defined;
    }
    // An `unnest` command defines the ONE field its `into` clause names, which the records it
    // emits carry one element of the list under. The clause is required, so a stage reaching
    // here has it ([`unnest_target`]).
    if command == UNNEST {
        defined.extend(unnest_into_name(arguments));
        return defined;
    }
    defined.extend(item_alias_names(arguments));
    defined
}

/// The failure a query that names one ephemeral field twice over is refused with: the RULE it
/// broke, the field's name, and the span of the CLAUSE that declares it a second time — the
/// command word through the last character of what that command acts on.
///
/// Such a query PARSES: the duplicated name is a legal name where it stands. Naming a symbol
/// the compiler stopped on would point the author at a legal token and state no rule at all, so
/// the diagnostic states the rule and then the span, in the punctuation this service's compile
/// diagnostics state one with: the clause's FIRST and LAST character, so the pair spans exactly
/// the characters the clause occupies. The modelled detail carries the same place in the
/// structure the model declares for it (`QueryCompileError$location`), where the second offset
/// is one PAST the last character, the way every compile failure of this service reports one.
fn already_defined_failure(field: &str, clause: (usize, usize)) -> QueryCompileFailure {
    let (start_char_offset, end_char_offset) = clause;
    QueryCompileFailure {
        message: format!("{EPHEMERAL_FIELD_DEFINED_PREFIX}{field}"),
        refusal: Some(format!(
            "{EPHEMERAL_FIELD_DEFINED_PREFIX}{field} ([{start_char_offset},{}])",
            end_char_offset.saturating_sub(1)
        )),
        start_char_offset,
        end_char_offset,
    }
}

/// The fixed text such a refusal opens with, the name the pipeline already carries following
/// it.
const EPHEMERAL_FIELD_DEFINED_PREFIX: &str = "Ephemeral field is already defined: ";

/// The fields a stage DECLARES by projecting them.
///
/// Only `fields` declares its projection: it "retrieves the specified fields from log events
/// for display", so each item of its comma-separated list is a field of the records that stage
/// produces. An item is a declaration only where it is a BARE NAME — an item that COMPUTES a
/// value declares the name its own `as` clause gives it ([`defined_fields`]) and reads
/// whatever fields its expression names.
fn projected_fields(command: &str, arguments: &str) -> Vec<String> {
    if command != FIELDS {
        return Vec::new();
    }
    let mut projected: Vec<String> = Vec::new();
    let mut item = String::new();
    for character in arguments.chars() {
        if character == ',' {
            push_projected_item(&mut projected, &item);
            item.clear();
            continue;
        }
        item.push(character);
    }
    push_projected_item(&mut projected, &item);
    projected
}

/// Add `item` to `projected` when it is one bare field name.
fn push_projected_item(projected: &mut Vec<String>, item: &str) {
    let name = item.trim();
    if is_field_name(name) {
        projected.push(name.to_string());
    }
}

/// The named capture groups of `literal`.
///
/// A named group is written `(?<name>` — the form `StartQuery`'s own `parse` examples use —
/// or `(?P<name>`, the form the Python flavour spells the same group with; a group with no
/// name defines no field.
fn capture_group_names(literal: &str) -> Vec<String> {
    let characters: Vec<char> = literal.chars().collect();
    let mut names: Vec<String> = Vec::new();
    let mut index = 0usize;
    while index < characters.len() {
        if characters[index] == '\\' {
            index += 2;
            continue;
        }
        // The group opens with `(?` and then either `<` or `P<`, so the name starts two or
        // three characters past the parenthesis.
        let opens_group = characters[index] == '(' && characters.get(index + 1) == Some(&'?');
        let name_at = if !opens_group {
            None
        } else if characters.get(index + 2) == Some(&'<') {
            Some(index + 3)
        } else if characters.get(index + 2) == Some(&'P')
            && characters.get(index + 3) == Some(&'<')
        {
            Some(index + 4)
        } else {
            None
        };
        let Some(name_at) = name_at else {
            index += 1;
            continue;
        };
        let name: String = characters[name_at.min(characters.len())..]
            .iter()
            .take_while(|character| **character != '>')
            .collect();
        if !name.is_empty() {
            names.push(name.clone());
        }
        index = name_at + name.chars().count();
    }
    names
}

/// The names the `as` clauses of `arguments` assign to.
///
/// One clause may name several fields, as a glob `parse` does (`parse @message "* *" as a,
/// b`), so the names of a comma-separated list are all defined by it.
fn alias_names(arguments: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let mut after_as = false;
    for token in tokens(arguments) {
        if token.text.to_lowercase() == AS {
            after_as = true;
            continue;
        }
        if !after_as {
            continue;
        }
        // The list ends at the first token that is not a field name or a separator.
        let name = token.text.trim_matches(',');
        if name.is_empty() {
            continue;
        }
        if is_field_name(name) {
            names.push(name.to_string());
        }
        // A token that does not end in a comma ends the list it belongs to.
        if !token.text.ends_with(',') {
            after_as = false;
        }
    }
    names
}

/// The name each `as` clause of a LIST OF ITEMS assigns to.
///
/// One `as` clause of such a list names ONE field — the item it belongs to is one expression
/// under one name — so the clause ends at its name and whatever follows the comma after it
/// belongs to the next item (`fields duration / 1000 as seconds, svc` defines `seconds` and
/// reads `svc`). This is the form `fields`, `display`, `stats`, `pattern` and a `lookup`
/// command's `OUTPUT` list are written in; a glob `parse`, whose single clause names several
/// fields, is read by [`alias_names`].
fn item_alias_names(arguments: &str) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    let mut after_as = false;
    for token in tokens(arguments) {
        if token.text.to_lowercase() == AS {
            after_as = true;
            continue;
        }
        if !after_as {
            continue;
        }
        after_as = false;
        let name = token.text.trim_matches(',');
        if is_field_name(name) {
            names.push(name.to_string());
        }
    }
    names
}

/// One whitespace-separated token of a command's arguments, and where it starts.
struct Token {
    text: String,
    offset: usize,
}

/// The whitespace-separated tokens of `arguments`, each with its character offset inside
/// them.
fn tokens(arguments: &str) -> Vec<Token> {
    let mut tokens: Vec<Token> = Vec::new();
    let mut current = String::new();
    let mut start = 0usize;
    for (index, character) in arguments.chars().enumerate() {
        if character.is_whitespace() {
            if !current.is_empty() {
                tokens.push(Token {
                    text: current.clone(),
                    offset: start,
                });
                current.clear();
            }
            continue;
        }
        if current.is_empty() {
            start = index;
        }
        current.push(character);
    }
    if !current.is_empty() {
        tokens.push(Token {
            text: current,
            offset: start,
        });
    }
    tokens
}

/// Whether `candidate` is a field name: a name, or a `@`-prefixed system field, and not an
/// expression or a punctuation token.
fn is_field_name(candidate: &str) -> bool {
    let mut characters = candidate.chars();
    let Some(first) = characters.next() else {
        return false;
    };
    (first == '@' || first.is_alphabetic() || first == '_')
        && candidate
            .chars()
            .all(|character| character.is_alphanumeric() || matches!(character, '@' | '_' | '.'))
}
