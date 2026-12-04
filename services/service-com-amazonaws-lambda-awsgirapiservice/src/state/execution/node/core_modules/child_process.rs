// SPDX-License-Identifier: CC0-1.0

//! `child_process`: the child-process interface of this runtime.
//!
//! A managed `nodejs*` runtime is a promise about an interpreter AND about the standard
//! library that comes with it, so a handler — or a bundle it ships — whose module body says
//! `require('child_process')` loads on the runtime it was written for, and so it has to
//! here. What that module's entry points START is one program of this execution
//! environment: the environment is an ordinary POSIX sandbox with a shell and the usual
//! utilities in its system directories, and a layer's own executables under `/opt/bin`, so
//! a handler that shells out gets the program's output and its exit status.
//!
//! What performs the program is the ONE seam this crate already performs a guest's children
//! with ([`crate::state::execution::guest_child_process`], which the Python half of the same
//! capability — the `subprocess` module of [`crate::state::execution::guest_process`] —
//! drives the same way): the program, the files of this environment and the environment's
//! own variables go over as a document, and what comes back is the status, the two streams
//! and the writable files the program really left behind. Nothing here starts a host process
//! and nothing opens a host path.
//!
//! What is this module's own:
//!
//! * the NAMES a program reads off `child_process` — the four asynchronous entry points, the
//!   three synchronous ones and the `ChildProcess` class — are all here, so a module that
//!   imports one of them to call it later, or to name it at all, imports and runs;
//! * the arguments of each entry point are read as node reads them (the optional `args`, the
//!   optional `options` and the trailing callback), a command line is run by the shell the
//!   caller named or by the default one, and `options.shell` turns a program and its
//!   arguments into one such line;
//! * the FILESYSTEM a child runs over is this environment's own ([`super::fs`]): the
//!   read-only mounts under the task and layer roots and the writable ephemeral storage
//!   beside them, handed over per child within this module's own bounds, and what the child
//!   wrote under `/tmp` is applied back — so a file a child leaves there is a file the
//!   handler reads afterwards;
//! * each entry point reports through its OWN channel: the synchronous forms answer or throw,
//!   `spawnSync` carries everything in its result, and an asynchronous one reports on the
//!   child object and to its callback. A child whose program exited with a status its caller
//!   asked about is reported with the message node words such a failure with;
//! * a child that NEVER STARTED — a program the environment does not have, or one this
//!   emulator has no engine for — is reported as node reports a spawn that did not start: an
//!   `Error` carrying that failure's own code, with no process id, status, signal or output
//!   invented for it.
//!
//! A child is performed IN this process, so it is finished as soon as it has started: an
//! asynchronous child is performed once the caller is done writing to its standard input —
//! when that stream is closed, or on the first turn of the loop after it was started, which
//! is where a program that writes nothing to it has written nothing. That is also what the
//! options bounding a WAIT come to: `timeout`, `killSignal` and an abort `signal` bound a
//! child still running, and there is never one here for them to end, so no call reports a
//! child killed for time. What a caller takes of the output IS bounded, by that caller's own
//! `maxBuffer`: a stream over it is truncated to it and reported as that, through the same
//! channel the rest of the child's outcome travels on.

/// `child_process`: the entry points a node program starts a child with.
pub(super) const CHILD_PROCESS_SOURCE: &str = r##"
'use strict';

var EventEmitter = require('events');
var Buffer = require('buffer').Buffer;
var fs = require('fs');
var paths = require('path');
var streams = require('stream');

// The program a COMMAND LINE is run by when the caller names no other shell, and the
// argument that hands it the line: node's own default on a POSIX host, which is what the
// execution environment a function runs in is.
var SHELL = '/bin/sh';
var SHELL_ARGUMENT = '-c';

// The code of each failure a call that started NO child is reported with, by the number the
// host answered: a program the environment does not have, one this emulator has no engine
// for, and the resources for another child not being there at all.
var FAILURE_CODES = { '2': 'ENOENT', '11': 'EAGAIN', '38': 'ENOSYS' };

// How much of a child's output its caller takes when it names no `maxBuffer` of its own:
// "Default: 1024 * 1024".
var MAX_BUFFER_BYTES = 1024 * 1024;

// The code reported for a failure the host stated no number for.
var UNKNOWN_FAILURE = 'ENOSYS';

// The roots of this execution environment's filesystem a child runs over: the read-only
// mounts a handler reads — the layer root and the task root — and the writable ephemeral
// storage beside them, which is the one place a child's writes are kept.
var TASK_ROOT = '/var/task';
var LAYER_ROOT = '/opt';
var TMP_ROOT = '/tmp';
var READ_ONLY_ROOTS = [LAYER_ROOT, TASK_ROOT];
var ROOTS = [LAYER_ROOT, TASK_ROOT, TMP_ROOT];

// How much of that filesystem ONE child is handed: the entries are read out of this
// environment's own memory and handed over per child, so how many of them, how large one of
// them may be and how deep the walk goes are bounded here. A file past these bounds is not in
// the tree the program runs over, which is what the program reads as a file that is not there.
var MAX_TREE_FILES = 512;
var MAX_TREE_BYTES = 2 * 1024 * 1024;
var MAX_FILE_BYTES = 256 * 1024;
var MAX_TREE_DEPTH = 32;

function host() {
    return globalThis.__lambdaRuntime;
}

function inherit(child, parent) {
    child.prototype = Object.create(parent.prototype);
    child.prototype.constructor = child;
}

// The failure of a spawn, as node builds one: the message is the syscall that failed and the
// code it failed with, and the properties beside it are what a caller branches on.
function notStarted(syscall, file, args, failure) {
    var number = failure === null || failure === undefined ? undefined : failure.errno;
    var code = FAILURE_CODES[String(number)];
    if (code === undefined) {
        code = UNKNOWN_FAILURE;
    }
    var failing = syscall + ' ' + file;
    var error = new Error(failing + ' ' + code);
    error.errno = typeof number === 'number' ? -number : undefined;
    error.code = code;
    error.syscall = failing;
    error.path = file;
    error.spawnargs = args.slice();
    return error;
}

// ------------------------------------------------------------------ reading arguments

// Whether `value` is an options object, which is what tells the optional `options` of a
// call from the optional `args` and the trailing callback.
function isOptions(value) {
    return value !== null && typeof value === 'object' && !Array.isArray(value);
}

// The arguments of a call, read the way node reads them: the file (or the command line),
// then an optional argument list, an optional options object and a trailing callback in
// whatever combination the caller passed them.
function read(file, first, second, third) {
    var args = Array.isArray(first) ? first.map(String) : [];
    var rest = Array.isArray(first) ? [second, third] : [first, second, third];
    var settings = {};
    var callback = null;
    for (var index = 0; index < rest.length; index += 1) {
        var value = rest[index];
        if (typeof value === 'function') {
            callback = value;
        } else if (isOptions(value)) {
            settings = value;
        }
    }
    return { file: String(file), args: args, settings: settings, callback: callback };
}

// The shell a command line is run by: the one `options.shell` names, or the default one —
// the option may also be `true`, which asks for that same default.
function shellOf(settings) {
    var named = settings.shell;
    return typeof named === 'string' && named !== '' ? named : SHELL;
}

// What `options.shell` asks of `spawn` and `execFile`: the file and its arguments become
// ONE command line run by the shell, so the shell is the file that would be executed.
function shelled(taken) {
    if (!taken.settings.shell) {
        return { file: taken.file, args: taken.args, line: null };
    }
    var line = [taken.file].concat(taken.args).join(' ');
    return { file: shellOf(taken.settings), args: [SHELL_ARGUMENT, line], line: line };
}

// A COMMAND LINE, as the program `exec` and `execSync` run: the shell is the file, and the
// line is what it is handed.
function asLine(taken) {
    var shell = shellOf(taken.settings);
    return { file: shell, args: [SHELL_ARGUMENT, taken.file], line: taken.file };
}

// The directory a child is started in: the one the caller named, or the one this process is
// in — which is the task root, where a function's own code is.
function directoryOf(settings) {
    var named = settings.cwd;
    if (typeof named === 'string' && named !== '') {
        return named;
    }
    return globalThis.process && typeof globalThis.process.cwd === 'function'
        ? globalThis.process.cwd()
        : TASK_ROOT;
}

// The environment a child is given: the one the caller named, or this environment's own.
// Only the entries whose value is text are given to it, which is what a process holds.
function environmentOf(settings) {
    var held = isOptions(settings.env) ? settings.env : (globalThis.process || {}).env;
    var given = {};
    if (held === null || held === undefined) {
        return given;
    }
    var names = Object.keys(held);
    for (var index = 0; index < names.length; index += 1) {
        var value = held[names[index]];
        if (typeof value === 'string') {
            given[names[index]] = value;
        } else if (typeof value === 'number' || typeof value === 'boolean') {
            given[names[index]] = String(value);
        }
    }
    return given;
}

// What the caller handed the child on its standard input, as the text the program reads.
function inputOf(settings) {
    var held = settings.input;
    if (held === null || held === undefined) {
        return '';
    }
    return Buffer.isBuffer(held) ? held.toString('utf8') : String(held);
}

// One stream of a child as the caller asked for it: the BYTES by default, which is what the
// synchronous entry points answer, and text in the encoding `options.encoding` names.
function asBytes(text, settings) {
    var encoding = settings.encoding;
    if (encoding === undefined || encoding === null || encoding === 'buffer') {
        return Buffer.from(text, 'utf8');
    }
    return Buffer.from(text, 'utf8').toString(encoding);
}

// The same stream as the ASYNCHRONOUS entry points answer it: text, since those default to
// utf8, and bytes only where the caller asked for them.
function asText(text, settings) {
    var encoding = settings.encoding;
    if (encoding === 'buffer' || encoding === null) {
        return Buffer.from(text, 'utf8');
    }
    if (typeof encoding === 'string' && encoding !== '') {
        return Buffer.from(text, 'utf8').toString(encoding);
    }
    return text;
}

// Whether the three descriptors of a child are PIPES the caller reads and writes, which is
// what they are unless `options.stdio` asks for something this environment does not connect.
function piped(settings) {
    var asked = settings.stdio;
    if (asked === undefined || asked === null) {
        return [true, true, true];
    }
    var one = function (value) {
        return value === undefined || value === null || value === 'pipe' || value === 'overlapped';
    };
    if (Array.isArray(asked)) {
        return [one(asked[0]), one(asked[1]), one(asked[2])];
    }
    var all = one(asked);
    return [all, all, all];
}

// ------------------------------------------------------- the files of this environment

// `path` as ONE absolute path with no empty, `.` or `..` segment left in it — `null` for
// anything that is not an absolute path at all. Every decision about WHERE a path is is made
// on this form and nothing else: a path is a key of this environment's own filesystem, and two
// spellings of one path must not be able to answer two different questions about which root it
// is under. It is the PATH module's own normalisation ([`paths`]), which is where this runtime
// states what a path means, and `..` above the root resolves to the root there as it does on a
// machine.
function resolvedPath(value) {
    if (typeof value !== 'string' || value.charAt(0) !== '/') {
        return null;
    }
    var held = paths.normalize(value);
    return held.length > 1 && held.charAt(held.length - 1) === '/'
        ? held.slice(0, held.length - 1)
        : held;
}

// What the file at `path` holds, as the text a program works over — `null` for a file whose
// bytes are not text, or one longer than one file of this tree may be, neither of which is
// something this environment's own shell performs work over.
function fileText(path) {
    var held;
    try {
        held = fs.readFileSync(path);
    } catch (error) {
        return null;
    }
    if (held.length > MAX_FILE_BYTES) {
        return null;
    }
    var text = held.toString('utf8');
    return Buffer.byteLength(text, 'utf8') === held.length ? text : null;
}

// Collect the files and directories under `path`, in path order, within the bounds.
function walk(path, tree, depth) {
    if (depth <= 0) {
        return;
    }
    var names;
    try {
        names = fs.readdirSync(path);
    } catch (error) {
        return;
    }
    tree.directories.push(path);
    names.sort();
    for (var index = 0; index < names.length; index += 1) {
        var entry = paths.join(path, names[index]);
        var directory = false;
        try {
            directory = fs.statSync(entry).isDirectory();
        } catch (error) {
            continue;
        }
        if (directory) {
            walk(entry, tree, depth - 1);
            continue;
        }
        if (tree.count >= MAX_TREE_FILES || tree.held >= MAX_TREE_BYTES) {
            continue;
        }
        var text = fileText(entry);
        if (text === null) {
            continue;
        }
        tree.held += text.length;
        tree.count += 1;
        tree.files[entry] = text;
    }
}

// The filesystem of this execution environment a child runs over: the files and the
// directories of its mounts and of its ephemeral storage.
function environmentTree() {
    var tree = { files: {}, directories: [], held: 0, count: 0 };
    for (var index = 0; index < ROOTS.length; index += 1) {
        walk(ROOTS[index], tree, MAX_TREE_DEPTH);
    }
    return tree;
}

// The path of this environment's EPHEMERAL STORAGE that `path` names, and `null` for a path
// that names anything else — that storage being the one writable place a child's work is kept.
// Decided on the RESOLVED path, so no spelling of one reaches another root, and answered as
// that resolved path, which is what is then written.
function inStorage(path) {
    var held = resolvedPath(path);
    if (held === null || !(held === TMP_ROOT || held.indexOf(TMP_ROOT + '/') === 0)) {
        return null;
    }
    return held;
}

// Put what the child WROTE on this environment's own ephemeral storage, through that
// storage's own writes — so a child's file is charged against the size the function
// configured exactly as the handler's own file is. Only `/tmp` is writable, so only what the
// program left there is applied, and a write that storage will not take is one the child's
// work did not leave behind.
function applyWrites(written, sent) {
    var kept = Object.create(null);
    var left = Object.keys(written).sort();
    for (var index = 0; index < left.length; index += 1) {
        var path = inStorage(left[index]);
        if (path === null) {
            continue;
        }
        kept[path] = true;
        var text = written[left[index]];
        if (sent[path] === text) {
            continue;
        }
        try {
            fs.mkdirSync(paths.dirname(path), { recursive: true });
            fs.writeFileSync(path, text);
        } catch (error) {
            continue;
        }
    }
    var seeded = Object.keys(sent).sort();
    for (var at = 0; at < seeded.length; at += 1) {
        var one = inStorage(seeded[at]);
        if (one === null || kept[one] === true) {
            continue;
        }
        try {
            fs.unlinkSync(one);
        } catch (error) {
            continue;
        }
    }
}

// ------------------------------------------------------------------ performing a child

// Perform ONE program of this execution environment and answer what it came to: a child that
// RAN (its id, its status and its two streams) or the failure of one that never started.
//
// `plan` is the file that would be executed, the arguments beside it and the command LINE a
// shell invocation carries; `syscall` is the call the caller made, which is what a failure
// names.
function performed(plan, settings, input, syscall) {
    var tree = environmentTree();
    var asked = {
        cwd: directoryOf(settings),
        environment: environmentOf(settings),
        files: tree.files,
        directories: tree.directories,
        readOnlyRoots: READ_ONLY_ROOTS
    };
    if (plan.line !== null) {
        asked.program = plan.line;
    } else {
        asked.argv = [plan.file].concat(plan.args);
    }
    if (input !== '') {
        asked.input = input;
    }
    var answered;
    try {
        answered = JSON.parse(host().child(JSON.stringify(asked)));
    } catch (error) {
        answered = { started: false };
    }
    if (answered.started !== true) {
        return {
            started: false,
            error: notStarted(syscall, plan.file, plan.args, answered.failure)
        };
    }
    applyWrites(answered.files || {}, tree.files);
    var ceiling = bufferCeiling(settings);
    var out = typeof answered.stdout === 'string' ? answered.stdout : '';
    var errors = typeof answered.stderr === 'string' ? answered.stderr : '';
    // "The largest amount of data in bytes allowed on stdout or stderr. If exceeded, the child
    // process is terminated and any output is truncated": what the caller takes is capped
    // here, and WHICH stream went over is reported through the entry point's own channel.
    var over = null;
    if (Buffer.byteLength(out, 'utf8') > ceiling) {
        over = 'stdout';
        out = truncated(out, ceiling);
    } else if (Buffer.byteLength(errors, 'utf8') > ceiling) {
        over = 'stderr';
        errors = truncated(errors, ceiling);
    }
    return {
        started: true,
        pid: answered.pid,
        status: typeof answered.status === 'number' ? answered.status : 0,
        stdout: out,
        stderr: errors,
        over: over
    };
}

// How much of a child's output its caller takes: `options.maxBuffer`, or the mebibyte node
// takes when the caller names none.
function bufferCeiling(settings) {
    var asked = settings.maxBuffer;
    return typeof asked === 'number' && asked >= 0 && isFinite(asked)
        ? asked
        : MAX_BUFFER_BYTES;
}

// `text` cut to the first `ceiling` BYTES of it, which is what a truncated stream carries.
function truncated(text, ceiling) {
    return Buffer.from(text, 'utf8').slice(0, ceiling).toString('utf8');
}

// The failure node reports for a child whose output is larger than its caller takes.
function tooMuchOutput(stream) {
    var error = new RangeError(stream + ' maxBuffer length exceeded');
    error.code = 'ERR_CHILD_PROCESS_STDIO_MAXBUFFER';
    return error;
}

// The command a failure names: the line a shell invocation carried, or the program and its
// arguments joined as node joins them.
function commandOf(plan, taken) {
    if (plan.line !== null) {
        return plan.line;
    }
    return [taken.file].concat(taken.args).join(' ');
}

// What a SYNCHRONOUS entry point throws for a child that ran and exited with a status its
// caller asked about: "Command failed: <command>", with the child's own error output after it
// and everything the child came to on the error itself.
function commandFailed(command, ran, settings) {
    var message = 'Command failed: ' + command;
    if (ran.stderr !== '') {
        message += '\n' + ran.stderr;
    }
    var error = new Error(message);
    error.status = ran.status;
    error.signal = null;
    error.pid = ran.pid;
    error.stdout = asBytes(ran.stdout, settings);
    error.stderr = asBytes(ran.stderr, settings);
    error.output = [null, error.stdout, error.stderr];
    return error;
}

// What an ASYNCHRONOUS entry point hands its callback for the same child: node words the
// message the same way and carries the status in `code`.
function callbackFailure(command, ran) {
    var error = new Error('Command failed: ' + command + '\n' + ran.stderr);
    error.code = ran.status;
    error.killed = false;
    error.signal = null;
    error.cmd = command;
    return error;
}

// ------------------------------------------------------------------ the child

// One child process as a node program holds it.
function ChildProcess() {
    EventEmitter.call(this);
    this.stdin = null;
    this.stdout = null;
    this.stderr = null;
    this.stdio = [null, null, null];
    this.pid = undefined;
    this.exitCode = null;
    this.signalCode = null;
    this.killed = false;
    this.connected = false;
    this.spawnfile = undefined;
    this.spawnargs = [];
}

inherit(ChildProcess, EventEmitter);

// "Returns true if the signal was delivered": a child of this environment is finished as soon
// as it has run, so there is never one left to signal.
ChildProcess.prototype.kill = function () {
    return false;
};

ChildProcess.prototype.send = function () {
    return false;
};

ChildProcess.prototype.disconnect = function () {
    return undefined;
};

ChildProcess.prototype.ref = function () {
    return this;
};

ChildProcess.prototype.unref = function () {
    return this;
};

function newChild(file, args) {
    var child = new ChildProcess();
    child.spawnfile = file;
    child.spawnargs = [file].concat(args);
    return child;
}

// Report a child that never started through the channels an ASYNCHRONOUS entry point reports
// one through — deferred, because a node program attaches its handlers to the child it has
// just been handed, and those are the handlers the failure is reported to.
function reportNotStarted(child, error, callback, settings) {
    child.stdin = null;
    child.stdout = null;
    child.stderr = null;
    child.stdio = [null, null, null];
    if (callback !== null) {
        callback(error, asText('', settings), asText('', settings));
    }
    if (child.listenerCount('error') > 0) {
        child.emit('error', error);
    } else if (callback === null) {
        // An `error` nothing listened for is the program's own failure, the way node reports
        // an unhandled one.
        Promise.reject(error);
    }
    child.emit('close', null, null);
}

// Report a child that RAN: its id and status on the child object, its output on the two
// streams the caller reads, and then the events node ends a child with.
function reportRan(child, ran, callback, settings, command) {
    child.pid = ran.pid;
    child.exitCode = ran.status;
    child.signalCode = null;
    child.emit('spawn');
    if (child.stdout !== null) {
        if (ran.stdout !== '') {
            child.stdout.push(asText(ran.stdout, settings));
        }
        child.stdout.push(null);
    }
    if (child.stderr !== null) {
        if (ran.stderr !== '') {
            child.stderr.push(asText(ran.stderr, settings));
        }
        child.stderr.push(null);
    }
    if (callback !== null) {
        // What the callback is handed: the output that went over the caller's own ceiling is
        // reported as that, and a status the caller asked about as the command that failed.
        var failure = null;
        if (ran.over !== null) {
            failure = tooMuchOutput(ran.over);
        } else if (ran.status !== 0) {
            failure = callbackFailure(command, ran);
        }
        callback(failure, asText(ran.stdout, settings), asText(ran.stderr, settings));
    }
    Promise.resolve().then(function () {
        child.emit('exit', ran.status, null);
        child.emit('close', ran.status, null);
    });
}

// Start one child ASYNCHRONOUSLY: the caller is handed the child object and the three pipes
// it reads and writes, and the program itself is performed once the caller is done writing to
// its standard input — when that stream is closed, or on the first turn of the loop after it
// was started.
function started(plan, taken, syscall) {
    var child = newChild(plan.file, plan.args);
    var connected = piped(taken.settings);
    var fed = [];
    var run = function () {
        if (child._performed) {
            return;
        }
        child._performed = true;
        var input = fed.length === 0 ? inputOf(taken.settings) : fed.join('');
        var ran = performed(plan, taken.settings, input, syscall);
        if (!ran.started) {
            reportNotStarted(child, ran.error, taken.callback, taken.settings);
            return;
        }
        reportRan(child, ran, taken.callback, taken.settings, commandOf(plan, taken));
    };
    child._performed = false;
    if (connected[0]) {
        child.stdin = new streams.Writable({
            write: function (chunk, encoding, done) {
                fed.push(Buffer.isBuffer(chunk) ? chunk.toString('utf8') : String(chunk));
                done();
            },
            final: function (done) {
                done();
                run();
            }
        });
    }
    if (connected[1]) {
        child.stdout = new streams.Readable();
    }
    if (connected[2]) {
        child.stderr = new streams.Readable();
    }
    child.stdio = [child.stdin, child.stdout, child.stderr];
    Promise.resolve().then(run);
    return child;
}

// ------------------------------------------------------------------ the entry points

function spawn(file, first, second) {
    var taken = read(file, first, second);
    return started(shelled(taken), taken, 'spawn');
}

// "Will not return until the child process has fully closed": the program is performed here,
// so what is answered is everything it came to — the two streams, the status and the id —
// or, for a child that never started, the failure in `error` with nothing else stated.
function spawnSync(file, first, second) {
    var taken = read(file, first, second);
    var plan = shelled(taken);
    var ran = performed(plan, taken.settings, inputOf(taken.settings), 'spawnSync');
    if (!ran.started) {
        return {
            pid: undefined,
            output: null,
            stdout: null,
            stderr: null,
            status: null,
            signal: null,
            error: ran.error
        };
    }
    var out = asBytes(ran.stdout, taken.settings);
    var errors = asBytes(ran.stderr, taken.settings);
    return {
        pid: ran.pid,
        output: [null, out, errors],
        stdout: out,
        stderr: errors,
        status: ran.status,
        signal: null,
        // The output a child wrote past what its caller takes is truncated, and the stream it
        // went over on is what the result reports for it.
        error: ran.over === null ? undefined : tooMuchOutput(ran.over)
    };
}

function exec(command, first, second) {
    var taken = read(command, first, second);
    return started(asLine(taken), taken, 'spawn');
}

// The synchronous forms THROW: "if the process times out or has a non-zero exit code, this
// method will throw" — and a child that never started is reported the same way.
function execSync(command, first) {
    var taken = read(command, first);
    var plan = asLine(taken);
    var ran = performed(plan, taken.settings, inputOf(taken.settings), 'spawnSync');
    if (!ran.started) {
        throw ran.error;
    }
    if (ran.over !== null) {
        throw tooMuchOutput(ran.over);
    }
    if (ran.status !== 0) {
        throw commandFailed(commandOf(plan, taken), ran, taken.settings);
    }
    return asBytes(ran.stdout, taken.settings);
}

function execFile(file, first, second, third) {
    var taken = read(file, first, second, third);
    return started(shelled(taken), taken, 'spawn');
}

function execFileSync(file, first, second) {
    var taken = read(file, first, second);
    var plan = shelled(taken);
    var ran = performed(plan, taken.settings, inputOf(taken.settings), 'spawnSync');
    if (!ran.started) {
        throw ran.error;
    }
    if (ran.over !== null) {
        throw tooMuchOutput(ran.over);
    }
    if (ran.status !== 0) {
        throw commandFailed(commandOf(plan, taken), ran, taken.settings);
    }
    return asBytes(ran.stdout, taken.settings);
}

// `fork` runs the node executable itself on the module it names, so the file it executes is
// the interpreter this runtime runs — a program this emulator has no engine for, which is
// what such a call is reported as.
function fork(modulePath, first, second) {
    var taken = read(modulePath, first, second);
    var interpreter = globalThis.process && globalThis.process.execPath
        ? globalThis.process.execPath
        : 'node';
    var plan = {
        file: interpreter,
        args: [taken.file].concat(taken.args),
        line: null
    };
    return started(plan, taken, 'spawn');
}

module.exports = {
    ChildProcess: ChildProcess,
    spawn: spawn,
    spawnSync: spawnSync,
    exec: exec,
    execSync: execSync,
    execFile: execFile,
    execFileSync: execFileSync,
    fork: fork,
};
"##;
