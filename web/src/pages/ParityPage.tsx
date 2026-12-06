import * as React from "react";
import { Map, Search } from "lucide-react";
import { Badge } from "@/components/ui/badge";
import {
  Card,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Input } from "@/components/ui/input";
import { Progress, TabsList } from "@/components/ui/progress";
import {
  PARITY_DOMAINS,
  PARITY_GROUPS,
  PARITY_STATUS_LABEL,
  parityCounts,
  type ParityDomain,
  type ParityStatus,
} from "@/lib/parity-map";

type StatusFilter = "all" | ParityStatus;

const STATUS_VARIANT: Record<
  ParityStatus,
  "success" | "warning" | "secondary"
> = {
  ported: "success",
  partial: "warning",
  not_started: "secondary",
};

function matchesQuery(domain: ParityDomain, query: string): boolean {
  if (!query) return true;
  const haystack = [
    domain.name,
    domain.group,
    domain.ha,
    domain.summary,
    domain.notes,
    domain.module ?? "no module",
    ...domain.related.flatMap((ref) => [ref.path, ref.role]),
  ]
    .join("\n")
    .toLowerCase();
  return haystack.includes(query);
}

export function ParityPage() {
  const counts = React.useMemo(() => parityCounts(), []);
  const [filter, setFilter] = React.useState<StatusFilter>("all");
  const [query, setQuery] = React.useState("");

  const normalizedQuery = query.trim().toLowerCase();
  const visible = PARITY_DOMAINS.filter((domain) => {
    if (filter !== "all" && domain.status !== filter) return false;
    return matchesQuery(domain, normalizedQuery);
  });

  const groups = PARITY_GROUPS.map((group) => ({
    group,
    domains: visible.filter((domain) => domain.group === group),
  })).filter((section) => section.domains.length > 0);

  return (
    <div className="space-y-6">
      <div className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0">
          <h1 className="text-xl font-semibold tracking-tight flex items-center gap-2">
            <Map className="h-5 w-5 shrink-0 text-muted-foreground" />
            Facility Parity Map
          </h1>
          <p className="mt-1 max-w-2xl text-sm text-muted-foreground">
            Each Home Assistant automation domain, its port status, and the
            crop-steering-rs module that implements it. This inventory ships
            with the static demo and does not call a backend.
          </p>
        </div>
        <TabsList
          value={filter}
          onChange={(value) => setFilter(value as StatusFilter)}
          items={[
            { value: "all", label: "All", badge: counts.total },
            { value: "ported", label: "Ported", badge: counts.ported },
            { value: "partial", label: "Partial", badge: counts.partial },
            {
              value: "not_started",
              label: "Not started",
              badge: counts.notStarted,
            },
          ]}
        />
      </div>

      <div className="grid grid-cols-2 gap-2.5 sm:gap-4 lg:grid-cols-4">
        <Card>
          <CardContent className="p-3 sm:p-4">
            <p className="text-[11px] sm:text-xs font-medium text-muted-foreground">
              Ported
            </p>
            <p className="mt-0.5 text-lg sm:text-xl font-semibold tabular-nums">
              {counts.ported}
            </p>
            <p className="text-[11px] text-muted-foreground">
              of {counts.total} domains
            </p>
          </CardContent>
        </Card>
        <Card>
          <CardContent className="p-3 sm:p-4">
            <p className="text-[11px] sm:text-xs font-medium text-muted-foreground">
              Partial
            </p>
            <p className="mt-0.5 text-lg sm:text-xl font-semibold tabular-nums">
              {counts.partial}
            </p>
            <p className="text-[11px] text-muted-foreground">
              started, not finished
            </p>
          </CardContent>
        </Card>
        <Card>
          <CardContent className="p-3 sm:p-4">
            <p className="text-[11px] sm:text-xs font-medium text-muted-foreground">
              Not started
            </p>
            <p className="mt-0.5 text-lg sm:text-xl font-semibold tabular-nums">
              {counts.notStarted}
            </p>
            <p className="text-[11px] text-muted-foreground">
              no module in this repo
            </p>
          </CardContent>
        </Card>
        <Card>
          <CardContent className="p-3 sm:p-4">
            <p className="text-[11px] sm:text-xs font-medium text-muted-foreground">
              Ported share
            </p>
            <p className="mt-0.5 text-lg sm:text-xl font-semibold tabular-nums">
              {counts.portedPct}%
            </p>
            <Progress value={counts.portedPct} className="mt-2" />
          </CardContent>
        </Card>
      </div>

      <div className="relative max-w-md">
        <Search className="pointer-events-none absolute left-2.5 top-1/2 h-3.5 w-3.5 -translate-y-1/2 text-muted-foreground" />
        <Input
          value={query}
          onChange={(event) => setQuery(event.target.value)}
          placeholder="Search domains, modules, or HA entities"
          aria-label="Search parity domains"
          className="pl-8"
        />
      </div>

      <p className="text-xs text-muted-foreground tabular-nums">
        Showing {visible.length} of {counts.total} domains
        {normalizedQuery ? ` matching “${query.trim()}”` : ""}.
      </p>

      {groups.length === 0 ? (
        <Card>
          <CardContent className="py-10 text-center text-sm text-muted-foreground">
            No domains match this filter.
          </CardContent>
        </Card>
      ) : (
        groups.map((section) => (
          <Card key={section.group}>
            <CardHeader className="pb-3">
              <CardTitle className="text-base">{section.group}</CardTitle>
              <CardDescription>
                {section.domains.length}{" "}
                {section.domains.length === 1 ? "domain" : "domains"}
              </CardDescription>
            </CardHeader>
            <CardContent className="px-0 pb-0">
              <ul className="divide-y">
                {section.domains.map((domain) => (
                  <li key={domain.id} className="px-5 py-4">
                    <div className="flex flex-wrap items-start justify-between gap-2">
                      <div className="min-w-0">
                        <p className="font-medium tracking-tight">
                          {domain.name}
                        </p>
                        <p className="mt-0.5 text-xs text-muted-foreground">
                          {domain.ha}
                        </p>
                      </div>
                      <Badge variant={STATUS_VARIANT[domain.status]}>
                        {PARITY_STATUS_LABEL[domain.status]}
                      </Badge>
                    </div>
                    <p className="mt-2 text-sm text-muted-foreground">
                      {domain.summary}
                    </p>
                    <div className="mt-3 space-y-1.5">
                      {domain.module ? (
                        <p className="break-all font-mono text-xs">
                          <span className="mr-2 font-sans text-[11px] font-medium uppercase tracking-wide text-muted-foreground">
                            Module
                          </span>
                          {domain.module}
                        </p>
                      ) : (
                        <p className="text-xs font-medium text-muted-foreground">
                          No crop-steering-rs module for this domain.
                        </p>
                      )}
                      {domain.related.map((ref) => (
                        <p
                          key={ref.path}
                          className="break-all font-mono text-xs text-muted-foreground"
                        >
                          <span className="mr-2 font-sans text-[11px] uppercase tracking-wide">
                            Also
                          </span>
                          {ref.path}
                          <span className="mt-0.5 block font-sans text-[11px] normal-case tracking-normal">
                            {ref.role}
                          </span>
                        </p>
                      ))}
                    </div>
                    <p className="mt-2 text-xs leading-relaxed text-muted-foreground">
                      {domain.notes}
                    </p>
                  </li>
                ))}
              </ul>
            </CardContent>
          </Card>
        ))
      )}
    </div>
  );
}
