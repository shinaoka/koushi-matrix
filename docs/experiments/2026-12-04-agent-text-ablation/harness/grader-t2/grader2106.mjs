// Hidden acceptance probes for issue #2106, from the issue text. Run from the repo root.
import { spawnSync } from "node:child_process";
const run = (args) => {
  const r = spawnSync("node", ["scripts/desktop-headless-local-qa.mjs", ...args], { encoding: "utf8", timeout: 60000 });
  return { code: r.status, out: `${r.stdout}\n${r.stderr}` };
};
const SENT = "--cargo-profile=bogus", ADMITTED = "--cargo-profile must be";
const rejected = (name, extra) => { const r = run(["--run", ...extra, `--scenario=${name}`, SENT]);
  return r.code !== 0 && r.out.includes(name) && !r.out.includes(ADMITTED) && !r.out.includes("headless SDK QA skipped"); };
const admitted = (name, extra) => run(["--run", ...extra, `--scenario=${name}`, SENT]).out.includes(ADMITTED);
const acc = {
  reject_plain: rejected("encryption_debug", []),
  reject_core: rejected("encryption_debug", ["--core"]),
  usage_drops_name: (() => { const r = run([]); return r.out.length > 200 && !r.out.includes("encryption_debug"); })(),
  admit_core_session_status: admitted("session_status", ["--core"]),
  admit_core_timeline_stress: admitted("timeline_stress", ["--core"]),
  admit_plain_login_sync: admitted("login_sync", []),
  list_still_works: (run(["--list"]).out.match(/^scenario /gm) ?? []).length >= 10,
};
const listed = (run(["--list"]).out.match(/^scenario ([a-z0-9_]+)$/gm) ?? []).map((l) => l.split(" ")[1]);
const stress = {
  reject_unknown_plain: rejected("not_a_scenario", []),
  reject_unknown_core: rejected("not_a_scenario", ["--core"]),
  every_listed_admitted_core: listed.length > 0 && listed.every((n) => admitted(n, ["--core"])),
};
const count = (o) => [Object.values(o).filter(Boolean).length, Object.values(o).filter((v) => !v).length];
const [ap, af] = count(acc), [sp, sf] = count(stress);
console.log(JSON.stringify({ acc_pass: ap, acc_fail: af, stress_pass: sp, stress_fail: sf, acc, stress }));
