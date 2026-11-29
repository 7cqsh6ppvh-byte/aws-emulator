// SPDX-License-Identifier: CC0-1.0

//! `module`: the loader itself, as a module a program imports.
//!
//! "The `node:module` module provides general utility methods when interacting with
//! instances of `Module`": it is the module system reflected back to the program, and its
//! one indispensable member is the bridge from an ES module to the CommonJS resolver —
//! "`module.createRequire(filename)` … Returns: `<require>` Require function", where
//! `filename` is the "filename to be used to construct the require function. Must be a
//! file URL object, file URL string, or absolute path string". An ESM handler that must
//! load a CommonJS dependency has no `require` in scope and builds one with it, so this
//! module is what makes such a handler initialise at all.
//!
//! Nothing here resolves anything of its own: the require it hands back is THE require a
//! module at that path is given by the loader ([`super::super::runtime`]'s `requireFrom`),
//! so a specifier it resolves is resolved against that file's own directory, against the
//! same mounts, and a specifier it cannot resolve throws the same `MODULE_NOT_FOUND` naming
//! the module that could not be found — never this one. Whether a name is a builtin is the
//! loader's own answer too, and the names it reports are the core modules this runtime
//! supplies ([`super::CORE_MODULES`]) and no others.

/// `module`: the require a program builds for a file of its own, and what this runtime
/// answers about the modules it supplies.
pub(super) const MODULE_SOURCE: &str = r##"
'use strict';

var runtime = globalThis.__lambdaRuntime;

// "Must be a file URL object, file URL string, or absolute path string": a URL object is
// read through its own `href`, which is the string form of the same value, and anything
// else is handed on as it was given so the refusal below names what the caller sent.
function pathOf(filename) {
    if (filename !== null && filename !== undefined && typeof filename === 'object'
        && typeof filename.href === 'string') {
        return filename.href;
    }
    return filename;
}

// The refusal node answers a `filename` that names no absolute path with.
function invalidFilename(filename) {
    var error = new TypeError(
        'The argument \'filename\' must be a file URL object, file URL string, or '
            + 'absolute path string. Received ' + inspectValue(filename)
    );
    error.code = 'ERR_INVALID_ARG_VALUE';
    return error;
}

// The value as a refusal of node's quotes it: the text of a string in quotes, and the
// value's own rendering otherwise.
function inspectValue(value) {
    if (typeof value === 'string') {
        return JSON.stringify(value);
    }
    if (value === null || value === undefined) {
        return String(value);
    }
    try {
        return require('util').inspect(value);
    } catch (error) {
        return String(value);
    }
}

// "module.createRequire(filename)": the require a module AT that file is given, which is
// what resolves this program's own CommonJS dependencies from that file's directory.
function createRequire(filename) {
    var named = pathOf(filename);
    var required = typeof named === 'string' ? runtime.createRequire(named) : null;
    if (required === null) {
        throw invalidFilename(filename);
    }
    return required;
}

// "module.isBuiltin(moduleName): Returns true if the module is builtin, otherwise returns
// false." The answer is the loader's own resolution of the name, so a module this runtime
// supplies is a builtin under its bare and its `node:` spelling alike.
function isBuiltin(moduleName) {
    return runtime.isBuiltinModule(moduleName) === true;
}

// "module.builtinModules: A list of the names of all modules provided by Node.js" — which
// here is the list of the core modules this runtime supplies, in the order it holds them.
var builtinModules = runtime.builtinModules();

// "The Module object": the constructor the loader's own module instances are of. A program
// reaches it for its statics (`Module.createRequire`, `Module.builtinModules`), which are
// the same functions this module exports, so there is one implementation behind both.
function Module(id, parent) {
    this.id = id === undefined ? '' : String(id);
    this.path = '';
    this.exports = {};
    this.parent = parent === undefined ? null : parent;
    this.filename = null;
    this.loaded = false;
    this.children = [];
    this.paths = [];
}

Module.createRequire = createRequire;
Module.isBuiltin = isBuiltin;
Module.builtinModules = builtinModules;

module.exports = {
    Module: Module,
    createRequire: createRequire,
    isBuiltin: isBuiltin,
    builtinModules: builtinModules,
};
"##;
