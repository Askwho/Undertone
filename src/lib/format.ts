export function clock(sec: number | null | undefined): string {
  if (sec == null || !isFinite(sec) || sec < 0) sec = 0;
  const s = Math.floor(sec % 60);
  const m = Math.floor((sec / 60) % 60);
  const h = Math.floor(sec / 3600);
  const ss = String(s).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${ss}` : `${m}:${ss}`;
}

/** "2.0", "1.5", "1.25": a speed with one decimal, or two when it needs them. */
export function speedLabel(speed: number): string {
  const s = Math.round(speed * 100) / 100;
  return Math.abs(s * 10 - Math.round(s * 10)) < 1e-6 ? s.toFixed(1) : s.toFixed(2);
}

/** "1 hr 12 min", "48 min", "under a minute" */
export function span(sec: number | null | undefined): string {
  if (sec == null || !isFinite(sec) || sec <= 0) return "";
  const mins = Math.round(sec / 60);
  if (mins < 1) return "under a minute";
  if (mins < 60) return `${mins} min`;
  const h = Math.floor(mins / 60);
  const m = mins % 60;
  return m ? `${h} hr ${m} min` : `${h} hr`;
}

export function remaining(position: number, duration: number | null): string {
  if (!duration || duration <= 0) return "";
  const left = Math.max(0, duration - position);
  const s = span(left);
  return s ? `${s} left` : "";
}

const dayMs = 86_400_000;

export function pubDate(unix: number): string {
  if (!unix) return "";
  const d = new Date(unix * 1000);
  const now = new Date();
  const startOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const t = d.getTime();
  if (t >= startOfToday) return "Today";
  if (t >= startOfToday - dayMs) return "Yesterday";
  if (t >= startOfToday - 6 * dayMs) return d.toLocaleDateString(undefined, { weekday: "long" });
  const sameYear = d.getFullYear() === now.getFullYear();
  return d.toLocaleDateString(undefined, sameYear ? { day: "numeric", month: "short" } : { day: "numeric", month: "short", year: "numeric" });
}

export function bytes(n: number): string {
  if (n < 1024 * 1024) return `${Math.max(1, Math.round(n / 1024))} KB`;
  if (n < 1024 ** 3) return `${(n / 1024 ** 2).toFixed(0)} MB`;
  return `${(n / 1024 ** 3).toFixed(1)} GB`;
}

export function plural(n: number, one: string, many = one + "s"): string {
  return `${n.toLocaleString()} ${n === 1 ? one : many}`;
}

/** Strips HTML for one-line previews. */
export function plain(html: string | null | undefined, max = 220): string {
  if (!html) return "";
  const div = document.createElement("div");
  div.innerHTML = html;
  const t = (div.textContent ?? "").replace(/\s+/g, " ").trim();
  return t.length > max ? t.slice(0, max - 1).trimEnd() + "…" : t;
}

/** A stable hue for a podcast with no artwork. */
export function hue(seed: string): number {
  let h = 0;
  for (let i = 0; i < seed.length; i++) h = (h * 31 + seed.charCodeAt(i)) >>> 0;
  return h % 360;
}

export function initials(title: string): string {
  const words = title
    .replace(/^(the|a|an)\s+/i, "")
    .replace(/[^\p{L}\p{N}\s]/gu, " ")
    .split(/\s+/)
    .filter(Boolean);
  return (words[0]?.[0] ?? "?").toUpperCase() + (words[1]?.[0] ?? "").toUpperCase();
}

export function prettyKey(accel: string): string {
  return accel
    .split("+")
    .map(
      (k) =>
        (
          {
            Left: "←",
            Right: "→",
            Up: "↑",
            Down: "↓",
            ArrowLeft: "←",
            ArrowRight: "→",
            ArrowUp: "↑",
            ArrowDown: "↓",
            BracketLeft: "[",
            BracketRight: "]",
            Comma: ",",
            Period: ".",
            Minus: "-",
            Equal: "=",
            Slash: "/",
            Semicolon: ";",
            Quote: "'",
            Backquote: "`",
            Backslash: "\\",
          } as Record<string, string>
        )[k] ?? k,
    )
    .join(" + ");
}
