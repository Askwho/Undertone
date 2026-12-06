// Drives a running Undertone window over its debugging port, for testing and design review.
//
// Start Undertone with the port open, then run a snippet inside it or capture the page:
//
//   set WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS=--remote-debugging-port=9334
//   undertone.exe
//   node tools/drive.mjs snippet.js              run a file in the main window
//   node tools/drive.mjs snippet.js overlay      ...or in the in-game controls
//   node tools/drive.mjs -e "return U.player.speed"
//   node tools/drive.mjs --shot out.png          capture the main window's page as a PNG
//   node tools/drive.mjs --shot out.png overlay
//
// A snippet is the body of an async function. Inside it, `U` is window.undertone
// ({ engine, player, ui, api }), `sleep(ms)` waits, and `tick()` yields without leaking
// (for polling loops). Whatever it returns is printed.
//
// The page only draws while its window is shown. To capture a copy that must stay out of
// sight, show it off-screen first: tools\park.ps1 (see README, "Debugging and testing").
import fs from "node:fs";

const args = process.argv.slice(2);
const shot = args[0] === "--shot";
const inline = args[0] === "-e";
const [file, want = "main"] = shot || inline ? args.slice(1) : args;
if (!file) {
  console.log("usage: drive.mjs <snippet.js | -e code | --shot out.png> [main|overlay]");
  process.exit(2);
}

const port = process.env.UNDERTONE_DEBUG_PORT || 9334;
const list = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
const tgt = list.find(
  (t) => t.type === "page" && (want === "overlay" ? t.url.includes("overlay.html") : t.url.includes("index.html") || t.url.endsWith("tauri.localhost/")),
);
if (!tgt) {
  console.log("no target; have:", list.map((t) => t.url));
  process.exit(1);
}
const ws = new WebSocket(tgt.webSocketDebuggerUrl);
await new Promise((r) => (ws.onopen = r));
let id = 0;
const call = (method, params = {}) =>
  new Promise((res, rej) => {
    const i = ++id;
    const h = (e) => {
      const m = JSON.parse(e.data);
      if (m.id !== i) return;
      ws.removeEventListener("message", h);
      m.error ? rej(new Error(JSON.stringify(m.error))) : res(m.result);
    };
    ws.addEventListener("message", h);
    ws.send(JSON.stringify({ id: i, method, params }));
  });

if (shot) {
  const r = await call("Page.captureScreenshot", { format: "png" });
  fs.writeFileSync(file, Buffer.from(r.data, "base64"));
  console.log("saved", file);
} else {
  const body = inline ? file : fs.readFileSync(file, "utf8");
  const r = await call("Runtime.evaluate", {
    expression: `(async()=>{const sleep=ms=>new Promise(r=>setTimeout(r,ms)); const U=window.undertone; if(!window.__tick){const ch=new MessageChannel(); let res=null; ch.port1.onmessage=()=>{const r=res; res=null; r&&r();}; window.__tick=()=>new Promise(r=>{res=r; ch.port2.postMessage(0);});} const tick=window.__tick; ${body}})()`,
    awaitPromise: true,
    returnByValue: true,
    userGesture: true,
  });
  if (r.exceptionDetails) console.log("EXC", r.exceptionDetails.exception?.description || JSON.stringify(r.exceptionDetails));
  else console.log(typeof r.result.value === "string" ? r.result.value : JSON.stringify(r.result.value, null, 1));
}
ws.close();
