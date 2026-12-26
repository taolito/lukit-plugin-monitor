import { fileURLToPath } from "node:url";
import { execSync } from "node:child_process";
import fs from "node:fs";
import path from "node:path";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const sidecarDir = path.join(root, "sidecar");
const outBinDir = path.join(root, "public", "bin");

fs.mkdirSync(outBinDir, { recursive: true });

const platform = process.platform;
const arch = process.arch;

const mapping = {
  "win32-x64": {
    src: "lukit-monitor-sidecar.exe",
    dest: "lukit-monitor-win-x64.exe",
  },
  "darwin-arm64": {
    src: "lukit-monitor-sidecar",
    dest: "lukit-monitor-macos-arm64",
  },
  "darwin-x64": {
    src: "lukit-monitor-sidecar",
    dest: "lukit-monitor-macos-x64",
  },
  "linux-x64": {
    src: "lukit-monitor-sidecar",
    dest: "lukit-monitor-linux-x64",
  },
};

const key = `${platform}-${arch}`;
const target = mapping[key];
if (!target) {
  console.error(`Unsupported host platform for local sidecar build: ${key}`);
  process.exit(1);
}

console.log(`[build-sidecar] Building Rust sidecar for ${key}...`);
execSync("cargo build --release", { cwd: sidecarDir, stdio: "inherit" });

const srcPath = path.join(sidecarDir, "target", "release", target.src);
const destPath = path.join(outBinDir, target.dest);
fs.copyFileSync(srcPath, destPath);
if (platform !== "win32") {
  fs.chmodSync(destPath, 0o755);
}

const sizeKb = (fs.statSync(destPath).size / 1024).toFixed(1);
console.log(`[build-sidecar] Copied -> public/bin/${target.dest} (${sizeKb} KB)`);
