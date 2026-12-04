// Fails when the npm package version differs from the Cargo workspace version, so a release cannot ship a
// binary that reports another version than its package.
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..", "..");
const cargo = readFileSync(join(root, "Cargo.toml"), "utf8");
const cargoVersion = cargo.match(/\[workspace\.package\][^[]*?\nversion\s*=\s*"([^"]+)"/)?.[1];
const pkg = JSON.parse(readFileSync(join(root, "npm", "codezal", "package.json"), "utf8"));
const bad = Object.entries(pkg.optionalDependencies).filter(([, v]) => v !== pkg.version);
if (cargoVersion !== pkg.version || bad.length) {
  console.error(`Cargo ${cargoVersion}, npm ${pkg.version}, mismatched optional dependencies: ${JSON.stringify(bad)}`);
  process.exit(1);
}
console.log(`versions agree: ${pkg.version}`);
