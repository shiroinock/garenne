// SVG を、同じ名前の PNG にする(Playwright の Chromium で写す。2倍の細かさ)
//   node png.cjs a.svg b.svg …
const { chromium } = require("playwright");
const fs = require("fs");
const path = require("path");

(async () => {
  const browser = await chromium.launch();
  for (const file of process.argv.slice(2)) {
    const [, w, h] = fs.readFileSync(file, "utf8").match(/viewBox="0 0 (\d+) (\d+)"/);
    const page = await browser.newPage({ viewport: { width: +w, height: +h }, deviceScaleFactor: 2 });
    await page.goto("file://" + path.resolve(file));
    await page.screenshot({ path: file.replace(/\.svg$/, ".png") });
    await page.close();
  }
  await browser.close();
})();
