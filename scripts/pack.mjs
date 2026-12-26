import { fileURLToPath } from "node:url";
import crypto from "node:crypto";
import fs from "node:fs";
import path from "node:path";
import archiver from "archiver";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const distDir = path.join(root, "dist");
const releaseDir = path.join(root, "release");
const manifestPath = path.join(distDir, "manifest.json");

if (!fs.existsSync(manifestPath)) {
  console.error("[pack] dist/manifest.json not found. Run `npm run build` first.");
  process.exit(1);
}

const manifest = JSON.parse(fs.readFileSync(manifestPath, "utf-8"));
const pluginId = manifest.id || "lukit-plugin-monitor";
const version = manifest.version || "0.1.0";

fs.mkdirSync(releaseDir, { recursive: true });

const zipName = `${pluginId}-v${version}.zip`;
const zipPath = path.join(releaseDir, zipName);

await new Promise((resolve, reject) => {
  const output = fs.createWriteStream(zipPath);
  const archive = archiver("zip", { zlib: { level: 9 } });

  output.on("close", resolve);
  archive.on("error", reject);

  archive.pipe(output);
  archive.directory(distDir, false);
  archive.finalize();
});

const buf = fs.readFileSync(zipPath);
const sha256 = crypto.createHash("sha256").update(buf).digest("hex");
const sizeKb = (buf.length / 1024).toFixed(1);

console.log(`[pack] Created ${zipName} (${sizeKb} KB)`);
console.log(`[pack] SHA-256: ${sha256}`);
