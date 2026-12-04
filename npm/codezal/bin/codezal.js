#!/usr/bin/env node
// Starts the native codezal binary from the package that matches this platform. npm installs only that one,
// because each platform package declares its os and cpu.
"use strict";

const { spawn } = require("node:child_process");

const PACKAGES = {
  "darwin arm64": "@esmworks/codezal-darwin-arm64",
  "darwin x64": "@esmworks/codezal-darwin-x64",
  "linux arm64": "@esmworks/codezal-linux-arm64",
  "linux x64": "@esmworks/codezal-linux-x64",
  "win32 x64": "@esmworks/codezal-win32-x64",
};

function fail(message) {
  process.stderr.write(`codezal: ${message}\n`);
  process.exit(1);
}

function binaryPath() {
  if (process.env.CODEZAL_BINARY) {
    return process.env.CODEZAL_BINARY;
  }
  const key = `${process.platform} ${process.arch}`;
  const pkg = PACKAGES[key];
  if (!pkg) {
    fail(`there is no build for ${key} yet; supported: ${Object.keys(PACKAGES).join(", ")}`);
  }
  try {
    return require.resolve(`${pkg}/bin/codezal${process.platform === "win32" ? ".exe" : ""}`);
  } catch {
    fail(
      `${pkg} is not installed. Reinstall without --no-optional or --omit=optional, ` +
        "for example: npm install -g @esmworks/codezal",
    );
  }
}

const child = spawn(binaryPath(), process.argv.slice(2), { stdio: "inherit" });

// Ctrl-C reaches codezal directly (same process group), which decides what it means; this wrapper must not
// exit on it first. Other signals sent to the wrapper alone are passed on.
process.on("SIGINT", () => {});
for (const sig of ["SIGTERM", "SIGHUP"]) {
  process.on(sig, () => {
    if (child.exitCode === null) {
      child.kill(sig);
    }
  });
}

child.on("error", (err) => fail(`cannot start ${err.path || "the binary"}: ${err.message}`));
child.on("exit", (code, signal) => {
  if (signal) {
    process.removeAllListeners(signal);
    process.kill(process.pid, signal);
    return;
  }
  process.exit(code === null ? 1 : code);
});
