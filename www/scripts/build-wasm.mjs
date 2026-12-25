// Builds the `tessera` command for the browser: public/wasm/tessera.wasm.gz.
//
//   bun run wasm [revision]
//
// Builds a committed revision (HEAD by default) from a scratch copy, so
// uncommitted work is never touched or published. wasi.patch holds the few
// lines WASI needs; if it stops applying, update the patch. Takes a few
// minutes. Requires: rustup target add wasm32-wasip1
import { $ } from "bun";
import { mkdtemp, rm } from "node:fs/promises";
import { homedir, tmpdir } from "node:os";
import { join, resolve } from "node:path";

const www = resolve(import.meta.dir, "..");
const repo = resolve(www, "..");
const target = join(repo, "target/wasm-site");
const revision = (await $`git -C ${repo} rev-parse --short ${process.argv[2] ?? "HEAD"}`.text()).trim();

const source = await mkdtemp(join(tmpdir(), "tessera-wasm-"));
try {
  await $`git -C ${repo} archive ${revision} | tar -x -C ${source}`;
  await $`git apply ${join(import.meta.dir, "wasi.patch")}`.cwd(source);
  await $`cargo build --release --locked --no-default-features --bin tessera --target wasm32-wasip1`.cwd(source).env({
    ...process.env,
    // The copy has a mise.toml, which mise would otherwise refuse to load.
    MISE_TRUSTED_CONFIG_PATHS: source,
    CARGO_TARGET_DIR: target,
    CARGO_PROFILE_RELEASE_OPT_LEVEL: "s",
    CARGO_PROFILE_RELEASE_LTO: "true",
    CARGO_PROFILE_RELEASE_CODEGEN_UNITS: "1",
    CARGO_PROFILE_RELEASE_PANIC: "abort",
    CARGO_PROFILE_RELEASE_STRIP: "true",
    // Keep local paths out of the published binary.
    RUSTFLAGS: `--remap-path-prefix=${homedir()}=~ --remap-path-prefix=${source}=tessera`,
  });
} finally {
  await rm(source, { recursive: true, force: true });
}

const wasm = await Bun.file(join(target, "wasm32-wasip1/release/tessera.wasm")).bytes();
const packed = Bun.gzipSync(wasm, { level: 9 });
const megabytes = (packed.length / 1e6).toFixed(1);
await Bun.write(join(www, "public/wasm/tessera.wasm.gz"), packed);
await Bun.write(join(www, "src/data/wasm.json"), `${JSON.stringify({ revision, megabytes }, null, 1)}\n`);
console.log(`Tessera ${revision}: ${megabytes} MB compressed`);
