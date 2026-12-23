import * as React from "react";
import {
  Activity,
  AlertTriangle,
  Beaker,
  BookOpen,
  Bot,
  CalendarClock,
  CalendarRange,
  FastForward,
  Film,
  History,
  LayoutDashboard,
  LayoutGrid,
  Moon,
  OctagonX,
  Search,
  Settings,
  Sliders,
  Smartphone,
  Snowflake,
  Sprout,
  Sun,
  TrendingUp,
  X,
} from "lucide-react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Dialog } from "@/components/ui/dialog";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import { ApiError, api, isStaticDemo, socketAddress } from "@/lib/api";
import type { OverviewResponse, ServerStatus } from "@/lib/types";
import { cn } from "@/lib/utils";
import { AiControlPage } from "@/pages/AiControlPage";
import { AlertsPage } from "@/pages/AlertsPage";
import { ClimatePage } from "@/pages/ClimatePage";
import { DosingPage } from "@/pages/DosingPage";
import { FloorModePage } from "@/pages/FloorModePage";
import { GrowAnalyticsPage } from "@/pages/GrowAnalyticsPage";
import { GrowSchedulerPage } from "@/pages/GrowSchedulerPage";
import { HistoryPage } from "@/pages/HistoryPage";
import { OverviewPage } from "@/pages/OverviewPage";
import { PlanTimersPage } from "@/pages/PlanTimersPage";
import { RecipesPage } from "@/pages/RecipesPage";
import { SensorGraphingPage } from "@/pages/SensorGraphingPage";
import { SettingsPage } from "@/pages/SettingsPage";
import { TargetsPage } from "@/pages/TargetsPage";
import { TwinLabPage } from "@/pages/TwinLabPage";
import { ZoneDetailPage } from "@/pages/ZoneDetailPage";

type NavPage =
  | "overview"
  | "climate"
  | "scheduler"
  | "graphs"
  | "analytics"
  | "recipes"
  | "targets"
  | "twin"
  | "floor"
  | "plan"
  | "dosing"
  | "ai"
  | "history"
  | "alerts"
  | "settings";

export function App() {
  const initialSearch = React.useMemo(
    () => new URLSearchParams(window.location.search),
    [],
  );
  const [overview, setOverview] = React.useState<OverviewResponse | null>(null);
  const [status, setStatus] = React.useState<ServerStatus | null>(null);
  const [error, setError] = React.useState<string | null>(null);
  const [locked, setLocked] = React.useState<"login" | "locked" | null>(null);
  const [page, setPage] = React.useState<NavPage>(() => {
    const p = initialSearch.get("page");
    if (p === "forecast") return "twin";
    if (
      p === "overview" ||
      p === "climate" ||
      p === "scheduler" ||
      p === "graphs" ||
      p === "analytics" ||
      p === "recipes" ||
      p === "targets" ||
      p === "twin" ||
      p === "floor" ||
      p === "plan" ||
      p === "dosing" ||
      p === "ai" ||
      p === "history" ||
      p === "alerts" ||
      p === "settings"
    ) {
      return p;
    }
    return "overview";
  });
  const [selectedRoomId, setSelectedRoomId] = React.useState<string | "all">(
    () => initialSearch.get("room") || "all",
  );
  const initialFloorZoneId = React.useMemo(() => {
    const z = Number(initialSearch.get("zone"));
    return Number.isFinite(z) && z > 0 ? z : null;
  }, [initialSearch]);
  const [activeZone, setActiveZone] = React.useState<{
    roomId: string;
    zoneId: number;
  } | null>(null);
  const [dark, setDark] = React.useState(() => {
    const saved = localStorage.getItem("cs-theme");
    return saved ? saved === "dark" : true;
  });
  const [mobileMenu, setMobileMenu] = React.useState(false);
  const [toast, setToast] = React.useState<string | null>(null);
  const [stopConfirmRoom, setStopConfirmRoom] = React.useState<string | null>(
    null,
  );
  const [wateringConfirm, setWateringConfirm] = React.useState<{
    roomId: string;
    roomName: string;
    next: boolean;
  } | null>(null);
  const [cmdOpen, setCmdOpen] = React.useState(false);
  const [cmdQuery, setCmdQuery] = React.useState("");

  const notify = React.useCallback((msg: string) => {
    setToast(msg);
  }, []);

  React.useEffect(() => {
    if (!toast) return;
    const t = setTimeout(() => setToast(null), 4000);
    return () => clearTimeout(t);
  }, [toast]);

  React.useEffect(() => {
    document.documentElement.classList.toggle("dark", dark);
    localStorage.setItem("cs-theme", dark ? "dark" : "light");
  }, [dark]);

  // Ctrl+K / Cmd+K Quick Jump Command Palette
  React.useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        setCmdOpen((o) => !o);
        setCmdQuery("");
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const refresh = React.useCallback(async () => {
    try {
      const data = await api.overview();
      setOverview(data);
      setError(null);
      setLocked(null);
      if (!data.demo_mode) setStatus(await api.status());
    } catch (e) {
      if (e instanceof ApiError && (e.code === "login" || e.code === "locked")) {
        setLocked(e.code);
        setOverview(null);
        return;
      }
      setError(e instanceof Error ? e.message : "Failed to connect to server");
    }
  }, []);

  React.useEffect(() => {
    void refresh();
    if (isStaticDemo()) return;
    const poll = setInterval(refresh, 15000);
    return () => clearInterval(poll);
  }, [refresh]);

  const signedIn = overview !== null && !isStaticDemo();
  React.useEffect(() => {
    if (!signedIn) return;
    const ws = new WebSocket(socketAddress());
    ws.onmessage = () => {
      void refresh();
    };
    return () => ws.close();
  }, [refresh, signedIn]);

  const activeBundle =
    overview?.rooms.find((r) => r.room.id === selectedRoomId) ??
    overview?.rooms.find((r) => r.room.room_type !== "dry_cure") ??
    overview?.rooms[0] ??
    null;

  const navItems: {
    id: NavPage;
    label: string;
    mobileLabel: string;
    icon: React.ComponentType<{ className?: string }>;
    badge?: number;
  }[] = [
    { id: "overview", label: "Overview", mobileLabel: "Overview", icon: LayoutDashboard },
    { id: "climate", label: "Climate & Env", mobileLabel: "Climate", icon: Snowflake },
    { id: "scheduler", label: "Grow Scheduler", mobileLabel: "Scheduler", icon: CalendarRange },
    { id: "graphs", label: "Sensor Graphing", mobileLabel: "Sensor Graphs", icon: Activity },
    // Its runs, photos and curves are made up, so only the demo shows them
    ...(overview?.demo_mode
      ? [{ id: "analytics" as const, label: "Grow Analytics", mobileLabel: "Run Replay", icon: Film }]
      : []),
    { id: "recipes", label: "Strain Recipes", mobileLabel: "Recipes", icon: BookOpen },
    { id: "targets", label: "Targets", mobileLabel: "Targets", icon: Sliders },
    { id: "twin", label: "Forecast", mobileLabel: "Forecast", icon: TrendingUp },
    { id: "floor", label: "Room Remote", mobileLabel: "Room Remote", icon: Smartphone },
    { id: "plan", label: "Grow Plan & Timers", mobileLabel: "Grow Plan", icon: CalendarClock },
    { id: "dosing", label: "Dosing & Tank", mobileLabel: "Dosing", icon: Beaker },
    { id: "ai", label: "AI Control", mobileLabel: "AI Control", icon: Bot },
    { id: "history", label: "History & Logs", mobileLabel: "History", icon: History },
    {
      id: "alerts",
      label: "Alerts & Codes",
      mobileLabel: "Alerts",
      icon: AlertTriangle,
      badge: overview?.active_alerts.length ?? 0,
    },
    { id: "settings", label: "Settings", mobileLabel: "Settings", icon: Settings },
  ];

  // Command palette entries
  const cmdItems = React.useMemo(() => {
    const items: { label: string; group: string; run: () => void }[] = [];
    for (const nav of navItems) {
      items.push({
        label: nav.label,
        group: "Pages",
        run: () => {
          setActiveZone(null);
          setPage(nav.id);
          setCmdOpen(false);
        },
      });
    }
    for (const b of overview?.rooms ?? []) {
      items.push({
        label: b.room.name,
        group: "Rooms",
        run: () => {
          setSelectedRoomId(b.room.id);
          setActiveZone(null);
          setPage("overview");
          setCmdOpen(false);
        },
      });
      for (const z of b.zones) {
        items.push({
          label: `${b.room.name} · ${z.name} (${z.live.phase})`,
          group: "Zones",
          run: () => {
            setSelectedRoomId(b.room.id);
            setActiveZone({ roomId: b.room.id, zoneId: z.id });
            setCmdOpen(false);
          },
        });
      }
    }
    const q = cmdQuery.trim().toLowerCase();
    return q ? items.filter((i) => i.label.toLowerCase().includes(q)) : items;
  }, [overview, cmdQuery]);

  async function confirmStopAll() {
    if (!stopConfirmRoom) return;
    try {
      await api.stopRoom(stopConfirmRoom);
      notify("STOP ALL executed — pump, mainline, and zone valves switched OFF");
      setStopConfirmRoom(null);
      refresh();
    } catch (e) {
      notify(e instanceof Error ? e.message : "Stop all failed");
    }
  }

  async function confirmWateringToggle() {
    if (!wateringConfirm) return;
    try {
      await api.patchRoom(wateringConfirm.roomId, {
        watering_enabled: wateringConfirm.next,
      });
      notify(
        `${wateringConfirm.roomName} watering ${wateringConfirm.next ? "ENABLED" : "PAUSED"}`,
      );
      setWateringConfirm(null);
      refresh();
    } catch (e) {
      notify(e instanceof Error ? e.message : "Failed to update watering switch");
    }
  }

  const primaryMobileNav: {
    id: NavPage;
    label: string;
    icon: React.ComponentType<{ className?: string }>;
  }[] = [
    { id: "overview", label: "Overview", icon: LayoutDashboard },
    { id: "climate", label: "Climate", icon: Snowflake },
    { id: "recipes", label: "Recipes", icon: BookOpen },
    { id: "dosing", label: "Dosing", icon: Beaker },
  ];

  const secondaryMobileNav = navItems.filter(
    (item) => !primaryMobileNav.some((p) => p.id === item.id),
  );
  const isSecondaryActive =
    !activeZone && secondaryMobileNav.some((item) => item.id === page);
  const activeAlertsCount = overview?.active_alerts.length ?? 0;

  return (
    <div className="flex min-h-screen bg-background text-foreground">
      {/* Desktop Sidebar */}
      <aside className="hidden lg:flex w-64 shrink-0 flex-col border-r bg-card/40">
        <div className="flex h-14 items-center gap-2.5 border-b px-5">
          <div className="flex h-8 w-8 items-center justify-center rounded-lg bg-primary text-primary-foreground">
            <Sprout className="h-4 w-4" />
          </div>
          <div className="leading-tight">
            <p className="text-sm font-semibold tracking-tight">Crop Steering</p>
            <p className="text-[11px] text-muted-foreground">Rust Engine{status ? ` · v${status.version}` : ""}</p>
          </div>
        </div>

        {/* Room Switcher */}
        <div className="p-3 border-b space-y-1.5">
          <p className="px-2 text-[11px] font-medium uppercase tracking-wider text-muted-foreground">
            Room
          </p>
          <select
            value={selectedRoomId}
            onChange={(e) => {
              setSelectedRoomId(e.target.value);
              setActiveZone(null);
            }}
            className="h-9 w-full rounded-md border border-input bg-background px-2.5 text-sm font-medium focus:outline-none focus:ring-2 focus:ring-ring"
          >
            <option value="all">All Rooms ({overview?.rooms.length ?? 0})</option>
            {overview?.rooms.map((b) => (
              <option key={b.room.id} value={b.room.id}>
                {b.room.name}
              </option>
            ))}
          </select>
        </div>

        {/* Nav Links */}
        <nav className="flex-1 space-y-1 p-3">
          {navItems.map((item) => {
            const Icon = item.icon;
            const active = !activeZone && page === item.id;
            return (
              <button
                key={item.id}
                type="button"
                onClick={() => {
                  setActiveZone(null);
                  setPage(item.id);
                }}
                className={cn(
                  "flex w-full items-center gap-2.5 rounded-md px-3 py-2 text-sm font-medium transition-colors cursor-pointer",
                  active
                    ? "bg-secondary text-foreground"
                    : "text-muted-foreground hover:bg-accent/70 hover:text-foreground",
                )}
              >
                <Icon className="h-4 w-4 shrink-0" />
                <span className="flex-1 text-left">{item.label}</span>
                {item.badge !== undefined && item.badge > 0 && (
                  <Badge variant="warning" className="px-1.5 py-0 text-[10px]">
                    {item.badge}
                  </Badge>
                )}
              </button>
            );
          })}
        </nav>

        <div className="border-t p-3 text-[11px] text-muted-foreground">
          Software controls never replace physical fail-closed valves or an
          electrical E-stop.
        </div>
      </aside>

      {/* Main Column */}
      <div className="flex flex-1 flex-col min-w-0">
        {/* Top Safety Bar (Mobile-First Compact) */}
        <header className="sticky top-0 z-30 flex h-14 items-center justify-between gap-2 border-b bg-background/95 backdrop-blur px-3 sm:px-4 lg:px-6">
          <div className="flex items-center gap-2 min-w-0">
            {/* Mobile Brand Mark + Compact Room Switcher */}
            <div className="flex lg:hidden items-center gap-2 min-w-0">
              <button
                type="button"
                onClick={() => {
                  setActiveZone(null);
                  setPage("overview");
                  setMobileMenu(false);
                }}
                aria-label="Crop Steering Home"
                className="flex h-8 w-8 shrink-0 items-center justify-center rounded-lg bg-primary text-primary-foreground cursor-pointer"
              >
                <Sprout className="h-4 w-4" />
              </button>
              <select
                value={selectedRoomId}
                onChange={(e) => {
                  setSelectedRoomId(e.target.value);
                  setActiveZone(null);
                }}
                aria-label="Select Room"
                className="h-8 max-w-[138px] sm:max-w-[180px] truncate rounded-md border border-input bg-background px-2 text-xs font-medium focus:outline-none focus:ring-2 focus:ring-ring"
              >
                <option value="all">
                  All Rooms ({overview?.rooms.length ?? 0})
                </option>
                {overview?.rooms.map((b) => (
                  <option key={b.room.id} value={b.room.id}>
                    {b.room.name}
                  </option>
                ))}
              </select>
            </div>

            {overview?.demo_mode ? (
              <Badge variant="info" className="hidden sm:inline-flex">
                Demo Simulator
              </Badge>
            ) : status?.backend_connected === false || error ? (
              <Badge variant="destructive" title={status?.backend_problem ?? undefined}>
                {error ? "No Controller" : "HA Not Connected"}
              </Badge>
            ) : overview?.shadow ? (
              <Badge variant="info">Shadow Only</Badge>
            ) : status ? (
              <Badge variant="success" className="hidden sm:inline-flex">
                Home Assistant
              </Badge>
            ) : null}
            <Button
              variant="outline"
              size="sm"
              className="hidden md:inline-flex h-7 text-xs text-muted-foreground"
              onClick={() => {
                setCmdQuery("");
                setCmdOpen(true);
              }}
            >
              <Search className="h-3 w-3" /> Jump to...{" "}
              <kbd className="ml-1 rounded bg-muted px-1 text-[10px]">Ctrl+K</kbd>
            </Button>
            {overview?.demo_mode && (
              <Button
                variant="outline"
                size="sm"
                className="hidden sm:inline-flex h-7 text-xs"
                onClick={async () => {
                  await api.demoStep(30);
                  notify("Simulated +30m grow time");
                  refresh();
                }}
              >
                <FastForward className="h-3.5 w-3.5" /> +30m
              </Button>
            )}
          </div>

          <div className="flex items-center gap-1.5 sm:gap-2.5 shrink-0">
            {activeBundle && (
              <>
                <div className="flex items-center gap-1.5 sm:gap-2 rounded-md border px-2 py-1">
                  <span className="hidden md:inline text-xs font-medium text-muted-foreground">
                    {activeBundle.room.name}:
                  </span>
                  <span className="text-[11px] sm:text-xs font-medium">
                    Water
                  </span>
                  <Switch
                    checked={activeBundle.room.watering_enabled}
                    onCheckedChange={(next) =>
                      setWateringConfirm({
                        roomId: activeBundle.room.id,
                        roomName: activeBundle.room.name,
                        next,
                      })
                    }
                    aria-label="Room Watering Switch"
                  />
                </div>
                <Button
                  variant="destructive"
                  size="sm"
                  className="h-8 px-2.5 sm:px-3"
                  onClick={() => setStopConfirmRoom(activeBundle.room.id)}
                  aria-label="Stop All Hardware"
                >
                  <OctagonX className="h-4 w-4" />
                  <span className="hidden sm:inline">Stop All</span>
                </Button>
              </>
            )}

            <Button
              variant="ghost"
              size="icon"
              className="h-8 w-8 sm:h-9 sm:w-9"
              onClick={() => setDark(!dark)}
              aria-label="Toggle theme"
            >
              {dark ? (
                <Sun className="h-4 w-4" />
              ) : (
                <Moon className="h-4 w-4" />
              )}
            </Button>
          </div>
        </header>

        {/* Page Content (mobile-first padding + clearance for bottom nav bar) */}
        <main className="flex-1 px-3 py-4 pb-24 sm:px-4 lg:p-6 lg:pb-6 max-w-7xl w-full mx-auto">
          {!error && overview && !overview.demo_mode && status?.backend_connected === false && (
            <div className="mb-4 rounded-xl border border-destructive/40 bg-destructive/10 p-4 text-sm text-destructive">
              <strong>Home Assistant is not connected, so nothing is watered.</strong>{" "}
              {status.backend_problem}
            </div>
          )}
          {locked ? (
            <LoginCard state={locked} onDone={refresh} />
          ) : error ? (
            <div className="rounded-xl border border-destructive/40 bg-destructive/10 p-6 text-sm text-destructive">
              <strong>Connection error:</strong> {error}
            </div>
          ) : !overview ? (
            <div className="py-16 text-center text-sm text-muted-foreground">
              Connecting to Crop Steering Rust engine...
            </div>
          ) : activeZone ? (
            <ZoneDetailPage
              roomId={activeZone.roomId}
              zoneId={activeZone.zoneId}
              onBack={() => setActiveZone(null)}
              onNotify={notify}
            />
          ) : page === "overview" ? (
            <OverviewPage
              overview={overview}
              selectedRoomId={selectedRoomId}
              onSelectZone={(roomId, zoneId) =>
                setActiveZone({ roomId, zoneId })
              }
              onNavigate={(nextPage, roomId) => {
                if (roomId) setSelectedRoomId(roomId);
                setActiveZone(null);
                setPage(nextPage);
              }}
              onRefresh={refresh}
              onNotify={notify}
            />
          ) : page === "climate" ? (
            <ClimatePage
              overview={overview}
              selectedRoomId={selectedRoomId}
              onRefresh={refresh}
              onNotify={notify}
            />
          ) : page === "scheduler" ? (
            <GrowSchedulerPage
              overview={overview}
              onNotify={notify}
              onNavigate={(nextPage) => {
                setActiveZone(null);
                setPage(nextPage);
              }}
            />
          ) : page === "graphs" ? (
            <SensorGraphingPage
              overview={overview}
              selectedRoomId={selectedRoomId}
              onNotify={notify}
            />
          ) : page === "analytics" && overview.demo_mode ? (
            <GrowAnalyticsPage
              overview={overview}
              selectedRoomId={selectedRoomId}
              onNotify={notify}
            />
          ) : page === "recipes" ? (
            <RecipesPage
              overview={overview}
              selectedRoomId={selectedRoomId}
              onRefresh={refresh}
              onNotify={notify}
            />
          ) : page === "targets" ? (
            <TargetsPage
              overview={overview}
              selectedRoomId={selectedRoomId}
              onRefresh={refresh}
              onNotify={notify}
            />
          ) : page === "twin" ? (
            <TwinLabPage
              overview={overview}
              selectedRoomId={selectedRoomId}
              onRefresh={refresh}
              onNotify={notify}
            />
          ) : page === "floor" ? (
            <FloorModePage
              overview={overview}
              selectedRoomId={selectedRoomId}
              initialZoneId={initialFloorZoneId}
              onRefresh={refresh}
              onNotify={notify}
            />
          ) : page === "plan" ? (
            <PlanTimersPage
              overview={overview}
              selectedRoomId={selectedRoomId}
              onRefresh={refresh}
              onNotify={notify}
            />
          ) : page === "dosing" ? (
            <DosingPage
              overview={overview}
              selectedRoomId={selectedRoomId}
              onRefresh={refresh}
              onNotify={notify}
            />
          ) : page === "ai" ? (
            <AiControlPage
              overview={overview}
              selectedRoomId={selectedRoomId}
              onRefresh={refresh}
              onNotify={notify}
            />
          ) : page === "history" ? (
            <HistoryPage
              overview={overview}
              selectedRoomId={selectedRoomId}
              onRefresh={refresh}
              onNotify={notify}
            />
          ) : page === "alerts" ? (
            <AlertsPage onRefresh={refresh} onNotify={notify} />
          ) : page === "analytics" ? (
            <p className="py-16 text-center text-sm text-muted-foreground">
              Grow Analytics replays made-up runs, so it is only in the demo.
            </p>
          ) : (
            <SettingsPage
              overview={overview}
              onRefresh={refresh}
              onNotify={notify}
            />
          )}
        </main>
      </div>

      {/* Mobile Slide-Up Bottom Sheet ("More" Menu) */}
      {mobileMenu && (
        <div className="fixed inset-0 z-40 lg:hidden flex flex-col justify-end">
          <button
            type="button"
            aria-label="Close navigation menu"
            onClick={() => setMobileMenu(false)}
            className="flex-1 bg-black/55 backdrop-blur-[2px]"
          />
          <div className="rounded-t-2xl border-t bg-card px-4 pt-2.5 pb-24 shadow-2xl space-y-3.5">
            <div className="mx-auto h-1 w-10 rounded-full bg-muted-foreground/30" />
            <div className="flex items-center justify-between">
              <span className="text-sm font-semibold tracking-tight">
                All Controls & Pages
              </span>
              <Button
                variant="ghost"
                size="icon"
                className="h-8 w-8"
                onClick={() => setMobileMenu(false)}
                aria-label="Close menu"
              >
                <X className="h-4 w-4" />
              </Button>
            </div>

            {/* Quick Mobile Actions */}
            <div className="flex gap-2">
              {overview?.demo_mode && (
                <Button
                  variant="outline"
                  size="sm"
                  className="flex-1 h-10 text-xs"
                  onClick={async () => {
                    await api.demoStep(30);
                    notify("Simulated +30m grow time");
                    setMobileMenu(false);
                    refresh();
                  }}
                >
                  <FastForward className="h-3.5 w-3.5" /> Step +30m
                </Button>
              )}
              <Button
                variant="outline"
                size="sm"
                className="flex-1 h-10 text-xs"
                onClick={() => {
                  setMobileMenu(false);
                  setCmdQuery("");
                  setCmdOpen(true);
                }}
              >
                <Search className="h-3.5 w-3.5" /> Quick Jump
              </Button>
            </div>

            {/* Secondary Pages Grid */}
            <div className="grid grid-cols-2 gap-2">
              {secondaryMobileNav.map((item) => {
                const Icon = item.icon;
                const active = !activeZone && page === item.id;
                return (
                  <button
                    key={item.id}
                    type="button"
                    onClick={() => {
                      setActiveZone(null);
                      setPage(item.id);
                      setMobileMenu(false);
                    }}
                    className={cn(
                      "flex items-center gap-2.5 rounded-xl border px-3.5 py-3 text-left text-sm font-medium transition-colors cursor-pointer",
                      active
                        ? "border-primary bg-primary/10 text-foreground"
                        : "bg-background/60 text-muted-foreground hover:bg-accent hover:text-foreground",
                    )}
                  >
                    <Icon className="h-4 w-4 shrink-0" />
                    <span className="flex-1 truncate">{item.mobileLabel}</span>
                    {item.badge !== undefined && item.badge > 0 && (
                      <Badge variant="warning" className="px-1.5 py-0 text-[10px]">
                        {item.badge}
                      </Badge>
                    )}
                  </button>
                );
              })}
            </div>
          </div>
        </div>
      )}

      {/* Mobile-First Fixed Bottom Navigation Bar */}
      <nav
        aria-label="Mobile Bottom Navigation"
        className="fixed bottom-0 inset-x-0 z-50 lg:hidden border-t bg-background/95 backdrop-blur-md safe-bottom"
      >
        <div className="grid grid-cols-5 h-16 max-w-lg mx-auto px-1">
          {primaryMobileNav.map((item) => {
            const Icon = item.icon;
            const active = !activeZone && page === item.id && !mobileMenu;
            return (
              <button
                key={item.id}
                type="button"
                onClick={() => {
                  setActiveZone(null);
                  setPage(item.id);
                  setMobileMenu(false);
                }}
                className={cn(
                  "flex flex-col items-center justify-center gap-1 rounded-lg transition-colors cursor-pointer",
                  active
                    ? "text-foreground font-semibold"
                    : "text-muted-foreground hover:text-foreground",
                )}
              >
                <div
                  className={cn(
                    "flex h-7 w-12 items-center justify-center rounded-full transition-colors",
                    active ? "bg-primary/15 text-primary" : "",
                  )}
                >
                  <Icon className="h-4 w-4" />
                </div>
                <span className="text-[11px] leading-none">{item.label}</span>
              </button>
            );
          })}

          <button
            type="button"
            onClick={() => setMobileMenu((o) => !o)}
            className={cn(
              "relative flex flex-col items-center justify-center gap-1 rounded-lg transition-colors cursor-pointer",
              mobileMenu || isSecondaryActive
                ? "text-foreground font-semibold"
                : "text-muted-foreground hover:text-foreground",
            )}
          >
            <div
              className={cn(
                "relative flex h-7 w-12 items-center justify-center rounded-full transition-colors",
                mobileMenu || isSecondaryActive
                  ? "bg-primary/15 text-primary"
                  : "",
              )}
            >
              <LayoutGrid className="h-4 w-4" />
              {activeAlertsCount > 0 && (
                <span className="absolute -top-0.5 right-2 flex h-4 min-w-4 items-center justify-center rounded-full bg-amber-500 px-1 text-[9px] font-bold text-zinc-950 tabular-nums">
                  {activeAlertsCount}
                </span>
              )}
            </div>
            <span className="text-[11px] leading-none">More</span>
          </button>
        </div>
      </nav>

      {/* Toast Notification (lifted above bottom bar on mobile) */}
      {toast && (
        <div className="fixed bottom-20 left-3 right-3 sm:left-auto sm:right-4 lg:bottom-4 z-50 rounded-lg border bg-card px-4 py-2.5 text-sm font-medium shadow-lg">
          {toast}
        </div>
      )}

      {/* Ctrl+K Quick Jump Command Palette */}
      <Dialog
        open={cmdOpen}
        onOpenChange={setCmdOpen}
        title="Jump to Room, Zone, or Page"
        description="Type to filter and press click to navigate immediately."
      >
        <div className="space-y-3">
          <Input
            autoFocus
            placeholder="Search rooms, zones, targets, dosing, alerts..."
            value={cmdQuery}
            onChange={(e) => setCmdQuery(e.target.value)}
          />
          <div className="max-h-64 overflow-y-auto divide-y rounded-lg border text-sm">
            {cmdItems.length === 0 ? (
              <p className="p-4 text-center text-xs text-muted-foreground">
                No matches found.
              </p>
            ) : (
              cmdItems.map((item, idx) => (
                <button
                  key={idx}
                  type="button"
                  onClick={item.run}
                  className="flex w-full items-center justify-between px-3 py-2 text-left hover:bg-accent cursor-pointer"
                >
                  <span>{item.label}</span>
                  <span className="text-[11px] text-muted-foreground">
                    {item.group}
                  </span>
                </button>
              ))
            )}
          </div>
        </div>
      </Dialog>

      {/* Confirm Stop All Dialog */}
      <Dialog
        open={stopConfirmRoom !== null}
        onOpenChange={(o) => !o && setStopConfirmRoom(null)}
        title="Stop All Irrigation Hardware?"
        description="Immediately closes every zone valve, closes the main line, switches off the pump, and disables automatic watering for this room."
        footer={
          <>
            <Button variant="outline" onClick={() => setStopConfirmRoom(null)}>
              Cancel
            </Button>
            <Button variant="destructive" onClick={confirmStopAll}>
              <OctagonX className="h-4 w-4" /> Confirm Stop All
            </Button>
          </>
        }
      >
        <p className="text-xs text-muted-foreground">
          Reminder: in an electrical or flood emergency, always use the physical
          disconnect switch for your room.
        </p>
      </Dialog>

      {/* Confirm Watering Toggle Dialog */}
      <Dialog
        open={wateringConfirm !== null}
        onOpenChange={(o) => !o && setWateringConfirm(null)}
        title={
          wateringConfirm?.next
            ? `Enable Automatic Watering · ${wateringConfirm.roomName}`
            : `Pause Automatic Watering · ${wateringConfirm?.roomName}`
        }
        description={
          wateringConfirm?.next
            ? "The Rust controller will run safety checks before every shot and operate pumps and valves automatically."
            : "No automatic shots will run until you re-enable watering."
        }
        footer={
          <>
            <Button variant="outline" onClick={() => setWateringConfirm(null)}>
              Cancel
            </Button>
            <Button onClick={confirmWateringToggle}>Confirm</Button>
          </>
        }
      >
        <p className="text-xs text-muted-foreground">
          All hardware commands are verified with switch readback before
          continuing.
        </p>
      </Dialog>
    </div>
  );
}

function LoginCard({ state, onDone }: { state: "login" | "locked"; onDone: () => void }) {
  const [token, setToken] = React.useState("");
  const [problem, setProblem] = React.useState<string | null>(null);

  if (state === "locked") {
    return (
      <div className="mx-auto mt-12 max-w-md rounded-xl border bg-card p-6 text-sm space-y-2">
        <p className="font-semibold">This server is locked</p>
        <p className="text-muted-foreground">
          It listens on the network and has no access token. Set CROP_STEERING_TOKEN to at least 16
          characters and restart it. The controller itself keeps running.
        </p>
      </div>
    );
  }
  return (
    <form
      className="mx-auto mt-12 max-w-md rounded-xl border bg-card p-6 text-sm space-y-3"
      onSubmit={async (e) => {
        e.preventDefault();
        try {
          await api.login(token);
          onDone();
        } catch (err) {
          setProblem(err instanceof Error ? err.message : "Sign-in failed");
        }
      }}
    >
      <p className="font-semibold">Sign in</p>
      <Input
        autoFocus
        type="password"
        autoComplete="current-password"
        placeholder="Access token"
        value={token}
        onChange={(e) => setToken(e.target.value)}
      />
      {problem && <p className="text-xs text-destructive">{problem}</p>}
      <Button type="submit" disabled={!token}>
        Sign in
      </Button>
    </form>
  );
}
