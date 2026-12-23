import * as React from "react";
import { Eye, GitCompare, ListChecks, Radio, Waves } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent } from "@/components/ui/card";
import { Dialog } from "@/components/ui/dialog";
import { Input, Label } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import { ApiError, api } from "@/lib/api";
import type { ControlMode, DecisionRecord, ErrorCodeInfo, Room, Zone } from "@/lib/types";
import { fmtTime } from "@/lib/utils";

/** What the room is really doing: a server run with --shadow holds every room in shadow. */
export function roomMode(room: Room, serverShadow: boolean): ControlMode {
  return serverShadow || room.control_mode !== "live" ? "shadow" : "live";
}

export function ControlModeBadge({ mode }: { mode: ControlMode }) {
  return mode === "live" ? (
    <Badge variant="success">
      <Radio className="h-3 w-3" /> LIVE
    </Badge>
  ) : (
    <Badge variant="info" title="Every decision is made and logged. Nothing is switched.">
      <Eye className="h-3 w-3" /> SHADOW
    </Badge>
  );
}

const OUTCOMES: Record<
  string,
  { label: string; variant: "success" | "info" | "warning" | "destructive" | "secondary" }
> = {
  fired: { label: "Watered", variant: "success" },
  would_fire: { label: "Would have watered", variant: "info" },
  held: { label: "Held", variant: "warning" },
  failed: { label: "Failed", variant: "destructive" },
  idle: { label: "Phase change", variant: "secondary" },
};

function runoffText(room: Room): { value: string; note: string } {
  const sump = room.runtime?.sump;
  if (!room.hardware.sump_power_entity) {
    return { value: "—", note: "No sump pump power sensor is mapped" };
  }
  if (!sump?.checked_at) return { value: "—", note: "Not read yet" };
  const runs = `${sump.runs_today} pump ${sump.runs_today === 1 ? "run" : "runs"} today`;
  const litres =
    sump.litres_per_run === null ? "" : ` · ${sump.litres_per_run.toFixed(1)} L a run`;
  if (typeof sump.estimate === "number") {
    return { value: `${sump.estimate.toFixed(1)}%`, note: runs + litres };
  }
  if (sump.estimate === "learning") {
    return { value: "Learning", note: `${runs}. Needs more days, or the litres one run empties.` };
  }
  return { value: "Unknown", note: `${runs}. The runoff cannot be worked out from these runs.` };
}

interface RoomControlPanelProps {
  room: Room;
  zones: Zone[];
  serverShadow: boolean;
  onRefresh: () => void;
  onNotify: (msg: string) => void;
}

/** Who waters this room, what this controller decided, and what left through the sump. */
export function RoomControlPanel({
  room,
  zones,
  serverShadow,
  onRefresh,
  onNotify,
}: RoomControlPanelProps) {
  const mode = roomMode(room, serverShadow);
  const [open, setOpen] = React.useState<null | "mode" | "decisions" | "compare">(null);
  const runoff = runoffText(room);
  const seen = room.runtime?.last_pass_at;

  return (
    <Card>
      <CardContent className="p-3.5 flex flex-wrap items-center justify-between gap-3">
        <div className="flex items-center gap-2.5 min-w-0">
          <ControlModeBadge mode={mode} />
          <p className="text-xs text-muted-foreground">
            {mode === "live"
              ? "This controller switches the room's pump and valves."
              : "This controller only watches and logs. It switches nothing in this room."}
            {seen ? ` Last pass ${fmtTime(seen)}.` : " It has not finished a pass yet."}
          </p>
        </div>
        <div className="flex flex-wrap items-center gap-2">
          <span
            className="inline-flex items-center gap-1.5 text-xs text-muted-foreground tabular-nums"
            title={runoff.note}
          >
            <Waves className="h-3.5 w-3.5 text-sky-500" /> Runoff{" "}
            <strong className="text-foreground">{runoff.value}</strong>
            <span className="hidden lg:inline">({runoff.note})</span>
          </span>
          <Button size="sm" variant="outline" className="h-7 text-xs" onClick={() => setOpen("decisions")}>
            <ListChecks className="h-3.5 w-3.5" /> Decisions
          </Button>
          <Button size="sm" variant="outline" className="h-7 text-xs" onClick={() => setOpen("compare")}>
            <GitCompare className="h-3.5 w-3.5" /> Compare
          </Button>
          <Button
            size="sm"
            variant={mode === "live" ? "outline" : "default"}
            className="h-7 text-xs"
            disabled={serverShadow}
            title={serverShadow ? "This server was started with --shadow" : undefined}
            onClick={() => setOpen("mode")}
          >
            {mode === "live" ? "Back to shadow" : "Go live"}
          </Button>
        </div>
      </CardContent>

      {open === "mode" && (
        <ModeDialog
          room={room}
          next={mode === "live" ? "shadow" : "live"}
          onClose={() => setOpen(null)}
          onDone={(msg) => {
            setOpen(null);
            onNotify(msg);
            onRefresh();
          }}
        />
      )}
      {open === "decisions" && (
        <DecisionDialog room={room} zones={zones} onClose={() => setOpen(null)} />
      )}
      {open === "compare" && <CompareDialog room={room} onClose={() => setOpen(null)} />}
    </Card>
  );
}

function ModeDialog({
  room,
  next,
  onClose,
  onDone,
}: {
  room: Room;
  next: ControlMode;
  onClose: () => void;
  onDone: (msg: string) => void;
}) {
  const [name, setName] = React.useState("");
  const [otherOff, setOtherOff] = React.useState(false);
  const [mustAccept, setMustAccept] = React.useState(false);
  const [accepted, setAccepted] = React.useState(false);
  const [busy, setBusy] = React.useState(false);
  const [refusal, setRefusal] = React.useState<string | null>(null);
  const otherSwitch = room.hardware.other_controller_switch_entity;
  const ready =
    next === "shadow" ||
    (name.trim() === room.name.trim() &&
      (Boolean(otherSwitch) || otherOff) &&
      (!mustAccept || accepted));

  async function confirm() {
    setBusy(true);
    setRefusal(null);
    try {
      const done = await api.setControlMode(room.id, {
        mode: next,
        confirm: name,
        other_controller_is_off: otherOff,
        accept_missing: accepted,
      });
      const unread = done.day_not_read ?? [];
      const own = unread.length > 0 ? `. Today's water was not readable for ${unread.join(", ")}` : "";
      onDone(next === "live" ? `${room.name} is LIVE${own}` : `${room.name} is back in shadow`);
    } catch (e) {
      if (e instanceof ApiError && e.code === "unported") setMustAccept(true);
      setRefusal(e instanceof Error ? e.message : "The change was refused");
    } finally {
      setBusy(false);
    }
  }

  return (
    <Dialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={next === "live" ? `Take ${room.name} live` : `Put ${room.name} back in shadow`}
      description={
        next === "live"
          ? "From now on this controller opens the room's valves and runs its pump."
          : "What this controller has on in the room is switched off first. After that it only watches."
      }
      footer={
        <>
          <Button variant="outline" onClick={onClose}>
            Cancel
          </Button>
          <Button
            variant={next === "live" ? "destructive" : "default"}
            disabled={!ready || busy}
            onClick={confirm}
          >
            {busy ? "Checking..." : next === "live" ? "Go live" : "Back to shadow"}
          </Button>
        </>
      }
    >
      <div className="space-y-3 text-sm">
        {next === "live" && (
          <>
            <p className="text-xs text-muted-foreground">
              Two controllers on one pump can flood a room. Switch the other controller off for this
              room, and for every room on the same pump, first. The room must have been in shadow
              since its last lights-on: then its day goes on, and does not start again.
            </p>
            {otherSwitch ? (
              <p className="text-xs text-muted-foreground">
                <code className="font-mono">{otherSwitch}</code> must read off. The server checks it.
              </p>
            ) : (
              <label className="flex items-center justify-between gap-3 rounded-lg border p-2.5 text-xs">
                <span>No other controller waters this room</span>
                <Switch
                  checked={otherOff}
                  onCheckedChange={setOtherOff}
                  aria-label="No other controller waters this room"
                />
              </label>
            )}
            <div className="space-y-1">
              <Label>Type the room's name: {room.name}</Label>
              <Input autoFocus value={name} onChange={(e) => setName(e.target.value)} />
            </div>
            {!room.watering_enabled && (
              <p className="text-xs text-amber-500">
                Watering is off in this room. Going live does not switch it on.
              </p>
            )}
          </>
        )}
        {refusal && (
          <p className="rounded-lg border border-destructive/40 bg-destructive/10 p-2.5 text-xs text-destructive">
            {refusal}
          </p>
        )}
        {mustAccept && (
          <label className="flex items-center justify-between gap-3 rounded-lg border p-2.5 text-xs">
            <span>Go live without it</span>
            <Switch checked={accepted} onCheckedChange={setAccepted} aria-label="Go live without it" />
          </label>
        )}
      </div>
    </Dialog>
  );
}

function DecisionDialog({
  room,
  zones,
  onClose,
}: {
  room: Room;
  zones: Zone[];
  onClose: () => void;
}) {
  const [list, setList] = React.useState<DecisionRecord[] | null>(null);
  const [codes, setCodes] = React.useState<Map<string, ErrorCodeInfo>>(new Map());
  const [failed, setFailed] = React.useState<string | null>(null);

  React.useEffect(() => {
    api
      .decisions(room.id)
      .then((r) => setList(r.decisions))
      .catch((e) => setFailed(e instanceof Error ? e.message : "The log could not be read"));
    api
      .errorCodes()
      .then((r) => setCodes(new Map(r.codes.map((c) => [c.code, c]))))
      .catch(() => setCodes(new Map()));
  }, [room.id]);

  return (
    <Dialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={`Decisions · ${room.name}`}
      description="The last 24 hours, newest first. Passes that changed nothing are left out."
      className="max-w-2xl"
    >
      <div className="max-h-[60vh] overflow-y-auto divide-y rounded-lg border text-xs">
        {failed || !list || list.length === 0 ? (
          <p className="p-4 text-center text-muted-foreground">
            {failed ?? (list ? "Nothing was decided in this time." : "Reading the log...")}
          </p>
        ) : (
          list.map((d) => {
            const outcome = OUTCOMES[d.outcome] ?? { label: d.outcome, variant: "secondary" as const };
            const code = /CS-\d+/.exec(d.blocked_by ?? d.reason)?.[0];
            const known = code ? codes.get(code) : undefined;
            return (
              <div key={`${d.at}-${d.zone_id}`} className="px-3 py-2 space-y-1">
                <div className="flex flex-wrap items-center gap-2 tabular-nums">
                  <span className="text-muted-foreground">{fmtTime(d.at)}</span>
                  <strong>{zones.find((z) => z.id === d.zone_id)?.name ?? `Zone ${d.zone_id}`}</strong>
                  <Badge variant="outline">
                    {d.phase_before === d.phase ? d.phase : `${d.phase_before} → ${d.phase}`}
                  </Badge>
                  <Badge variant={outcome.variant}>{outcome.label}</Badge>
                  {d.fire && (
                    <span className="text-muted-foreground">
                      {d.duration_s}s · {d.litres.toFixed(2)} L · {d.size_pct.toFixed(1)}%
                    </span>
                  )}
                </div>
                <p className="text-muted-foreground">
                  {d.reason}
                  {d.blocked_by && d.blocked_by !== d.reason ? ` · ${d.blocked_by}` : ""}
                </p>
                {known && (
                  <p>
                    <strong>
                      {known.code} {known.title}.
                    </strong>{" "}
                    <span className="text-muted-foreground">{known.action}</span>
                  </p>
                )}
              </div>
            );
          })
        )}
      </div>
    </Dialog>
  );
}

function CompareDialog({ room, onClose }: { room: Room; onClose: () => void }) {
  const [report, setReport] = React.useState<string | null>(null);

  React.useEffect(() => {
    api
      .comparePython(room.id)
      .then((r) => setReport(r.report))
      .catch((e) => setReport(e instanceof Error ? e.message : "The comparison failed"));
  }, [room.id]);

  return (
    <Dialog
      open
      onOpenChange={(o) => !o && onClose()}
      title={`Compare with the Python controller · ${room.name}`}
      description="The last 24 hours: the shots it gave beside the shots this controller decided."
      className="max-w-3xl"
    >
      <pre className="max-h-[60vh] overflow-auto rounded-lg bg-muted/60 p-3 text-[11px] font-mono whitespace-pre-wrap">
        {report ?? "Reading Home Assistant's history..."}
      </pre>
    </Dialog>
  );
}
