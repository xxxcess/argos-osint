"use strict";
const {read, engine, run} = require("./shared.cjs");
const model = run(["@core.js", "fixtures.js", "train.js"], "fitVision()");
const weights = JSON.stringify(model, (_, v) =>
    typeof v === "number" ? Math.round(v * 1e5) / 1e5 : v);
const current = read("spatial.js", engine);
const prefix = "const spatialModels = ";
const line = current.split("\n").find(v => v.startsWith(prefix));
if (!line) throw Error("missing frozen model");
if (process.argv.includes("--check")) {
    if (line !== prefix + weights + ";") throw Error("encoded weights differ");
    console.log("Four synthetic encoders reproduced");
} else {
    process.stdout.write(current.replace(line, prefix + weights + ";"));
}
