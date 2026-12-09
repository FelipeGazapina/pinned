// Runs chunk argv[2] (1-based) of argv[3] chunks of the hub test binary, by exact test names,
// with 4 threads. Run under with-pg.mjs. Exits with cargo's code.
import { spawnSync } from "node:child_process";

const [chunk, of] = [Number(process.argv[2]), Number(process.argv[3])];
const base = ["test", "--locked", "-p", "pinned-server", "--test", "hub", "--"];
const listed = spawnSync("cargo", [...base, "--list", "--format", "terse"], { encoding: "utf8", maxBuffer: 1 << 26 });
const names = listed.stdout.split("\n").filter((l) => l.endsWith(": test")).map((l) => l.slice(0, -": test".length)).sort();
const size = Math.ceil(names.length / of);
const mine = names.slice((chunk - 1) * size, chunk * size);
console.log(`chunk ${chunk}/${of}: ${mine.length} of ${names.length} tests, ${mine[0]} .. ${mine.at(-1)}`);
const run = spawnSync("cargo", [...base, "--test-threads", "4", "--exact", ...mine], { stdio: "inherit" });
process.exit(run.status ?? 1);
