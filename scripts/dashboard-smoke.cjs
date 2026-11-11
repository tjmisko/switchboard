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
  for (const entry of fs.existsSync(cache) ? fs.readdirSync(cache) : []) {
    const module = path.join(cache, entry, "node_modules/playwright");
    if (fs.existsSync(path.join(module, "package.json"))) return require(module);
  }
  throw Error("Install playwright or set PLAYWRIGHT_MODULE");
}
function executable() {
  if (process.env.PLAYWRIGHT_CHROMIUM) return process.env.PLAYWRIGHT_CHROMIUM;
  const caches = [path.join(os.homedir(), ".cache/ms-playwright"), path.join(os.homedir(), "Library/Caches/ms-playwright")];
  const suffixes = [
    "chrome-linux/chrome", "chrome-linux-arm64/chrome",
    "chrome-mac/Chromium.app/Contents/MacOS/Chromium",
    "chrome-mac-arm64/Chromium.app/Contents/MacOS/Chromium",
    "chrome-mac-arm64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
    "chrome-mac-x64/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
  ];
  for (const cache of caches.filter((dir) => fs.existsSync(dir))) {
    for (const entry of fs.readdirSync(cache).filter((name) => name.startsWith("chromium-"))) {
      for (const suffix of suffixes) {
        const exe = path.join(cache, entry, suffix);
        if (fs.existsSync(exe)) return exe;
      }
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
    const pixelDiff=await page.evaluate(async ([first,second])=>{
      async function pixels(encoded){const image=new Image();image.src="data:image/png;base64,"+encoded;await image.decode();const canvas=document.createElement("canvas");canvas.width=image.width;canvas.height=image.height;const ctx=canvas.getContext("2d");ctx.drawImage(image,0,0);return ctx.getImageData(0,0,image.width,image.height).data;}
      const a=await pixels(first),b=await pixels(second);let changed=0;
      for(let i=0;i<a.length;i+=4)if(a[i]!==b[i]||a[i+1]!==b[i+1]||a[i+2]!==b[i+2]||a[i+3]!==b[i+3])changed++;
      return {changed,total:a.length/4};
    },[baseline.toString("base64"),migrated.toString("base64")]);
    assert.ok(pixelDiff.changed<=50,`${pixelDiff.changed} chart pixels differ`);
    await page.screenshot({path:path.join(artifacts,"dashboard.png"),fullPage:true});
    assert.match(await page.locator("#card-tokens").innerText(), /tokens/i);
    await page.locator("#view-line").click(); await page.waitForFunction(()=>document.getElementById("timeline-section").classList.contains("view-line"));
    await page.locator("#view-projects").click(); await page.waitForFunction(()=>document.getElementById("projects").textContent.length>0);
    await page.locator("#view-sessions").click();
    await page.locator(".name-seg").first().click(); await page.waitForFunction(()=>!document.getElementById("popout").hidden);
    assert.match(await page.locator("#popout").innerText(), /identity/i);
    await page.keyboard.press("Escape");
    await page.locator("#prev-day").click();
    await page.waitForFunction((expected)=>dataDay!==expected && !win.pending,day);
    const session="12345678-1234-1234-1234-000000000000";
    const projects=path.join(tmp,"projects/-tmp-switchboard");fs.mkdirSync(projects,{recursive:true});
    fs.writeFileSync(path.join(projects,`${session}.jsonl`),JSON.stringify({timestamp:new Date(`${day}T12:00:00`).toISOString(),message:{id:"late-revision",model:"claude-test",usage:{input_tokens:123,output_tokens:45}}})+"\n");
    execFileSync(path.join(root,"target/debug/switchboard-hook"),["claude","ChildSpawn"],{env,input:JSON.stringify({session_id:session})});
    for(let i=0;;i++){const data=await(await fetch(`${base}/api/timeline?day=${day}`)).json();if(data.totals.tok_in===30123)break;if(i>100)throw Error("Late usage was not ingested");await sleep(50);}
    await page.locator("#next-day").click();
    await page.waitForFunction(()=>lastData.totals.tok_in===30123);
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
    await page.goto(base);
    await page.waitForSelector(".name-seg");
    const tail = await page.evaluate(()=>Date.parse(lastData.lanes.find((lane)=>lane.session_id==="12345678-1234-1234-1234-000000000000").intervals.at(-1).end));
    await page.waitForFunction((before)=>Date.parse(lastData.lanes.find((lane)=>lane.session_id==="12345678-1234-1234-1234-000000000000").intervals.at(-1).end)>before,tail,{timeout:10000});
    assert.ok(requests.includes(304),"Unchanged live polls should reuse the ETag");
    assert.deepEqual(failures,[]);
    console.log(JSON.stringify({passed:true,chartGeometryMatches:true,chartPixelsMatch:pixelDiff.changed===0,chartPixelDifference:pixelDiff,views:["sessions","line","projects"],checks:["tokens","popout","context menu","calendar","theme","resize","field guide","live tails","ETag","late-data cache revalidation"],artifacts},null,2));
  } finally {
    if(browser)await browser.close(); if(reference)await new Promise((r)=>reference.close(r));
    if(daemon.exitCode===null){daemon.kill("SIGTERM");await new Promise((r)=>daemon.once("exit",r));}
    fs.rmSync(tmp,{recursive:true,force:true});
  }
})().catch((error)=>{console.error(error);process.exitCode=1;});
