/**
 * The Undertone hub: where PCs in step with each other leave records for each other, so
 * one that was off catches up even when the others are off now.
 *
 * It never sees what the records say. Each arrives sealed by the PCs (XChaCha20-Poly1305,
 * with a key only they hold), under a name that is a hash of its real key, with the stamp
 * that orders it. The hub keeps the newest record under each name, numbers them in the
 * order they arrived, and hands back whatever arrived after a number a PC gives it.
 *
 * Each group of PCs has a Durable Object of its own, named by an id the PCs derive from
 * their secret. The first token it is shown becomes the only one it accepts (it keeps a
 * hash of it, not the token).
 *
 *   GET  /v1/hello                       {"undertone": "hub", "version": 1}
 *   POST /v1/{group}/push   {"records": [{"k", "h", "b"}]}   -> {"taken", "seq"}
 *   GET  /v1/{group}/pull?since=N&limit=M                    -> {"records", "next", "more"}
 *   DELETE /v1/{group}                   forgets the group (and all its records)
 */
import { DurableObject } from "cloudflare:workers";

export interface Env {
  GROUPS: DurableObjectNamespace<Group>;
}

/** What one PC leaves: the record's name (a hash), its stamp, and the sealed record. */
type Sealed = {
  k: string;
  h: string;
  b: string;
};

const NAME = /^[0-9a-f]{32}$/;
const STAMP = /^[0-9a-f]{12}\.[0-9a-f]{4,8}\.[0-9a-zA-Z_-]{1,64}$/;
const BLOB = /^[A-Za-z0-9+/]+={0,2}$/;
const MAX_BLOB = 96 * 1024;
const MAX_PUSH = 2000;
const MAX_PULL = 2000;
/** Records one group may hold: far more than a library has, far less than abuse needs. */
const MAX_RECORDS = 400_000;

const json = (v: unknown, status = 200) =>
  new Response(JSON.stringify(v), { status, headers: { "content-type": "application/json" } });
const fail = (msg: string, status: number) => new Response(msg, { status });

async function sha256(text: string): Promise<string> {
  const d = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text));
  return [...new Uint8Array(d)].map((b) => b.toString(16).padStart(2, "0")).join("");
}

export default {
  async fetch(req: Request, env: Env): Promise<Response> {
    const url = new URL(req.url);
    if (url.pathname === "/v1/hello" || url.pathname === "/") {
      return json({ undertone: "hub", version: 1 });
    }
    const m = url.pathname.match(/^\/v1\/([0-9a-f]{32})(?:\/(push|pull))?$/);
    if (!m) return fail("not found", 404);
    const token = (req.headers.get("authorization") ?? "").match(/^Bearer ([0-9a-f]{64})$/)?.[1];
    if (!token) return fail("no token", 401);
    const group = env.GROUPS.get(env.GROUPS.idFromName(m[1]));
    const key = await sha256(token);
    const what = m[2];
    try {
      if (what === "push" && req.method === "POST") {
        let body: { records?: Sealed[] };
        try {
          body = await req.json();
        } catch {
          return fail("not JSON", 400);
        }
        const records = body.records;
        if (!Array.isArray(records) || records.length > MAX_PUSH) return fail(`send up to ${MAX_PUSH} records at a time`, 400);
        for (const r of records) {
          if (typeof r?.k !== "string" || typeof r?.h !== "string" || typeof r?.b !== "string") return fail("bad record", 400);
          if (!NAME.test(r.k) || !STAMP.test(r.h) || r.b.length > MAX_BLOB || !BLOB.test(r.b)) return fail("bad record", 400);
        }
        const out = await group.push(key, records.map((r) => ({ k: r.k, h: r.h, b: r.b })));
        return "error" in out ? fail(out.error, out.status) : json(out);
      }
      if (what === "pull" && req.method === "GET") {
        const since = Math.max(0, Number.parseInt(url.searchParams.get("since") ?? "0", 10) || 0);
        const limit = Math.min(MAX_PULL, Math.max(1, Number.parseInt(url.searchParams.get("limit") ?? "500", 10) || 500));
        const out = await group.pull(key, since, limit);
        return "error" in out ? fail(out.error, out.status) : json(out);
      }
      if (!what && req.method === "DELETE") {
        const out = await group.forget(key);
        return "error" in out ? fail(out.error, out.status) : json(out);
      }
      return fail("not found", 404);
    } catch (e) {
      console.error(e);
      return fail("the hub had a problem", 500);
    }
  },
} satisfies ExportedHandler<Env>;

type Refusal = { error: string; status: number };

/** One group of PCs: its records, and the hash of the token it accepts. */
export class Group extends DurableObject<Env> {
  private sql: SqlStorage;

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    this.sql = ctx.storage.sql;
    this.init();
  }

  private init() {
    this.sql.exec(`
      CREATE TABLE IF NOT EXISTS records(k TEXT PRIMARY KEY, h TEXT NOT NULL, b TEXT NOT NULL, seq INTEGER NOT NULL);
      CREATE INDEX IF NOT EXISTS records_seq ON records(seq);
      CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
    `);
  }

  private meta(key: string): string | null {
    const rows = this.sql.exec<{ value: string }>("SELECT value FROM meta WHERE key = ?", key).toArray();
    return rows[0]?.value ?? null;
  }

  private setMeta(key: string, value: string) {
    this.sql.exec("INSERT INTO meta(key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value", key, value);
  }

  /** The first token shown is the group's; after that only it gets in. */
  private admit(key: string): Refusal | null {
    const known = this.meta("token");
    if (known === null) {
      this.setMeta("token", key);
      this.setMeta("since", String(Date.now()));
      return null;
    }
    return known === key ? null : { error: "not this group's token", status: 401 };
  }

  async push(key: string, records: Sealed[]): Promise<{ taken: number; seq: number } | Refusal> {
    const refused = this.admit(key);
    if (refused) return refused;
    return this.ctx.storage.transactionSync(() => {
      let seq = Number(this.meta("seq") ?? "0");
      let count = Number(this.meta("count") ?? "0");
      let taken = 0;
      for (const r of records) {
        const have = this.sql.exec<{ h: string }>("SELECT h FROM records WHERE k = ?", r.k).toArray()[0];
        if (have && have.h >= r.h) continue;
        if (!have) {
          if (count >= MAX_RECORDS) return { error: "this group has too many records", status: 507 };
          count++;
        }
        seq++;
        this.sql.exec(
          "INSERT INTO records(k, h, b, seq) VALUES (?, ?, ?, ?) ON CONFLICT(k) DO UPDATE SET h = excluded.h, b = excluded.b, seq = excluded.seq",
          r.k,
          r.h,
          r.b,
          seq,
        );
        taken++;
      }
      this.setMeta("seq", String(seq));
      this.setMeta("count", String(count));
      return { taken, seq };
    });
  }

  /**
   * Records that arrived after `since`, oldest first. `epoch` changes when the group
   * starts again from nothing: a PC that sees a new one asks again from the start.
   */
  async pull(
    key: string,
    since: number,
    limit: number,
  ): Promise<{ records: (Sealed & { seq: number })[]; next: number; more: boolean; epoch: string } | Refusal> {
    const refused = this.admit(key);
    if (refused) return refused;
    const records = this.sql
      .exec<Sealed & { seq: number }>("SELECT k, h, b, seq FROM records WHERE seq > ? ORDER BY seq LIMIT ?", since, limit)
      .toArray();
    const next = records.length ? records[records.length - 1].seq : Math.max(since, 0);
    return { records, next, more: records.length === limit, epoch: this.meta("since") ?? "" };
  }

  async forget(key: string): Promise<{ forgotten: true } | Refusal> {
    const refused = this.admit(key);
    if (refused) return refused;
    await this.ctx.storage.deleteAll();
    this.init();
    return { forgotten: true };
  }
}
