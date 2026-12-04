import * as React from "react";
import { Check, RotateCcw } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Dialog } from "@/components/ui/dialog";
import { Input, Label } from "@/components/ui/input";
import { api } from "@/lib/api";
import type { OverviewResponse, Zone, ZoneParams } from "@/lib/types";

interface TargetsPageProps {
  overview: OverviewResponse;
  selectedRoomId: string | "all";
  onRefresh: () => void;
  onNotify: (msg: string) => void;
}

const EDITABLE_FIELDS: {
  group: string;
  key: keyof ZoneParams;
  label: string;
  unit: string;
  step: number;
}[] = [
  { group: "Morning Ramp (P0 / P1)", key: "dryback_target", label: "Overnight Dryback Target", unit: "%", step: 1 },
  { group: "Morning Ramp (P0 / P1)", key: "p0_max_wait_min", label: "P0 Max Wait", unit: "min", step: 5 },
  { group: "Morning Ramp (P0 / P1)", key: "p1_target", label: "P1 Target VWC", unit: "%", step: 0.5 },
  { group: "Morning Ramp (P0 / P1)", key: "p1_initial", label: "P1 First Shot Size", unit: "%", step: 0.5 },
  { group: "Morning Ramp (P0 / P1)", key: "p1_incr", label: "P1 Shot Increment", unit: "%", step: 0.25 },
  { group: "Morning Ramp (P0 / P1)", key: "p1_time_between_min", label: "P1 Time Between Shots", unit: "min", step: 1 },
  { group: "Morning Ramp (P0 / P1)", key: "p1_max_shots", label: "P1 Max Shots", unit: "shots", step: 1 },
  { group: "Daytime Maintenance (P2)", key: "p2_threshold", label: "P2 Re-water VWC", unit: "%", step: 0.5 },
  { group: "Daytime Maintenance (P2)", key: "p2_shot_size", label: "P2 Shot Size", unit: "%", step: 0.5 },
  { group: "Daytime Maintenance (P2)", key: "p2_time_between_min", label: "P2 Min Wait Between Top-ups", unit: "min", step: 1 },
  { group: "Daytime Maintenance (P2)", key: "ec_target_p2", label: "P2 Pore EC Target", unit: "mS/cm", step: 0.1 },
  { group: "Daytime Maintenance (P2)", key: "p2_dilute_ratio", label: "P2 Dilute Trigger Ratio", unit: "×", step: 0.05 },
  { group: "Safety & Overnight (P3)", key: "field_capacity", label: "Field Capacity", unit: "%", step: 0.5 },
  { group: "Safety & Overnight (P3)", key: "max_ec", label: "Max Pore EC (Anti-lockout)", unit: "mS/cm", step: 0.5 },
  { group: "Safety & Overnight (P3)", key: "p3_emergency_floor", label: "P3 Rescue VWC Floor", unit: "%", step: 1 },
  { group: "Safety & Overnight (P3)", key: "p3_emergency_shot", label: "P3 Rescue Shot Size", unit: "%", step: 0.5 },
  { group: "Safety & Overnight (P3)", key: "max_daily_volume", label: "Max Daily Water Budget", unit: "L", step: 1 },
  { group: "Safety & Overnight (P3)", key: "min_daily_volume", label: "Min Daily Floor (Guaranteed)", unit: "L", step: 1 },
  { group: "Safety & Overnight (P3)", key: "watchdog_hours", label: "Lights-on Watchdog", unit: "h", step: 0.5 },
];

export function TargetsPage({
  overview,
  selectedRoomId,
  onRefresh,
  onNotify,
}: TargetsPageProps) {
  const bundles =
    selectedRoomId === "all"
      ? overview.rooms
      : overview.rooms.filter((b) => b.room.id === selectedRoomId);
  const allZones = bundles.flatMap((b) =>
    b.zones.map((z) => ({ room: b.room, zone: z })),
  );

  const [activeKey, setActiveKey] = React.useState<string>(() =>
    allZones[0] ? `${allZones[0].room.id}:${allZones[0].zone.id}` : "",
  );

  const current =
    allZones.find((x) => `${x.room.id}:${x.zone.id}` === activeKey) ??
    allZones[0];

  const [draft, setDraft] = React.useState<ZoneParams | null>(
    current ? { ...current.zone.params } : null,
  );
  const [reviewOpen, setReviewOpen] = React.useState(false);
  const [applying, setApplying] = React.useState(false);

  React.useEffect(() => {
    if (current) {
      setDraft({ ...current.zone.params });
    }
  }, [current?.room.id, current?.zone.id]);

  if (!current || !draft) {
    return (
      <p className="text-sm text-muted-foreground">No zones configured.</p>
    );
  }

  const diffs = EDITABLE_FIELDS.filter(
    (f) => Number(current.zone.params[f.key]) !== Number(draft[f.key]),
  );

  async function applyChanges() {
    if (!current || !draft) return;
    setApplying(true);
    try {
      const res = await api.patchZoneParams(
        current.room.id,
        current.zone.id,
        draft,
      );
      onNotify(
        res.warnings.length > 0
          ? `Applied with clamping: ${res.warnings[0]}`
          : `Applied ${diffs.length} target changes to ${current.zone.name}`,
      );
      setReviewOpen(false);
      onRefresh();
    } catch (e) {
      onNotify(e instanceof Error ? e.message : "Failed to apply targets");
    } finally {
      setApplying(false);
    }
  }

  const groups = Array.from(new Set(EDITABLE_FIELDS.map((f) => f.group)));

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-center justify-between gap-3">
        <div>
          <h1 className="text-xl font-semibold tracking-tight">
            Watering Targets
          </h1>
          <p className="text-sm text-muted-foreground">
            Edits stay in a local draft until you review the diff and apply.
          </p>
        </div>

        <div className="flex items-center gap-2">
          {diffs.length > 0 && (
            <Button
              variant="outline"
              size="sm"
              onClick={() => setDraft({ ...current.zone.params })}
            >
              <RotateCcw className="h-3.5 w-3.5" /> Discard ({diffs.length})
            </Button>
          )}
          <Button
            size="sm"
            disabled={diffs.length === 0}
            onClick={() => setReviewOpen(true)}
          >
            <Check className="h-3.5 w-3.5" /> Review & Apply ({diffs.length})
          </Button>
        </div>
      </div>

      {/* Zone Selector Pills */}
      <div className="flex flex-wrap gap-2">
        {allZones.map(({ room, zone }: { room: { id: string; name: string }; zone: Zone }) => {
          const key = `${room.id}:${zone.id}`;
          const active = key === `${current.room.id}:${current.zone.id}`;
          return (
            <Button
              key={key}
              variant={active ? "default" : "outline"}
              size="sm"
              onClick={() => setActiveKey(key)}
            >
              {selectedRoomId === "all" ? `${room.name} · ` : ""}
              {zone.name}
            </Button>
          );
        })}
      </div>

      {/* Grouped Form Cards */}
      <div className="grid gap-5 lg:grid-cols-3">
        {groups.map((group) => (
          <Card key={group}>
            <CardHeader className="pb-3">
              <CardTitle className="text-base">{group}</CardTitle>
              <CardDescription>
                {current.zone.name} ({current.room.substrate})
              </CardDescription>
            </CardHeader>
            <CardContent className="space-y-3">
              {EDITABLE_FIELDS.filter((f) => f.group === group).map((field) => {
                const saved = Number(current.zone.params[field.key]);
                const val = Number(draft[field.key]);
                const changed = saved !== val;
                return (
                  <div key={field.key} className="space-y-1">
                    <div className="flex items-center justify-between">
                      <Label>{field.label}</Label>
                      {changed ? (
                        <Badge variant="warning" className="text-[10px]">
                          was {saved}
                        </Badge>
                      ) : (
                        <span className="text-[11px] text-muted-foreground">
                          {field.unit}
                        </span>
                      )}
                    </div>
                    <Input
                      type="number"
                      step={field.step}
                      value={val}
                      onChange={(e) =>
                        setDraft({
                          ...draft,
                          [field.key]: Number(e.target.value),
                        })
                      }
                      className={changed ? "border-amber-500/60" : ""}
                    />
                  </div>
                );
              })}
            </CardContent>
          </Card>
        ))}
      </div>

      {/* Review Diff Dialog */}
      <Dialog
        open={reviewOpen}
        onOpenChange={setReviewOpen}
        title={`Review Target Changes · ${current.zone.name}`}
        description="All values are validated by the Rust engine fail-closed and recorded in the Change Log (reversible)."
        footer={
          <>
            <Button variant="outline" onClick={() => setReviewOpen(false)}>
              Cancel
            </Button>
            <Button onClick={applyChanges} disabled={applying}>
              {applying ? "Applying..." : "Confirm & Apply"}
            </Button>
          </>
        }
      >
        <div className="divide-y rounded-lg border text-sm">
          {diffs.map((f) => (
            <div
              key={f.key}
              className="flex items-center justify-between px-3 py-2 tabular-nums"
            >
              <span className="font-medium">{f.label}</span>
              <span className="text-xs">
                <span className="text-muted-foreground line-through mr-2">
                  {String(current.zone.params[f.key])} {f.unit}
                </span>
                <strong className="text-emerald-600 dark:text-emerald-400">
                  {String(draft[f.key])} {f.unit}
                </strong>
              </span>
            </div>
          ))}
        </div>
      </Dialog>
    </div>
  );
}
