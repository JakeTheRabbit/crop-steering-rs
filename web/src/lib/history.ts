import * as React from "react";
import { api, isDemoData } from "./api";
import type { RawPoint } from "./types";

/** Where a graph's recorded readings come from. */
export type HistorySource =
  | { roomId: string; sensor: string }
  | { roomId: string; zoneId: number; field: "vwc" | "ec" };

export interface RecordedSeries {
  points: RawPoint[];
  /** Longest time a reading stands for. Home Assistant records changes only, so its last one stands. */
  holdMs: number;
}

/** The controller samples a zone about once a minute; a longer silence is a gap. */
const ZONE_HOLD_MS = 15 * 60_000;

async function load(source: HistorySource, hours: number): Promise<RecordedSeries> {
  if ("sensor" in source) {
    const { points } = await api.sensorHistory(source.roomId, source.sensor, hours);
    return { points, holdMs: Infinity };
  }
  const { telemetry } = await api.zoneDetail(source.roomId, source.zoneId, hours);
  return {
    points: telemetry.map((t) => ({ ts: new Date(t.at).getTime(), value: t[source.field] })),
    holdMs: ZONE_HOLD_MS,
  };
}

/** Recorded readings for each named source. Empty on demo data, which draws its own curves. */
export function useHistory(
  sources: Record<string, HistorySource>,
  hours: number,
): { series: Record<string, RecordedSeries>; loading: boolean; failed: string | null } {
  const [state, setState] = React.useState<{
    series: Record<string, RecordedSeries>;
    loading: boolean;
    failed: string | null;
  }>({ series: {}, loading: !isDemoData(), failed: null });
  const key = JSON.stringify([sources, Math.ceil(hours)]);

  React.useEffect(() => {
    if (isDemoData()) return;
    let current = true;
    const [wanted, span] = JSON.parse(key) as [Record<string, HistorySource>, number];
    setState((s) => ({ ...s, loading: true, failed: null }));
    void Promise.allSettled(
      Object.entries(wanted).map(async ([id, source]) => [id, await load(source, span)] as const),
    ).then((results) => {
      if (!current) return;
      const series: Record<string, RecordedSeries> = {};
      let failed: string | null = null;
      for (const r of results) {
        if (r.status === "fulfilled") series[r.value[0]] = r.value[1];
        else failed = r.reason instanceof Error ? r.reason.message : "History could not be read";
      }
      setState({ series, loading: false, failed });
    });
    return () => {
      current = false;
    };
  }, [key]);

  return state;
}
