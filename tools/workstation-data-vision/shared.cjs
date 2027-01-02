"use strict";
const path = require("node:path");
const fs = require("node:fs");
const vm = require("node:vm");
const engine = path.resolve(__dirname, "../../crates/argos-osint-core/src/analysis/data_vision");
const read = (name, dir = __dirname) => fs.readFileSync(path.join(dir, name), "utf8");
function run(files, experiment) {
    // Only checked-in scripts. Never splice CSV data into executable code.
    const src = files.map(n => n.startsWith("@") ? read(n.slice(1), engine) : read(n));
    return vm.runInThisContext("(() => {\n" + src.join("\n") + "\nreturn " + experiment + ";\n})()");
}
const bundle = ["@core.js", "@spatial.js", "@other.js", "@layout.js", "@scan.js"];
module.exports = {engine, read, run, bundle};
