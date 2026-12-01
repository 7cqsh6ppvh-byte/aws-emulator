// SPDX-License-Identifier: CC0-1.0

//! The bounded engine the caller's OWN scripts run in — the one place this service executes
//! source a request wrote.
//!
//! Two surfaces hand it work, and both hand it an EXPRESSION over values this service put in
//! scope: a monitor's trigger condition over the run's context
//! ([`super::trigger_condition`]), and a search's `script_fields` over the hit being answered
//! (`crate::service::domain_rest::script_fields`). Neither is read: the caller's source is
//! EXECUTED, so nothing here matches on its text and nothing answers from what the request
//! looked like.
//!
//! The engine is the QuickJS interpreter embedded in this process (`rquickjs`), the one
//! several services of this emulator already run caller-supplied code in. The expression
//! grammar those two surfaces share with it — property access, indexing, comparison, the
//! boolean and arithmetic operators, and calls on the values in scope — is the grammar this
//! engine evaluates, so a caller's source is handed to it unchanged. A source the engine
//! cannot compile is reported as the caller's own raise ([`Ran::Raised`]), never read as a
//! value: a declaration spelled in the scripting language's own keywords rather than in that
//! shared grammar is such a source.
//!
//! # ONE engine per request
//!
//! A [`Budget`] IS the request's engine: it stands one up, every script of that request is
//! compiled into it ([`Program`], which names where its compiled function is held) and run in
//! it, and it is torn down with the budget. That is what makes every ceiling below the whole
//! REQUEST's rather than one script's — a request carrying several scripts cannot add any of
//! them up, memory included, because there is one heap for all of them. The scripts of one
//! request therefore share one global object: each is handed what it may read as the argument
//! of its own compiled function ([`BINDINGS`]) rather than through that object, and what one
//! script of a request can do to another's globals it could do to its own answer anyway.
//! Nothing of one REQUEST is reachable from the next.
//!
//! # What a script can reach
//!
//! What is in scope is what its caller's PRELUDE binds out of the bindings object handed to
//! each run — a JSON value, so the only data a script reads is the one its caller put there.
//! Plain QuickJS registers no filesystem, process, environment, network, host-library or
//! thread API, and this module adds none.
//!
//! # What bounds it
//!
//! Every bound lives in host code the script cannot reach, and the first two are checked by
//! the engine's own interrupt handler as it works:
//!
//! * a STEP budget ([`RUN_ENGINE_CHECKS`]) for the whole request, so a tight loop making no
//!   progress is stopped, and so the work a request's scripts can do together is bounded
//!   however many scripts it carries and however many hits it runs them over;
//! * a WALL CLOCK ([`RUN_WALL_CLOCK`]) for each PHASE of the request — the compiles, and then
//!   the pass the surface makes with them ([`Budget::next_phase`]) — so a script that never
//!   returns is stopped, and the work between two phases of the surface is not charged to the
//!   scripts;
//! * a MEMORY ceiling ([`REQUEST_MEMORY_BYTES`]) and a STACK ceiling ([`RUN_STACK_BYTES`]),
//!   both the engine's own and both the whole request's, so an allocation or a recursion past
//!   them ends the run inside the engine;
//! * a COMPILE count ([`MAX_PROGRAMS_PER_REQUEST`]), so the scripts one request has compiled
//!   are a bounded set;
//! * a SOURCE ceiling ([`MAX_SOURCE_BYTES`]) and a VALUE ceiling ([`MAX_VALUE_BYTES`]), so
//!   neither a source longer than any a client stores nor a value larger than any a response
//!   carries is taken.
//!
//! Which bound was breached is LATCHED in host state ([`Bounds`]) rather than read back out of
//! the engine, so a script that catches the exception the engine raises in it cannot make the
//! run report a value: once the latch is set, the answer is the stop, and no further script or
//! phase of that request runs. The interrupt handler is on the engine only while a compile or
//! a run is in flight and taken off after, so nothing of a stopped script is held once the
//! work is over.
//!
//! WHERE IT RUNS: its callers arrange that, and both run it off the async worker serving the
//! request (`crate::service::domain_rest::monitor_run::off_the_async_worker`), so no script
//! occupies the worker the runtime owes its health checks, its timeouts and its part in a
//! graceful shutdown.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use ::rquickjs::{CatchResultExt, Context, Ctx, Function, Runtime};
use ::serde_json::Value;

/// How long ONE PHASE of a request's scripts may run before they are stopped.
///
/// A bound of this emulator's own. It is per phase rather than per script, so a request
/// carrying several scripts cannot add its clocks up, and it is RESTARTED between the phases
/// of the surface that drives it ([`Budget::next_phase`]) rather than spanning them, so the
/// work the surface itself does between two phases — a scan, a store read — is not charged to
/// the scripts. What bounds the request as a whole is the step budget below.
pub const RUN_WALL_CLOCK: Duration = Duration::from_secs(1);

/// How many engine checks ONE REQUEST's scripts may spend, together. The engine asks the
/// interrupt handler as it works, so a loop that allocates nothing and calls nothing still
/// runs the count down and is stopped by it — and the count is the whole request's, so the
/// work its scripts can do together is bounded whatever they are run over.
const RUN_ENGINE_CHECKS: u64 = 2_000_000;

/// The memory ceiling ONE REQUEST's engine is built with. There is one engine per request, so
/// this is the whole of what its scripts can hold.
const REQUEST_MEMORY_BYTES: usize = 8 * 1024 * 1024;

/// The stack ceiling that engine is built with, which is what ends a runaway recursion. Well
/// below the stack of the thread the request is served on, so a recursion past this raises
/// INSIDE the engine rather than overflowing the host thread.
const RUN_STACK_BYTES: usize = 256 * 1024;

/// How many scripts ONE REQUEST may compile. A bound of this emulator's own on the set of
/// compiled functions one request's engine holds: past it a compile is refused rather than
/// adding another.
pub const MAX_PROGRAMS_PER_REQUEST: usize = 64;

/// The longest script source this module evaluates, in bytes.
pub const MAX_SOURCE_BYTES: usize = 64 * 1024;

/// The largest value one run may produce, in the bytes it renders to.
pub const MAX_VALUE_BYTES: usize = 64 * 1024;

/// The name the bindings object is handed to a compiled script under.
///
/// A script's caller reads what it wants out of it in the PRELUDE it compiles the script with
/// ([`Program::compiled`]), so the names a script sees are its caller's own and this module
/// states none of them.
pub const BINDINGS: &str = "__bindings";

/// ONE REQUEST's engine and what its scripts may spend in it: the clock they share within a
/// phase, the engine checks they share across the request, the compiles they share, and the
/// latch that says which bound ended them.
///
/// Created once per request and handed to every compile and every run of it.
pub struct Budget {
    bounds: Arc<Bounds>,
    /// The engine every script of this request is compiled into and run in; `None` where this
    /// process could not stand one up, which every compile and run then reports.
    engine: Option<Engine>,
}

/// Written by hand rather than derived: a budget holds engine handles, which carry no `Debug`.
/// What is diagnosable is what the request has spent.
impl std::fmt::Debug for Budget {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Budget")
            .field("bounds", &self.bounds)
            .field("engine", &self.engine.is_some())
            .finish()
    }
}

impl Budget {
    /// The budget one request's scripts have, with the engine they run in. `subject` names
    /// them as the stop reports them — the request's own word for the scripts it carries.
    #[must_use]
    pub fn for_one_request(subject: &'static str) -> Self {
        Self {
            bounds: Arc::new(Bounds::new(subject)),
            engine: Engine::start(),
        }
    }

    /// The breach an earlier script or phase of this request already latched, where one did: a
    /// request whose budget is spent runs nothing further.
    #[must_use]
    pub fn breach(&self) -> Option<String> {
        self.bounds.breach()
    }

    /// Start this request's next PHASE: the clock each phase of the surface is bounded by
    /// begins again ([`RUN_WALL_CLOCK`]), while the step budget, the compiles and the engine
    /// stay the request's own — and a bound already breached stays breached, so a request
    /// stopped in one phase performs no further one.
    pub fn next_phase(&self) {
        self.bounds.restart();
    }

    /// Perform `work` inside this request's engine with its bounds watching it, and answer the
    /// breach rather than the work where one was latched.
    ///
    /// The interrupt handler — the only thing that can stop a script with no exit, since the
    /// clock cannot preempt a loop — is on the engine for the duration of the work and taken
    /// off after, so nothing of a stopped script is held once the work is over.
    fn watched(&self, work: impl FnOnce(&Ctx<'_>) -> Ran) -> Ran {
        let Some(engine) = &self.engine else {
            return Ran::Stopped(ENGINE_UNAVAILABLE.to_string());
        };
        let watched = Arc::clone(&self.bounds);
        engine
            .runtime
            .set_interrupt_handler(Some(Box::new(move || watched.spent())));
        let answered = engine.context.with(|ctx| work(&ctx));
        engine.runtime.set_interrupt_handler(None);
        // A breached bound is the answer, whatever the script then said or returned: the latch
        // is host state the script cannot reach.
        match self.bounds.breach() {
            Some(breach) => Ran::Stopped(breach),
            None => answered,
        }
    }
}

/// The engine one request's scripts are compiled into and run in, with the ceilings it is
/// built with.
struct Engine {
    /// Held because the interrupt handler that bounds a compile or a run is set on it.
    runtime: Runtime,
    /// The context every compiled function of this request is held in.
    context: Context,
}

impl Engine {
    /// An engine with this request's ceilings, or `None` where one could not be stood up.
    fn start() -> Option<Self> {
        let runtime = Runtime::new().ok()?;
        runtime.set_memory_limit(REQUEST_MEMORY_BYTES);
        runtime.set_max_stack_size(RUN_STACK_BYTES);
        let context = Context::full(&runtime).ok()?;
        Some(Self { runtime, context })
    }
}

/// What one run of a script came to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ran {
    /// The script produced this value. A script that produced nothing at all produces
    /// `Value::Null`, which is what the engine renders `undefined` as.
    Produced(Value),
    /// The script's own source raised — it did not compile, or it raised while running — with
    /// the message the engine gave.
    Raised(String),
    /// The script could not be run at all, or one of this request's bounds stopped it.
    Stopped(String),
}

/// One COMPILED script of a request: where its compiled function is held in that request's
/// engine.
///
/// Compiled ONCE and run per hit ([`Self::ran`]), which is what keeps a search's script fields
/// one compile per field rather than one per hit.
#[derive(Debug)]
pub struct Program {
    /// The name the compiled function is held under in the request's engine.
    slot: String,
}

impl Program {
    /// Compile `source` as a function of the bindings object, with `prelude` — its caller's
    /// own JS, which binds what the script sees out of [`BINDINGS`] — in front of it, into
    /// `budget`'s engine.
    ///
    /// Two forms, because a script is written either way: an EXPRESSION over what is in scope,
    /// which is what both of this service's surfaces take, or a block of statements ending in
    /// a `return`. The expression form is compiled first and the block form only where the
    /// engine could not read the source as an expression, so the caller's source is handed to
    /// the engine unchanged either way.
    pub fn compiled(budget: &Budget, prelude: &str, source: &str) -> Result<Self, Ran> {
        if let Some(breach) = budget.bounds.breach() {
            return Err(Ran::Stopped(breach));
        }
        if source.trim().is_empty() {
            return Err(Ran::Stopped("the script carries no source".to_string()));
        }
        if source.len() > MAX_SOURCE_BYTES {
            return Err(Ran::Stopped(format!(
                "the script is longer than the {MAX_SOURCE_BYTES} bytes this cluster evaluates"
            )));
        }
        let Some(slot) = budget.bounds.next_slot() else {
            return Err(Ran::Stopped(format!(
                "this request may compile at most {MAX_PROGRAMS_PER_REQUEST} scripts"
            )));
        };
        let compiled = budget.watched(|ctx| {
            let compiled = ctx
                .eval::<Function<'_>, _>(expression_form(prelude, source))
                .catch(ctx)
                .or_else(|_| {
                    ctx.eval::<Function<'_>, _>(statement_form(prelude, source))
                        .catch(ctx)
                });
            match compiled {
                Ok(function) => match ctx.globals().set(slot.as_str(), function) {
                    Ok(()) => Ran::Produced(Value::Null),
                    Err(_) => Ran::Stopped(ENGINE_UNAVAILABLE.to_string()),
                },
                Err(caught) => Ran::Raised(raised(&caught)),
            }
        });
        match compiled {
            Ran::Produced(_) => Ok(Self { slot }),
            stopped => Err(stopped),
        }
    }

    /// Run this script over `bindings` — the object its prelude reads what it sees out of —
    /// and say what it came to.
    ///
    /// `budget` is the request's, and has to be the one this script was compiled with: the
    /// compiled function is held in that request's engine.
    #[must_use]
    pub fn ran(&self, budget: &Budget, bindings: &Value) -> Ran {
        if let Some(breach) = budget.bounds.breach() {
            // A request whose budget an earlier script already spent runs no further script:
            // the breach is this one's answer too.
            return Ran::Stopped(breach);
        }
        let Ok(rendered) = ::serde_json::to_string(bindings) else {
            return Ran::Stopped("the script's bindings could not be rendered".to_string());
        };
        budget.watched(|ctx| {
            let Ok(function) = ctx.globals().get::<_, Function<'_>>(self.slot.as_str()) else {
                return Ran::Stopped(ENGINE_UNAVAILABLE.to_string());
            };
            let argument = match ctx.json_parse(rendered) {
                Ok(argument) => argument,
                Err(error) => {
                    return Ran::Stopped(format!(
                        "the script's bindings could not be read: {error}"
                    ))
                }
            };
            match function
                .call::<_, ::rquickjs::Value<'_>>((argument,))
                .catch(ctx)
            {
                Ok(value) => produced(ctx, &value),
                Err(caught) => Ran::Raised(raised(&caught)),
            }
        })
    }
}

/// What a surface answers when the engine itself could not be stood up or reached — never a
/// statement about the caller's own source.
const ENGINE_UNAVAILABLE: &str = "the script engine did not start";

/// The value a run produced, as a document.
fn produced<'js>(ctx: &Ctx<'js>, value: &::rquickjs::Value<'js>) -> Ran {
    let rendered = match ctx.json_stringify(value.clone()) {
        Ok(Some(rendered)) => rendered,
        // `undefined` renders as nothing at all, which is a script that produced no value.
        Ok(None) => return Ran::Produced(Value::Null),
        Err(error) => return Ran::Stopped(format!("the script's value could not be read: {error}")),
    };
    let Ok(text) = rendered.to_string() else {
        return Ran::Stopped("the script's value could not be read".to_string());
    };
    if text.len() > MAX_VALUE_BYTES {
        return Ran::Stopped(format!(
            "the script produced more than the {MAX_VALUE_BYTES} bytes this cluster answers with"
        ));
    }
    match ::serde_json::from_str(&text) {
        Ok(document) => Ran::Produced(document),
        Err(error) => Ran::Stopped(format!("the script's value could not be read: {error}")),
    }
}

/// The script as a function of the bindings object whose body RETURNS the expression the
/// caller wrote.
fn expression_form(prelude: &str, source: &str) -> String {
    format!("(function ({BINDINGS}) {{ \"use strict\"; {prelude} return ({source}); }})")
}

/// The script as a function of the bindings object whose body IS what the caller wrote — the
/// form a script written as statements ending in a `return` is read in, compiled only where
/// the engine could not read the source as an expression.
fn statement_form(prelude: &str, source: &str) -> String {
    format!("(function ({BINDINGS}) {{ \"use strict\"; {prelude} {source} }})")
}

/// The message a raise carries: the error's own, as the engine worded it.
fn raised(caught: &::rquickjs::CaughtError<'_>) -> String {
    match caught {
        ::rquickjs::CaughtError::Exception(exception) => exception
            .message()
            .filter(|message| !message.is_empty())
            .unwrap_or_else(|| exception.to_string()),
        other => other.to_string(),
    }
}

/// What the request's scripts have left to spend, as the engine's interrupt handler spends it,
/// and the latch that says which bound ended them.
#[derive(Debug)]
struct Bounds {
    /// What the stop calls the scripts it stopped; see [`Budget::for_one_request`].
    subject: &'static str,
    /// When this budget was created, which every deadline below is measured from — an
    /// `Instant` is not an atomic value, so the deadline is kept as nanoseconds after it.
    origin: Instant,
    /// When the phase in flight must be over, as nanoseconds after [`Self::origin`].
    deadline: AtomicU64,
    /// How many engine checks are left to the request.
    checks: AtomicU64,
    /// How many scripts the request has compiled, which is also what names each one's slot.
    compiled: AtomicUsize,
    /// Set once the clock ran out.
    timed_out: AtomicBool,
    /// Set once the checks ran out.
    steps_spent: AtomicBool,
}

impl Bounds {
    /// A budget whose first phase starts now. The request's scripts share it.
    fn new(subject: &'static str) -> Self {
        Self {
            subject,
            origin: Instant::now(),
            deadline: AtomicU64::new(nanos(RUN_WALL_CLOCK)),
            checks: AtomicU64::new(RUN_ENGINE_CHECKS),
            compiled: AtomicUsize::new(0),
            timed_out: AtomicBool::new(false),
            steps_spent: AtomicBool::new(false),
        }
    }

    /// Give the next phase of this request its own clock; see [`Budget::next_phase`]. A
    /// breached bound is latched and nothing here clears it.
    fn restart(&self) {
        let from = u64::try_from(self.origin.elapsed().as_nanos()).unwrap_or(u64::MAX);
        self.deadline
            .store(from.saturating_add(nanos(RUN_WALL_CLOCK)), Ordering::Relaxed);
    }

    /// The name the next compiled script of this request is held under, or `None` once the
    /// request has compiled as many as it may ([`MAX_PROGRAMS_PER_REQUEST`]).
    fn next_slot(&self) -> Option<String> {
        let at = self.compiled.fetch_add(1, Ordering::Relaxed);
        (at < MAX_PROGRAMS_PER_REQUEST).then(|| format!("__program_{at}"))
    }

    /// Whether the request's budget is spent, asked by the engine as it works: the phase's
    /// clock, then the step budget. Each answer latches, so the breach survives a script that
    /// catches the exception the engine raises, and the next script and the next phase of the
    /// same request read it too.
    fn spent(&self) -> bool {
        let at = u64::try_from(self.origin.elapsed().as_nanos()).unwrap_or(u64::MAX);
        if at >= self.deadline.load(Ordering::Relaxed) {
            self.timed_out.store(true, Ordering::Relaxed);
            return true;
        }
        if self.checks.fetch_sub(1, Ordering::Relaxed) <= 1 {
            self.steps_spent.store(true, Ordering::Relaxed);
            return true;
        }
        false
    }

    /// What the breached bound is reported as, or `None` when none was breached.
    fn breach(&self) -> Option<String> {
        if self.timed_out.load(Ordering::Relaxed) {
            return Some(format!(
                "{} were stopped after {} second(s)",
                self.subject,
                RUN_WALL_CLOCK.as_secs()
            ));
        }
        if self.steps_spent.load(Ordering::Relaxed) {
            return Some(format!(
                "{} were stopped after {RUN_ENGINE_CHECKS} engine steps",
                self.subject
            ));
        }
        None
    }
}

/// `span` as the nanoseconds the deadlines above are kept in.
fn nanos(span: Duration) -> u64 {
    u64::try_from(span.as_nanos()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The subject a test's own budget names, standing where a surface names its own.
    const SUBJECT: &str = "the scripts of this request";

    /// RULE: a compiled script is run once per set of bindings and produces the value its
    /// source computes over them — the same program, a different answer per run.
    #[test]
    fn one_compiled_script_answers_each_set_of_bindings_it_is_run_over() {
        let budget = Budget::for_one_request(SUBJECT);
        let program = Program::compiled(&budget, "const held = __bindings.held;", "held * 2")
            .expect("case \"a compiled expression\": expected the source to compile");
        for held in [0_i64, 1, 7, -3, 1_000_000] {
            let ran = program.ran(&budget, &::serde_json::json!({ "held": held }));
            assert_eq!(
                ran,
                Ran::Produced(::serde_json::json!(held * 2)),
                "case \"held = {held}\": expected the doubled value, got {ran:?}"
            );
        }
    }

    /// RULE: a source the engine cannot compile is the caller's own raise, and a source that
    /// raises while running is too — neither is read as a value.
    #[test]
    fn a_source_that_will_not_compile_or_raises_is_reported_as_a_raise() {
        let budget = Budget::for_one_request(SUBJECT);
        let refused = Program::compiled(&budget, "", "this is not an expression");
        assert!(
            matches!(refused, Err(Ran::Raised(_))),
            "case \"a source that will not compile\": expected a raise, got {refused:?}"
        );
        let program = Program::compiled(&budget, "", "missing.member")
            .expect("case \"a source that compiles\": expected the source to compile");
        let ran = program.ran(&budget, &::serde_json::json!({}));
        assert!(
            matches!(ran, Ran::Raised(_)),
            "case \"a source that raises\": expected a raise, got {ran:?}"
        );
    }

    /// RULE: a script with no exit is stopped by a bound the script cannot reach, and once a
    /// bound is latched the request's next script and next phase are stopped too — whatever
    /// either returns.
    #[test]
    fn a_script_with_no_exit_is_stopped_and_latches_the_stop_for_the_request() {
        let budget = Budget::for_one_request(SUBJECT);
        let program = Program::compiled(&budget, "", "while (true) {} return 1;")
            .expect("case \"a loop with no exit\": expected the source to compile");
        let ran = program.ran(&budget, &::serde_json::json!({}));
        assert!(
            matches!(ran, Ran::Stopped(_)),
            "case \"a loop with no exit\": expected the run to be stopped, got {ran:?}"
        );
        budget.next_phase();
        let after = Program::compiled(&budget, "", "1 + 1");
        assert!(
            matches!(after, Err(Ran::Stopped(_))),
            "case \"the request's next phase\": expected the latched stop, got {after:?}"
        );
    }

    /// RULE: one request compiles at most [`MAX_PROGRAMS_PER_REQUEST`] scripts, so the set of
    /// compiled functions its one engine holds is bounded — and each of them is still its own
    /// program, run under the request's own ceilings.
    #[test]
    fn a_request_compiles_at_most_the_scripts_its_bound_allows() {
        let budget = Budget::for_one_request(SUBJECT);
        for at in 0..MAX_PROGRAMS_PER_REQUEST {
            // The value each script computes is its own, read back as the number it is.
            let expected = i64::try_from(at).unwrap_or(0).saturating_add(1);
            let program = Program::compiled(&budget, "", &format!("{at} + 1"))
                .unwrap_or_else(|stopped| {
                    panic!("case \"script {at}\": expected the source to compile, got {stopped:?}")
                });
            let ran = program.ran(&budget, &::serde_json::json!({}));
            assert_eq!(
                ran,
                Ran::Produced(::serde_json::json!(expected)),
                "case \"script {at}\": expected its own value, got {ran:?}"
            );
        }
        let refused = Program::compiled(&budget, "", "1 + 1");
        assert!(
            matches!(refused, Err(Ran::Stopped(_))),
            "case \"one script past the bound\": expected it to be refused, got {refused:?}"
        );
    }
}
