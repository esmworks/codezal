// Builds the npm package that carries the codezal binary for one platform.
// Usage: node platform-package.mjs <os> <cpu> <binary> <out-dir>
//   os: darwin | linux | win32, cpu: arm64 | x64 (win32: x64 only). The version is taken from
//   npm/codezal/package.json.
import { chmodSync, copyFileSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const [os, cpu, binary, out] = process.argv.slice(2);
if (!os || !cpu || !binary || !out) {
  console.error("usage: node platform-package.mjs <os> <cpu> <binary> <out-dir>");
  process.exit(2);
}
const supported = { darwin: ["arm64", "x64"], linux: ["arm64", "x64"], win32: ["x64"] };
if (!supported[os]?.includes(cpu)) {
  console.error(`unsupported platform ${os} ${cpu}`);
  process.exit(2);
}
const here = dirname(fileURLToPath(import.meta.url));
const main = JSON.parse(readFileSync(join(here, "..", "codezal", "package.json"), "utf8"));
const name = `@esmworks/codezal-${os}-${cpu}`;
if (main.optionalDependencies?.[name] !== main.version) {
  console.error(`${name} ${main.version} is not listed in @esmworks/codezal's optionalDependencies`);
  process.exit(1);
}
// Windows starts a program by its extension, so the binary keeps it there.
const file = `bin/codezal${os === "win32" ? ".exe" : ""}`;
mkdirSync(join(out, "bin"), { recursive: true });
copyFileSync(binary, join(out, file));
chmodSync(join(out, file), 0o755);
copyFileSync(join(here, "..", "codezal", "LICENSE"), join(out, "LICENSE"));
copyFileSync(join(here, "..", "codezal", "NOTICE"), join(out, "NOTICE"));
writeFileSync(
  join(out, "README.md"),
  `# ${name}\n\nThe codezal binary for ${os} ${cpu}. Install \`@esmworks/codezal\` instead; it picks this package.\n`,
);
const pkg = {
  name,
  version: main.version,
  description: `The codezal binary for ${os} ${cpu}`,
  license: main.license,
  homepage: main.homepage,
  repository: main.repository,
  os: [os],
  cpu: [cpu],
  files: [file, "NOTICE"],
  preferUnplugged: true,
};
writeFileSync(join(out, "package.json"), JSON.stringify(pkg, null, 2) + "\n");
console.log(`${name}@${main.version} -> ${out}`);
