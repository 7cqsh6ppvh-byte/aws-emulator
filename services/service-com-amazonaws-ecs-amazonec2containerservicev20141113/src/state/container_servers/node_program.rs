// SPDX-License-Identifier: CC0-1.0

//! The `node` PROGRAM a container's command runs: which invocation names one, the thread its
//! engine stands on, and the server it is reached at.
//!
//! # The rule this module implements
//!
//! A container of an image that ships a JavaScript runtime is given its program as that
//! runtime's own invocation — `ContainerDefinition$command` is "the command that's passed to the
//! container", and the two documented ways such a command carries a program are the module it
//! names (`node server.js`) and the source it is handed outright (`node -e '<source>'`, the
//! runtime's own `--eval` option). Either way the container's behaviour is whatever that code
//! DOES, so the code is executed on the engine beside this module ([`super::node_runtime`])
//! rather than read: a server it registers LISTENS on the port it bound, and each request to the
//! task's own address on that port is answered by that server's own handler.
//!
//! The program is the container's main process, so a program that is still listening HOLDS the
//! container ([`super::super::container_shell`] waits on it), exactly as a foreground web server
//! does — which is what keeps such a task `RUNNING` rather than ending the moment its command
//! returned. The server is published at the task's own address on the port it bound
//! ([`::service_common::served_http_addresses`]) for whatever sends the task traffic — an
//! Elastic Load Balancing v2 `forward` to the `ip` target the task occupies — and it stops being
//! reachable when the session that started it ends.
//!
//! # Where the engine runs, and what one request costs
//!
//! Every object of one engine belongs to the thread it was built on, so a PROCESS is a thread
//! here: it is started once, and reached by handing it a request. The program's own state
//! therefore survives from one request to the next, as a server's does.
//!
//! What those threads hold is bounded here: at most [`MAX_LIVE_PROGRAM_THREADS`] of them are
//! live in this process at once, counted from before a thread exists until it really ends, and a
//! program that finds no slot is one this session did not run at all — nothing is reported as
//! listening that is not.
//!
//! One request is answered at a time, so the requests WAITING for one program are bounded too:
//! the queue its thread takes them on holds [`MAX_QUEUED_REQUESTS`] and no more, and a request
//! that finds it full is answered as one the program answered nothing for rather than held — a
//! flood is shed, never buffered. Each queued request carries the instant its caller stops
//! waiting, and the thread SKIPS one whose instant has passed, so work nobody is waiting for is
//! never performed and a backlog cannot grow on the strength of abandoned requests.
//!
//! The caller waits no longer than [`PROGRAM_HOST_WAIT`]: a run the engine's own bounds stopped
//! ([`super::node_runtime`]) answers a moment after its deadline, and one that has still not
//! answered by then is reported as a request the container answered nothing for rather than held
//! for ever. That wait is handed OFF the asynchronous executor where it is made on one
//! ([`awaited`]), so a program that is still computing holds no worker thread of the runtime and
//! the rest of the emulator — every other request, the clock's own pumps and a shutdown — keeps
//! being served while it does.

use std::collections::BTreeMap;
use std::sync::mpsc::{channel, sync_channel, Receiver, Sender, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use ::service_common::posix_shell_files::ShellFiles;
use ::service_common::served_http_addresses::{AddressAnswer, ServedAddressHandle, ServesHttp};

use super::node_runtime::{NodeProcess, NodeRun, RUN_WALL_CLOCK};
use super::ContainerServing;

/// The names a command invokes the JavaScript runtime under: the program's own name, and the
/// name a distribution's package installs it as.
pub const NODE_PROGRAMS: &[&str] = &["node", "nodejs"];

/// The options whose operand IS the program, as that runtime documents them: "evaluate the
/// following argument as JavaScript".
const EVAL_OPTIONS: &[&str] = &["-e", "--eval"];

/// The `=` form the long option is also written in.
const EVAL_OPTION_PREFIX: &str = "--eval=";

/// How long the caller of one run waits for its answer.
///
/// The span the engine allows one run ([`super::node_runtime::RUN_WALL_CLOCK`]) plus the grace
/// its stop needs to land: the stop is raised at the next ask the engine makes of its interrupt
/// handler, so a run the engine has stopped answers a moment after the deadline rather than at
/// it.
const PROGRAM_HOST_WAIT: Duration = RUN_WALL_CLOCK.saturating_add(Duration::from_secs(2));

/// How many requests may WAIT for one program at once.
///
/// An EMULATOR ceiling: the program answers one request at a time, so this is what bounds the
/// queue however many requests reach the task's address together — past it a request is answered
/// as one the program answered nothing for rather than buffered, which is what keeps a flood
/// from growing this process's memory.
const MAX_QUEUED_REQUESTS: usize = 8;

/// How many program THREADS may be live in this emulator at once.
///
/// An EMULATOR ceiling, not an AWS one: each holds its engine's heap on a thread of its own for
/// as long as the container runs, so this is what bounds what those engines hold however many
/// tasks a client places. A thread counts from before it exists until it really ends, so a
/// program this emulator gave up on still counts while its own run is finishing.
const MAX_LIVE_PROGRAM_THREADS: usize = 8;

/// The host stack one program's thread is given, well outside the JavaScript stack the engine is
/// built with, so deep recursion in a program ends that run with the engine's own stack-overflow
/// exception rather than touching the thread's guard page.
const PROGRAM_STACK_BYTES: usize = 8 * 1024 * 1024;

/// The path the runtime is installed at inside such an image, which is what a program reads as
/// the first word of its own command line.
const NODE_PROGRAM_PATH: &str = "/usr/local/bin/node";

/// The PROGRAM one invocation of the runtime runs: the JavaScript itself, and the command line
/// the program reads itself as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NodeInvocation {
    /// The source the invocation runs — the operand of its `--eval` option, or the module it
    /// named, read off the container's own filesystem.
    pub source: String,
    /// What the program reads as `process.argv`: the runtime, then the module it was pointed at
    /// where it was pointed at one, then the operands after it.
    pub argv: Vec<String>,
}

/// The program the command `name` with `arguments` runs, or `None` for a command that runs none
/// of this runtime's.
///
/// `files` is the container's own filesystem, which is where a module the invocation NAMES is
/// read from — the file the container's own program wrote, resolved against the directory the
/// command runs in, as every other read of that filesystem is. The module is the first operand
/// that is no option and that the container HOLDS: an operand the container holds nothing at is
/// no module (it is the value of an option this reading does not know, as a runtime that knows
/// the option would have taken it), and an invocation naming no module the container holds runs
/// nothing — there is no source to execute, exactly as for a module that is not there.
///
/// A program named by its absolute path is the same program: `/usr/local/bin/node` and `node`
/// are one, as a shell resolving a name on `PATH` finds.
#[must_use]
pub fn program_run_by(
    name: &str,
    arguments: &[String],
    files: &impl ShellFiles,
) -> Option<NodeInvocation> {
    let base = name.rsplit('/').next().unwrap_or(name);
    if !NODE_PROGRAMS.contains(&base) {
        return None;
    }
    let mut words = arguments.iter().enumerate();
    while let Some((index, word)) = words.next() {
        if EVAL_OPTIONS.contains(&word.as_str()) {
            // "evaluate the following argument as JavaScript": the operand IS the program, and
            // an option with no operand after it is an invocation that runs nothing.
            let (_, source) = words.next()?;
            return Some(NodeInvocation {
                source: source.clone(),
                // A program handed its source reads no module as its command line's second
                // word, which is what that runtime's own `process.argv` holds for it.
                argv: vec![NODE_PROGRAM_PATH.to_string()],
            });
        }
        if let Some(source) = word.strip_prefix(EVAL_OPTION_PREFIX) {
            return Some(NodeInvocation {
                source: source.to_string(),
                argv: vec![NODE_PROGRAM_PATH.to_string()],
            });
        }
        if word.starts_with('-') {
            // Every other option is one this reading does not take.
            continue;
        }
        // The first operand that is no option and names a module the container HOLDS is the
        // module the runtime is pointed at, and the words after it are that program's own
        // operands. One the container holds nothing at is the operand of an option this reading
        // does not know, so the walk goes on rather than ending the invocation there.
        let Ok(source) = files.read(word) else {
            continue;
        };
        let mut argv = vec![NODE_PROGRAM_PATH.to_string(), word.clone()];
        argv.extend(arguments.iter().skip(index.saturating_add(1)).cloned());
        return Some(NodeInvocation { source, argv });
    }
    None
}

/// One request handed to a program, with where its answer goes.
struct Job {
    /// The PORT the request was addressed to, which is what decides which of the program's
    /// servers answers it.
    port: i32,
    method: String,
    path: String,
    /// Where what the run came to is sent back.
    answer: SyncSender<NodeRun>,
    /// The instant the caller stops waiting for this request. A job the thread reaches past it is
    /// SKIPPED: nobody is waiting for what it would produce.
    deadline: Instant,
}

/// A container's program, RUNNING: the thread its engine stands on, reached by handing it a
/// request.
///
/// Dropping every handle closes the channel its thread takes requests on, which ends that thread
/// and gives the engine's heap back — so a container whose session is over leaves no engine
/// standing.
#[derive(Debug)]
pub struct RunningNodeProgram {
    /// Where its thread takes requests, BOUNDED at [`MAX_QUEUED_REQUESTS`]. Behind a guard
    /// because the sending half of a channel is not shared across threads on its own, and
    /// because this process answers one request at a time anyway.
    jobs: Mutex<SyncSender<Job>>,
}

impl RunningNodeProgram {
    /// START the program `invocation` names, with `environment` as its process environment: the
    /// engine is built and the program evaluated on a thread of its own, and what that start
    /// produced — what it wrote, the ports its servers bound, and the account of a start that
    /// raised — is answered beside the program itself.
    ///
    /// `None` for a program this emulator did not run at all: one it had no thread slot for, one
    /// no thread could be started for, and one whose engine could not be stood up or had still
    /// not reported its start inside [`PROGRAM_HOST_WAIT`].
    ///
    /// BLOCKING: the caller waits for the start, so it is called off the asynchronous executor
    /// ([`super::super::container_shell`] hands it to a blocking task).
    #[must_use]
    pub fn start(
        invocation: NodeInvocation,
        environment: BTreeMap<String, String>,
    ) -> Option<(Arc<Self>, NodeRun)> {
        // Counted BEFORE the thread exists and given back by the thread itself as it exits
        // ([`LiveThread`]), so a thread still finishing a run it was given up on goes on
        // counting against the ceiling.
        let live = LiveThread::claimed()?;
        let (jobs, incoming) = sync_channel::<Job>(MAX_QUEUED_REQUESTS);
        let (reported, started) = channel::<Option<NodeRun>>();
        let spawned = ::std::thread::Builder::new()
            .name("ecs-container-node".to_string())
            .stack_size(PROGRAM_STACK_BYTES)
            .spawn(move || {
                // Held for the whole life of the thread: dropping it is what gives the claim
                // back.
                let _live = live;
                serve_jobs(&invocation, &environment, &incoming, &reported);
            });
        if let Err(error) = spawned {
            ::tracing::warn!(
                detail = %error,
                "the thread a container's program runs on could not be started",
            );
            return None;
        }
        let start = started.recv_timeout(PROGRAM_HOST_WAIT).ok()??;
        Some((
            Arc::new(Self {
                jobs: Mutex::new(jobs),
            }),
            start,
        ))
    }

    /// Hand one request for `path` with `method`, addressed to `port`, to this program and
    /// report what it came to.
    ///
    /// `None` for a request this program answered nothing for at all: a process whose thread is
    /// gone, one that found the program's queue already holding the [`MAX_QUEUED_REQUESTS`] it
    /// takes, and a run that had still not answered inside [`PROGRAM_HOST_WAIT`].
    ///
    /// The wait is made through [`awaited`], so it holds no worker thread of an asynchronous
    /// runtime it is called on.
    fn ask(&self, port: i32, method: &str, path: &str) -> Option<NodeRun> {
        let (answered, answer) = sync_channel::<NodeRun>(1);
        let job = Job {
            port,
            method: method.to_string(),
            path: path.to_string(),
            answer: answered,
            deadline: Instant::now() + PROGRAM_HOST_WAIT,
        };
        // QUEUED rather than waited for: a queue at its bound is reported, so no caller is left
        // holding a request this program has no room for and nothing accumulates here.
        let queued = self
            .jobs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .try_send(job);
        match queued {
            Ok(()) => {}
            Err(TrySendError::Full(_)) => {
                ::tracing::warn!(
                    queued = MAX_QUEUED_REQUESTS,
                    "every request the container's own program queues at once was waiting, so \
                     this one was not handed to it",
                );
                return None;
            }
            Err(TrySendError::Disconnected(_)) => {
                // The thread has gone, which it can only have done by panicking or by the engine
                // failing: nothing inside the container answers this request.
                return None;
            }
        }
        match awaited(|| answer.recv_timeout(PROGRAM_HOST_WAIT)) {
            Ok(run) => Some(run),
            Err(_) => {
                ::tracing::warn!(
                    "the container's own program did not answer inside the span this emulator \
                     allows it",
                );
                None
            }
        }
    }
}

/// Perform the blocking `wait` without holding an asynchronous worker thread.
///
/// A request is answered where it arrives, and the seam it arrives over is synchronous
/// (`::service_common::served_http_addresses::ServesHttp`), so the wait for the program's answer
/// happens on whatever thread is serving that request — which on this emulator is a worker of the
/// runtime. Blocking one of those would stop every OTHER request, the clock's own pumps and a
/// shutdown from being served while one container's program computes, so where the wait is made
/// inside a multi-threaded runtime it is handed to that runtime's blocking pool
/// (`tokio::task::block_in_place`), which releases the worker for the rest of the process.
///
/// Outside a runtime, and on one that runs its tasks on the calling thread alone — the shape a
/// test drives — there is no worker to release, so the wait is simply made.
fn awaited<T>(wait: impl FnOnce() -> T) -> T {
    let handed_off = ::tokio::runtime::Handle::try_current().is_ok_and(|runtime| {
        runtime.runtime_flavor() == ::tokio::runtime::RuntimeFlavor::MultiThread
    });
    if handed_off {
        return ::tokio::task::block_in_place(wait);
    }
    wait()
}

/// One live program thread, counted against [`MAX_LIVE_PROGRAM_THREADS`] for as long as it
/// exists.
#[derive(Debug)]
struct LiveThread;

impl LiveThread {
    /// Claim one of the live-thread slots, or `None` when they are all taken.
    fn claimed() -> Option<Self> {
        let mut live = live_threads().lock().unwrap_or_else(PoisonError::into_inner);
        if *live >= MAX_LIVE_PROGRAM_THREADS {
            ::tracing::warn!(
                live = *live,
                "the container's program was not run: every program thread this emulator holds \
                 is live",
            );
            return None;
        }
        *live = live.saturating_add(1);
        Some(Self)
    }
}

impl Drop for LiveThread {
    fn drop(&mut self) {
        let mut live = live_threads().lock().unwrap_or_else(PoisonError::into_inner);
        *live = live.saturating_sub(1);
    }
}

/// How many program threads are live in this emulator now.
fn live_threads() -> &'static Mutex<usize> {
    static LIVE: OnceLock<Mutex<usize>> = OnceLock::new();
    LIVE.get_or_init(|| Mutex::new(0))
}

/// One program's whole life, on its own thread: the engine is built and the program evaluated
/// ONCE, and every request that arrives is answered in it.
///
/// Everything the engine holds lives in this frame, so the engine is freed exactly where the
/// loop ends — which is when every handle on the program has been dropped.
fn serve_jobs(
    invocation: &NodeInvocation,
    environment: &BTreeMap<String, String>,
    jobs: &Receiver<Job>,
    reported: &Sender<Option<NodeRun>>,
) {
    let started = NodeProcess::start(&invocation.source, environment, &invocation.argv);
    let Some((process, start)) = started else {
        // No engine could be stood up, so nothing of this program ever answers.
        let _ = reported.send(None);
        return;
    };
    let _ = reported.send(Some(start));
    while let Ok(job) = jobs.recv() {
        if Instant::now() >= job.deadline {
            // Nobody is waiting for this request any more, so nothing is run for it: a caller
            // that gave up has already been answered, and performing its work would only spend
            // the program's one run after another on requests that are gone.
            continue;
        }
        let run = process.serve(job.port, &job.method, &job.path);
        // A caller that gave up while the run went on is not waiting for the answer; the process
        // goes on standing either way, because what it holds is the program's and not that
        // request's.
        let _ = job.answer.send(run);
    }
}

/// One server a container's program is listening with: the program itself, the PORT this server
/// was published at, where the bytes it moves are accounted for, and the log driver what it
/// writes while answering is delivered to.
#[derive(Debug)]
struct ContainerNodeServer {
    /// The program answering here, shared with the session that started it: the session holds it
    /// for as long as the container runs.
    program: Arc<RunningNodeProgram>,
    /// The port this server is reached at, which is the one of the program's servers a request
    /// arriving here is handed to.
    port: i32,
    /// Where the bytes it receives and answers with are accounted for
    /// ([`super::super::container_consumption`]).
    accounting: Arc<super::super::container_consumption::ContainerConsumption>,
    /// The container's own output, which is where what the program writes while ANSWERING a
    /// request is delivered — the log driver its definition configured.
    output: Arc<super::super::ContainerOutput>,
}

impl ServesHttp for ContainerNodeServer {
    /// What this server answers: the response the program's OWN handler ended for this request.
    ///
    /// `None` where the program answered nothing at all — a request its handler never ended a
    /// response for, a run this emulator's own bounds stopped, and a program whose process is
    /// gone — which the caller reports as a connection that could not be served rather than as a
    /// response of its own.
    ///
    /// What the program WROTE while answering is delivered to the container's log driver, as
    /// everything else that program writes is; the bytes of the request and of the answer are
    /// counted into the container's run ([`super::super::container_consumption`]), which is the
    /// traffic its network series then reports.
    fn serve(&self, method: &str, path: &str) -> Option<AddressAnswer> {
        self.accounting
            .record_network_received(method.len().saturating_add(path.len()));
        let run = self.program.ask(self.port, method, path)?;
        self.deliver(&run);
        let answer = run.answer?;
        self.accounting.record_network_sent(answer.body.len());
        Some(AddressAnswer {
            status: answer.status,
            content_type: answer.content_type,
            body: answer.body,
        })
    }

    /// Whether the documents this server answers out of are ones this emulator HOLDS: they are
    /// the program's own output. What answered was computed by RUNNING the container's own code
    /// over the state that code holds, so a reader that judges the container by the status it
    /// answered with — a load balancer's health check against its success criterion — is reading
    /// a verdict the container really produced.
    fn holds_what_it_serves(&self) -> bool {
        true
    }
}

impl ContainerNodeServer {
    /// Deliver what one run wrote to the container's log driver, line by line, on the stream the
    /// program wrote each on.
    ///
    /// The delivery is the driver's own call to the log service, which is asynchronous, so it is
    /// handed to the runtime serving this request rather than waited for here: a request is
    /// answered as it arrives and takes none of its caller's time back. A request answered
    /// outside any runtime delivers nothing — there is nothing to hand the call to.
    fn deliver(&self, run: &NodeRun) {
        let mut lines: Vec<(String, super::super::ContainerStream)> = run
            .stdout
            .lines()
            .map(|line| {
                (
                    line.to_string(),
                    super::super::ContainerStream::StandardOutput,
                )
            })
            .collect();
        lines.extend(run.stderr.lines().map(|line| {
            (
                line.to_string(),
                super::super::ContainerStream::StandardError,
            )
        }));
        if let Some(failure) = run.failure.as_deref() {
            // What ended the run is what the program's own runtime writes about it, on the
            // stream an uncaught exception goes to.
            lines.push((
                failure.to_string(),
                super::super::ContainerStream::StandardError,
            ));
        }
        if lines.is_empty() {
            return;
        }
        let Ok(runtime) = ::tokio::runtime::Handle::try_current() else {
            return;
        };
        let output = Arc::clone(&self.output);
        runtime.spawn(async move {
            for (line, stream) in lines {
                output.write_line(&line, stream).await;
            }
        });
    }
}

/// Publish `program` as the server of the container `serving` belongs to, on each of the `ports`
/// it reported binding: it is reachable at the task's own address on that port until the handles
/// answered are dropped, which is the program stopping.
///
/// A container whose task this emulator holds no address for is reached by nothing, so it has no
/// `serving` and nothing is published for it — the program still runs, exactly as a program
/// inside a task nothing can address does.
#[must_use]
pub fn published_node_server(
    serving: &ContainerServing,
    program: &Arc<RunningNodeProgram>,
    output: &Arc<super::super::ContainerOutput>,
    ports: &[i32],
) -> Vec<ServedAddressHandle> {
    ports
        .iter()
        .map(|port| {
            serving.addresses.publish(
                &serving.address,
                *port,
                Arc::new(ContainerNodeServer {
                    program: Arc::clone(program),
                    port: *port,
                    accounting: Arc::clone(&serving.accounting),
                    output: Arc::clone(output),
                }),
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::super::super::container_filesystem::ContainerFilesystem;
    use super::*;

    /// A container filesystem holding one module, written where a program of the container would
    /// have written it.
    fn holding(path: &str, source: &str) -> ContainerFilesystem {
        let mut files = ContainerFilesystem::new(Some("/app"), Vec::new());
        files
            .write(path, source, false)
            .expect("the container's layer takes the module");
        files
    }

    /// RULE: an invocation of the runtime runs the source its `--eval` option carries, or the
    /// module it names read off the container's own filesystem — and every other command, and
    /// every invocation with no program to run, runs none.
    ///
    /// The rows span what the reading generalises over: both spellings of the eval option and
    /// its `=` form, the runtime named by its absolute path and under the package's name, an
    /// option before the eval option, a module named relative to the directory the command runs
    /// in and by an absolute path, an invocation whose module the container does not hold, one
    /// whose eval option carries no operand, an invocation with no operand at all, and a command
    /// that is not this runtime.
    #[test]
    fn an_invocation_runs_the_source_it_carries_or_the_module_it_names() {
        let argv = |words: &[&str]| -> Vec<String> {
            words.iter().map(|word| (*word).to_string()).collect()
        };
        let files = holding("/app/server.js", "require('http');\n");
        let rows: &[(&str, &str, Vec<String>, Option<&str>)] = &[
            (
                "the short eval option",
                "node",
                argv(&["-e", "console.log(1)"]),
                Some("console.log(1)"),
            ),
            (
                "the long eval option",
                "node",
                argv(&["--eval", "console.log(2)"]),
                Some("console.log(2)"),
            ),
            (
                "the long eval option written with an equals sign",
                "node",
                argv(&["--eval=console.log(3)"]),
                Some("console.log(3)"),
            ),
            (
                "the runtime named by its absolute path",
                "/usr/local/bin/node",
                argv(&["-e", "console.log(4)"]),
                Some("console.log(4)"),
            ),
            (
                "the runtime under the package's own name",
                "nodejs",
                argv(&["-e", "console.log(5)"]),
                Some("console.log(5)"),
            ),
            (
                "an option before the eval option",
                "node",
                argv(&["--no-warnings", "-e", "console.log(6)"]),
                Some("console.log(6)"),
            ),
            (
                "a module named relative to the directory the command runs in",
                "node",
                argv(&["server.js"]),
                Some("require('http');\n"),
            ),
            (
                "the same module named by its absolute path",
                "node",
                argv(&["/app/server.js"]),
                Some("require('http');\n"),
            ),
            (
                "a module the container does not hold",
                "node",
                argv(&["absent.js"]),
                None,
            ),
            (
                "an eval option carrying no operand",
                "node",
                argv(&["-e"]),
                None,
            ),
            (
                "an invocation with no operand at all",
                "node",
                argv(&[]),
                None,
            ),
            (
                "a command that is not this runtime",
                "python3",
                argv(&["-e", "console.log(7)"]),
                None,
            ),
        ];
        for (case, name, arguments, expected) in rows {
            let read = program_run_by(name, arguments, &files);
            let source = read.as_ref().map(|invocation| invocation.source.clone());
            assert_eq!(
                source.as_deref(),
                *expected,
                "case {case:?}: expected {expected:?}, got {source:?}"
            );
        }
    }

    /// RULE: the command line a program reads itself as is the runtime, then the module it was
    /// pointed at where it was pointed at one, then that program's own operands — and a program
    /// handed its source outright reads no module there.
    #[test]
    fn the_command_line_a_program_reads_names_the_module_it_was_pointed_at() {
        let files = holding("/app/server.js", "require('http');\n");
        let rows: &[(&str, Vec<String>, Vec<&str>)] = &[
            (
                "a module with operands after it",
                vec![
                    "server.js".to_string(),
                    "--port".to_string(),
                    "8080".to_string(),
                ],
                vec![NODE_PROGRAM_PATH, "server.js", "--port", "8080"],
            ),
            (
                "a program handed its source outright",
                vec!["-e".to_string(), "console.log(1)".to_string()],
                vec![NODE_PROGRAM_PATH],
            ),
        ];
        for (case, arguments, expected) in rows {
            let read = program_run_by("node", arguments, &files)
                .unwrap_or_else(|| panic!("case {case:?}: expected the invocation to run"));
            let wanted: Vec<String> = expected.iter().map(|word| (*word).to_string()).collect();
            assert_eq!(
                read.argv, wanted,
                "case {case:?}: expected {wanted:?}, got {:?}",
                read.argv
            );
        }
    }

    /// RULE: a program that registers a server reports the port it BOUND, and each request to it
    /// is answered by that server's own handler — the one process answering request after
    /// request, so what the program holds in memory survives between them.
    #[test]
    fn a_running_program_answers_each_request_from_the_server_it_registered() {
        let source = "let seen = 0;\n\
                      require('http').createServer((req, res) => {\n\
                          seen += 1;\n\
                          res.writeHead(200, { 'Content-Type': 'text/plain' });\n\
                          res.end('seen=' + seen);\n\
                      }).listen(8080);\n";
        let (program, start) = RunningNodeProgram::start(
            NodeInvocation {
                source: source.to_string(),
                argv: vec![NODE_PROGRAM_PATH.to_string()],
            },
            BTreeMap::new(),
        )
        .expect("the program's thread starts in this process");
        assert_eq!(
            start.listening,
            vec![8080],
            "case \"the port the program bound\": expected 8080, got {:?} ({:?})",
            start.listening,
            start.failure
        );
        for (case, expected) in [
            ("the first request", "seen=1"),
            ("the next request", "seen=2"),
        ] {
            let run = program
                .ask(8080, "GET", "/health")
                .unwrap_or_else(|| panic!("case {case:?}: expected the program to answer"));
            let body = run
                .answer
                .as_ref()
                .map(|answer| String::from_utf8_lossy(&answer.body).to_string());
            assert_eq!(
                body.as_deref(),
                Some(expected),
                "case {case:?}: expected {expected:?}, got {body:?}"
            );
        }
    }
}
