// Exercises a running hub: `npx wrangler dev` in one terminal, then `npm test`
// (or HUB=https://your-hub.example npm test, which makes and then forgets a test group).
import assert from "node:assert/strict";
import { randomBytes } from "node:crypto";

const HUB = (process.env.HUB ?? "http://127.0.0.1:8787").replace(/\/$/, "");
const hex = (n) => randomBytes(n).toString("hex");
const group = hex(16);
const token = hex(32);
const other = hex(32);
const url = (what) => `${HUB}/v1/${group}${what ? `/${what}` : ""}`;
const auth = (t = token) => ({ authorization: `Bearer ${t}`, "content-type": "application/json" });
const stamp = (ms, n = 0, pc = "pcA") => `${ms.toString(16).padStart(12, "0")}.${n.toString(16).padStart(4, "0")}.${pc}`;
const rec = (k, h, b = Buffer.from(randomBytes(40)).toString("base64")) => ({ k, h, b });

async function push(records, t) {
  return fetch(url("push"), { method: "POST", headers: auth(t), body: JSON.stringify({ records }) });
}
async function pull(since = 0, limit = 500, t) {
  return fetch(`${url("pull")}?since=${since}&limit=${limit}`, { headers: auth(t) });
}

const hello = await (await fetch(`${HUB}/v1/hello`)).json();
assert.equal(hello.undertone, "hub");

// The first token is the group's.
const [a, b] = [hex(16), hex(16)];
let r = await push([rec(a, stamp(1000)), rec(b, stamp(1001))]);
assert.equal(r.status, 200, await r.clone().text());
assert.deepEqual(await r.json(), { taken: 2, seq: 2 });
assert.equal((await push([rec(hex(16), stamp(5))], other)).status, 401);
assert.equal((await pull(0, 10, other)).status, 401);

// Newer replaces older; older and equal are ignored.
const newer = rec(a, stamp(2000));
r = await push([newer, rec(b, stamp(1001)), rec(b, stamp(900))]);
assert.deepEqual(await r.json(), { taken: 1, seq: 3 });

let page = await (await pull(0)).json();
assert.equal(page.records.length, 2);
assert.deepEqual(page.records.map((x) => x.k), [b, a]);
assert.equal(page.records[1].b, newer.b);
assert.equal(page.next, 3);
assert.equal(page.more, false);
assert.ok(page.epoch);
const epoch = page.epoch;

// Paging, and asking from where it left off.
const many = Array.from({ length: 25 }, (_, i) => rec(hex(16), stamp(3000 + i)));
await push(many);
page = await (await pull(3, 10)).json();
assert.equal(page.records.length, 10);
assert.equal(page.more, true);
page = await (await pull(page.next, 100)).json();
assert.equal(page.records.length, 15);
assert.equal(page.more, false);
assert.equal(page.next, 28);
page = await (await pull(28, 100)).json();
assert.deepEqual(page.records, []);
assert.equal(page.next, 28);

// What isn't a sealed record is turned away.
for (const bad of [
  [{ k: "nothex", h: stamp(1), b: "AAAA" }],
  [{ k: hex(16), h: "yesterday", b: "AAAA" }],
  [{ k: hex(16), h: stamp(1), b: "<script>" }],
  [{ k: hex(16), h: stamp(1), b: "A".repeat(200_000) }],
]) {
  assert.equal((await push(bad)).status, 400, JSON.stringify(bad).slice(0, 80));
}
assert.equal((await fetch(`${HUB}/v1/${group}/push`, { method: "POST", headers: { "content-type": "application/json" }, body: "{}" })).status, 401);

// Forgetting the group: it starts again, with a new epoch, for whoever comes next.
r = await fetch(url(), { method: "DELETE", headers: auth() });
assert.equal(r.status, 200);
r = await push([rec(hex(16), stamp(1))], other);
assert.equal(r.status, 200);
page = await (await pull(0, 10, other)).json();
assert.equal(page.records.length, 1);
assert.notEqual(page.epoch, epoch);
await fetch(url(), { method: "DELETE", headers: auth(other) });

console.log(`hub at ${HUB}: all good`);
