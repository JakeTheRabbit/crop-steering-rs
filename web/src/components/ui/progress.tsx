import { cn } from "@/lib/utils";

export function Progress({
  value,
  className,
  indicatorClassName,
}: {
  value: number;
  className?: string;
  indicatorClassName?: string;
}) {
  const clamped = Math.max(0, Math.min(100, Number.isFinite(value) ? value : 0));
  return (
    <div
      className={cn(
        "relative h-2 w-full overflow-hidden rounded-full bg-secondary",
        className,
      )}
    >
      <div
        className={cn(
          "h-full rounded-full bg-primary transition-all duration-300",
          indicatorClassName,
        )}
        style={{ width: `${clamped}%` }}
      />
    </div>
  );
}

export function TabsList({
  items,
  value,
  onChange,
}: {
  items: { value: string; label: string; badge?: number }[];
  value: string;
  onChange: (value: string) => void;
}) {
  return (
    <div className="inline-flex max-w-full overflow-x-auto h-9 items-center rounded-lg bg-muted p-1 text-muted-foreground">
      {items.map((item) => (
        <button
          key={item.value}
          type="button"
          onClick={() => onChange(item.value)}
          className={cn(
            "inline-flex shrink-0 whitespace-nowrap items-center gap-1.5 rounded-md px-3 py-1 text-sm font-medium transition-all cursor-pointer",
            value === item.value
              ? "bg-background text-foreground shadow-xs"
              : "hover:text-foreground",
          )}
        >
          {item.label}
          {item.badge !== undefined && item.badge > 0 && (
            <span className="rounded-full bg-primary/15 px-1.5 text-[11px] font-semibold text-foreground tabular-nums">
              {item.badge}
            </span>
          )}
        </button>
      ))}
    </div>
  );
}
