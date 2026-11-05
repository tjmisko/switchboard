"use strict";
const fs = require("node:fs"), path = require("node:path"), os = require("node:os"), http = require("node:http");
const { spawn, execFileSync } = require("node:child_process");
const assert = require("node:assert/strict");
const { adaptSwitchboardTimeline } = require("../web/backend.js");
const root = path.resolve(__dirname, "..");
function driver() {
  if (process.env.PLAYWRIGHT_MODULE) return require(process.env.PLAYWRIGHT_MODULE);
  try { return require("playwright"); } catch (_) {}
  const cache = path.join(os.homedir(), ".npm/_npx");
  for (const entry of fs.readdirSync(cache)) {
    const module = path.join(cache, entry, "node_modules/playwright");
    if (fs.existsSync(path.join(module, "package.json"))) return require(module);
  }
  throw Error("Install playwright or set PLAYWRIGHT_MODULE");
}
function executable() {
  if (process.env.PLAYWRIGHT_CHROMIUM) return process.env.PLAYWRIGHT_CHROMIUM;
  const cache = path.join(os.homedir(), ".cache/ms-playwright");
  for (const entry of fs.readdirSync(cache).filter((name) => name.startsWith("chromium-"))) {
    for (const suffix of ["chrome-linux/chrome", "chrome-linux-arm64/chrome"]) {
      const exe = path.join(cache, entry, suffix);
      if (fs.existsSync(exe)) return exe;
    }
  }
  throw Error("Set PLAYWRIGHT_CHROMIUM to a Chromium executable");
}
const listen = (server) => new Promise((resolve) => server.listen(0, "127.0.0.1", () => resolve(server.address().port)));
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

(async () => {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "dashboard-"));
  const date = new Date(); date.setDate(date.getDate() - 1);
  const day = `${date.getFullYear()}-${String(date.getMonth() + 1).padStart(2,"0")}-${String(date.getDate()).padStart(2,"0")}`;
  execFileSync("python3", [path.join(root, "tests/seed-dashboard.py"), path.join(tmp,"state"), day, String(process.pid)]);
  const probe = http.createServer(); const port = await listen(probe); await new Promise((r) => probe.close(r));
  const env = { ...process.env, SWITCHBOARD_RUNTIME_DIR: path.join(tmp,"run"), SWITCHBOARD_STATE_DIR: path.join(tmp,"state"), SWITCHBOARD_CLAUDE_PROJECTS: path.join(tmp,"projects"), SWITCHBOARD_DASHBOARD_SETTINGS: path.join(tmp,"settings.json"), SWITCHBOARD_LISTEN: `127.0.0.1:${port}` };
  const daemon = spawn(path.join(root,"target/debug/switchboard"), [], { env, stdio:["ignore","ignore","pipe"] });
  let errors = ""; daemon.stderr.on("data", (data) => { errors += data; });
  let browser, reference;
  try {
    const base = `http://127.0.0.1:${port}`;
    for (let i=0;;i++) { try { if ((await fetch(base+"/api/settings")).ok) break; } catch (_) {} if (i>100) throw Error(errors || "daemon startup timeout"); await sleep(50); }
    const source = process.env.SWITCHBOARD_DASHBOARD_WEB || path.join(os.homedir(),"Projects/dashboard/web");
    reference = http.createServer(async (req,res) => {
      const url = new URL(req.url, "http://localhost");
      if (url.pathname === "/api/timeline") {
        const raw = await (await fetch(base + req.url)).json();
        res.setHeader("Content-Type","application/json"); res.end(JSON.stringify(adaptSwitchboardTimeline(raw))); return;
      }
      const optional = { "/api/settings": {away_after_ms:300000,switch_recovery_ms:90000,switch_flicker_ms:500,min_engage_ms:15000}, "/api/flags":{flags:{}}, "/api/plan":{available:false}, "/api/summaries":{sessions:{}}, "/api/memory":{}, "/api/billing":{} };
      if (url.pathname in optional) { res.setHeader("Content-Type","application/json"); res.end(JSON.stringify(optional[url.pathname])); return; }
      const name = url.pathname === "/" ? "index.html" : url.pathname.slice(1);
      if (!/^[a-z.-]+$/.test(name) || !fs.existsSync(path.join(source,name))) { res.writeHead(404); res.end(); return; }
      res.setHeader("Content-Type", name.endsWith(".js") ? "text/javascript" : name.endsWith(".css") ? "text/css" : name.endsWith(".svg") ? "image/svg+xml" : "text/html");
      res.end(fs.readFileSync(path.join(source,name)));
    });
    const referencePort = await listen(reference);
    browser = await driver().chromium.launch({ executablePath:executable(), headless:true });
    const context = await browser.newContext({viewport:{width:1440,height:1000},colorScheme:"dark"});
    const original = await context.newPage(), page = await context.newPage();
    const failures = [], requests = [];
    page.on("pageerror", (error) => failures.push(error.message));
    page.on("response", (response) => { if(response.status()>=400) failures.push(`${response.status()} ${response.url()}`); requests.push(response.status()); });
    await original.goto(`http://127.0.0.1:${referencePort}/?day=${day}`);
    await page.goto(`${base}/?day=${day}`);
    await Promise.all([original.waitForSelector(".name-seg"), page.waitForSelector(".name-seg")]);
    await sleep(2200);
    const geometry = (p) => p.evaluate(() => ({width:document.getElementById("timeline").getAttribute("width"),height:document.getElementById("timeline").getAttribute("height"),names:[...document.querySelectorAll(".name-seg-label")].map((n)=>n.textContent),bars:[...document.querySelectorAll(".subagent-bar")].map((n)=>[n.getAttribute("x"),n.getAttribute("width"),n.getAttribute("fill")])}));
    assert.deepEqual(await geometry(page),await geometry(original));
    const artifacts=path.join(root,"artifacts/dashboard");fs.mkdirSync(artifacts,{recursive:true});
    const baseline=await original.locator("#timeline-section").screenshot({path:path.join(artifacts,"reference-chart.png"),animations:"disabled"});
    const migrated=await page.locator("#timeline-section").screenshot({path:path.join(artifacts,"ported-chart.png"),animations:"disabled"});
    await page.screenshot({path:path.join(artifacts,"dashboard.png"),fullPage:true});
    assert.match(await page.locator("#card-tokens").innerText(), /tokens/i);
    await page.locator("#view-line").click(); await page.waitForFunction(()=>document.getElementById("timeline-section").classList.contains("view-line"));
    await page.locator("#view-projects").click(); await page.waitForFunction(()=>document.getElementById("projects").textContent.length>0);
    await page.locator("#view-sessions").click();
    await page.locator(".name-seg").first().click(); await page.waitForFunction(()=>!document.getElementById("popout").hidden);
    assert.match(await page.locator("#popout").innerText(), /identity/i);
    await page.keyboard.press("Escape");
    await page.locator(".name-seg").first().click({button:"right"}); await page.waitForFunction(()=>!document.getElementById("ctxmenu").hidden);
    assert.equal(await page.locator("#ctxmenu button").count(),1);
    await page.keyboard.press("Escape");
    await page.locator("#date-field").click(); await page.waitForFunction(()=>!document.getElementById("calendar").hidden);
    await page.keyboard.press("ArrowLeft");await page.keyboard.press("Enter");
    await page.waitForFunction((expected)=>document.getElementById("day").value!==expected, day);
    await page.locator("#theme-toggle").click();assert.equal(await page.locator("html").getAttribute("data-theme"),"light");
    await page.setViewportSize({width:900,height:800});
    await page.goto(`${base}/states.html`);await page.waitForSelector("#machine-svg .mnode");
    await page.locator('[data-preset="waiting"]').click();
    assert.match(await page.locator("#sb-out").innerText(),/permission/i);
    assert.deepEqual(failures,[]);
    console.log(JSON.stringify({passed:true,chartGeometryMatches:true,chartPixelsMatch:baseline.equals(migrated),views:["sessions","line","projects"],checks:["tokens","popout","context menu","calendar","theme","resize","field guide"],artifacts},null,2));
  } finally {
    if(browser)await browser.close(); if(reference)await new Promise((r)=>reference.close(r));
    daemon.kill("SIGTERM");await new Promise((r)=>daemon.once("exit",r));
    fs.rmSync(tmp,{recursive:true,force:true});
  }
})().catch((error)=>{console.error(error);process.exitCode=1;});
