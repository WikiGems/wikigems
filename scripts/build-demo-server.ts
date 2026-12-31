import { $ } from "bun";
import { copyFile, mkdir } from "node:fs/promises";
import { join } from "node:path";

await $`bun scripts/fetch-test-programs.ts`;
await $`task build:program`;
await $`cargo build --release --locked -p wikigems-demo-server`;

const target = process.env.CARGO_TARGET_DIR ?? "target";
const out = "dist/demo-server";
await mkdir(out, { recursive: true });
await copyFile(
  join(target, "release/wikigems-demo-server"),
  join(out, "wikigems-demo-server"),
);
await copyFile(
  join(target, "deploy/wikigems_program.so"),
  join(out, "wikigems_program.so"),
);
await copyFile(
  "programs/wikigems/tests/fixtures/mpl_core.so",
  join(out, "mpl_core.so"),
);
await $`install -m 755 apps/demo-server/start.sh ${out}/start`;
