import { clsx, type ClassValue } from "clsx";
import { twMerge } from "tailwind-merge";

export function cn(...inputs: ClassValue[]) {
  return twMerge(clsx(inputs));
}

export function fmtTime(iso?: string | null): string {
  if (!iso) return "—";
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return "—";
  return d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
}

export function fmtDateTime(iso?: string | null): string {
  if (!iso) return "—";
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return "—";
  return d.toLocaleString([], {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}

export function fmtRelativeMin(mins: number): string {
  if (!Number.isFinite(mins)) return "—";
  if (mins < 1) return "just now";
  if (mins < 60) return `${Math.round(mins)}m ago`;
  const h = Math.floor(mins / 60);
  const m = Math.round(mins % 60);
  return m > 0 ? `${h}h ${m}m ago` : `${h}h ago`;
}

/** Only what the draft changes. The rest is left as the server has it; a cleared field is null. */
export function changedOnly<T extends object>(now: T, draft: T): Partial<T> {
  const flat = (v: unknown) => JSON.stringify(v === "" || v === undefined ? null : v);
  return Object.fromEntries(
    Object.entries(draft)
      .filter(([k, v]) => flat(v) !== flat(now[k as keyof T]))
      .map(([k, v]) => [k, v === "" || v === undefined ? null : v]),
  ) as Partial<T>;
}

/** The server refuses a mapping change in a live room; said before anybody types one. */
export const LIVE_MAPPING_NOTE =
  "This room is live, so its entities cannot be changed. Put it in shadow first.";
