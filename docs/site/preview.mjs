// Record docs/site as a scroll-through preview for the README.
//
//   node docs/site/preview.mjs        (needs Playwright with Chromium, and ffmpeg)
//
// Serves docs/site from disk, scrolls it top to bottom in fixed steps, and writes
// docs/site/preview.mp4 and docs/site/preview.gif from the frames.
import { createRequire } from "node:module";
import { execFileSync } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

// createRequire honours NODE_PATH, so a globally installed Playwright works too.
const { chromium } = createRequire(import.meta.url)("playwright");
const here = dirname(fileURLToPath(import.meta.url));
const frames = mkdtempSync(join(tmpdir(), "anytopdf-preview-"));
const launch = process.env.CHROME_PATH ? { executablePath: process.env.CHROME_PATH } : {};
const browser = await chromium.launch(launch);
const page = await browser.newPage({ viewport: { width: 1280, height: 720 }, deviceScaleFactor: 1 });
await page.goto(pathToFileURL(join(here, "index.html")).href);
await page.waitForLoadState("networkidle");

const total = await page.evaluate(() => document.documentElement.scrollHeight - innerHeight);
const count = 420;
for (let i = 0; i <= count; i++) {
  // Ease in and out so the hero and the CTA hold for a moment.
  const t = i / count;
  const eased = t < 0.5 ? 2 * t * t : 1 - Math.pow(-2 * t + 2, 2) / 2;
  await page.evaluate((y) => window.scrollTo(0, y), Math.round(eased * total));
  await page.waitForTimeout(90);
  await page.screenshot({ path: join(frames, `f${String(i).padStart(4, "0")}.png`) });
}
await browser.close();

const input = ["-y", "-loglevel", "error", "-framerate", "24", "-i", join(frames, "f%04d.png")];
execFileSync("ffmpeg", [...input, "-vf", "scale=960:-2", "-c:v", "libx264", "-pix_fmt", "yuv420p",
  "-crf", "28", "-movflags", "+faststart", join(here, "preview.mp4")]);
execFileSync("ffmpeg", [...input, "-vf",
  "fps=12,scale=720:-1:flags=lanczos,split[a][b];[a]palettegen=max_colors=96[p];[b][p]paletteuse=dither=none",
  join(here, "preview.gif")]);
rmSync(frames, { recursive: true, force: true });
console.log("wrote docs/site/preview.mp4 and docs/site/preview.gif");
