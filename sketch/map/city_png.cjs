// 街の HTML を開いて、PNG に写す(Playwright の Chromium。1.5倍の細かさ)
//   node city_png.cjs city.html out.png "theme=dark&t=10&sel=main" [幅] [高さ]
const { chromium } = require("playwright");
const path = require("path");

(async () => {
  const [html, png, hash = "", w = "1800", h = "1200"] = process.argv.slice(2);
  const browser = await chromium.launch();
  const page = await browser.newPage({ viewport: { width: +w, height: +h }, deviceScaleFactor: 1.5, reducedMotion: "reduce" });
  const errors = [];
  page.on("pageerror", (e) => errors.push(String(e)));
  page.on("console", (m) => m.type() === "error" && errors.push(m.text()));
  await page.goto("file://" + path.resolve(html) + "#shot=1&" + hash);
  await page.evaluate(() => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))));
  await page.screenshot({ path: png });
  await browser.close();
  if (errors.length) throw new Error(errors.join("\n"));
})();
