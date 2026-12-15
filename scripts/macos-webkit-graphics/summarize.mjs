#!/usr/bin/env node
// Renders the aggregate tables of docs/qa/macos-webkit-graphics-attribution.md
// from run-probe.mjs JSON outputs. Usage: node summarize.mjs run-a.json [run-b.json ...]
import { readFileSync } from "node:fs";
import { basename } from "node:path";

const mib = (b) => (b === null || b === undefined || Number.isNaN(b) ? "n/a" : (b / 1048576).toFixed(1));
const OWNED = "owned unmapped (graphics)";
const FP_OWNED = "Owned physical footprint (unmapped) (graphics)";

for (const file of process.argv.slice(2)) {
  const { meta, samples } = JSON.parse(readFileSync(file, "utf8"));
  console.log(`\n### ${meta.page} (${basename(file)}; ${meta.rows} rows, ${meta.window}, scale ${samples[0]?.window.backing_scale})\n`);
  console.log(
    "| Sample | t (s) | CA layers / with contents | Active backing est. (MiB) | Rendered rows / DOM nodes | WC footprint vmmap → footprint (MiB) | WC owned-unmapped gfx: vmmap dirty / footprint dirty / reclaimable (MiB) | GPU-mapped IOSurfaces: count, non-volatile, volatile (MiB) | Kept since peak mark | GPU / UI footprint (MiB) |"
  );
  console.log("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |");
  for (const s of samples) {
    const wc = s.processes.webcontent ?? {};
    const gpu = s.processes.gpu ?? {};
    const ui = s.processes.ui ?? {};
    const owned = wc.graphics_regions?.[OWNED];
    const fpo = wc.footprint_tool?.categories?.[FP_OWNED];
    const ios = gpu.mapped_surfaces?.IOSurface;
    const n = ios?.purge?.N, v = ios?.purge?.V;
    const surv = gpu.iosurface_survival;
    console.log(
      `| ${s.label} | ${s.t_s} | ${s.layers.layers} / ${s.layers.with_contents} | ${mib(s.layers.contents_rgba8_estimate_bytes)} | ` +
        `${s.dom?.timeline_rendered ?? "n/a"} / ${s.dom?.dom_nodes ?? "n/a"} | ${mib(wc.footprint)} → ${mib(wc.footprint_tool?.footprint)} | ` +
        `${mib(owned?.dirty)} / ${mib(fpo?.dirty)} / ${mib(fpo?.reclaimable)} | ` +
        `${ios?.count ?? 0}, ${mib(n?.virtual ?? 0)}, ${mib(v?.virtual ?? 0)} | ` +
        `${surv?.kept_from_peak_mark ?? "–"}${surv?.peak_mark_size ? `/${surv.peak_mark_size}` : ""} | ${mib(gpu.footprint)} / ${mib(ui.footprint)} |`
    );
  }
  const reasons = (s) =>
    Object.entries(s.dom?.reasons ?? {})
      .map(([k, r]) => `${k} ${r.count} (${(r.visible_area / 1e3).toFixed(0)}k pt² visible)`)
      .join(", ");
  const peak = samples.find((s) => s.label === "high_usage.peak_mark");
  const last = samples.at(-1);
  console.log(`\nCompositing candidates at peak mark: ${reasons(peak) || "none"}`);
  console.log(`Compositing candidates after leaving (${last.label}): ${reasons(last) || "none"}`);
  console.log(`Layer classes at peak: ${JSON.stringify(peak.layers.classes)}; after leaving: ${JSON.stringify(last.layers.classes)}`);
  console.log(`Helper PIDs stable across all samples: ${samples.every((s) => s.pids_stable)}; WebContent terminations: ${meta.events}`);
  console.log(`Window visible (not occluded) in every sample: ${samples.every((s) => s.window.occlusion_visible)}; visibilityState: ${[...new Set(samples.map((s) => s.dom?.visibility))].join(",")}`);
  console.log(`Capabilities: ${JSON.stringify(meta.capabilities ?? {})}`);
}
