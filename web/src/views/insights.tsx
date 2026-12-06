import { Activity, Flame, Target, TriangleAlert } from "lucide-preact";
import { useEffect, useMemo, useState } from "preact/hooks";
import { type InsightsData, api } from "../api";

const MONTHS = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
const WEEKDAYS: [number, string][] = [
  [1, "Mon"],
  [3, "Wed"],
  [5, "Fri"],
];
const CELL_FILLS = [
  "fill-surface-high/90",
  "fill-success/25",
  "fill-success/48",
  "fill-success/72",
  "fill-success",
];
const LEGEND_BG = [
  "bg-surface-high/90",
  "bg-success/25",
  "bg-success/48",
  "bg-success/72",
  "bg-success",
];

const CELL = 11;
const GAP = 3;
const STEP = CELL + GAP;
const LEFT = 28;
const TOP = 16;
const SVG_H = TOP + 7 * STEP - GAP;

function formatIsoLocal(date: Date): string {
  const y = date.getFullYear();
  const m = String(date.getMonth() + 1).padStart(2, "0");
  const d = String(date.getDate()).padStart(2, "0");
  return `${y}-${m}-${d}`;
}

function intensityLevel(count: number, max: number): number {
  if (count <= 0) return 0;
  if (max <= 4) return Math.min(4, count);
  return Math.min(4, Math.ceil((count / max) * 4));
}

function ReviewHeatmap({
  year,
  availableYears,
  onSelectYear,
  heatmap,
  total,
}: {
  year: number;
  availableYears: number[];
  onSelectYear: (year: number) => void;
  heatmap: InsightsData["heatmap"];
  total: number;
}) {
  const { cells, monthLabels, weekCount } = useMemo(() => {
    const byDate = new Map(heatmap.map((d) => [d.date, d.count]));
    const max = heatmap.reduce((acc, d) => Math.max(acc, d.count), 0);

    const jan1 = new Date(year, 0, 1);
    const dec31 = new Date(year, 11, 31);
    const start = new Date(jan1);
    start.setDate(start.getDate() - jan1.getDay());
    const end = new Date(dec31);
    end.setDate(end.getDate() + (6 - dec31.getDay()));

    const items: { w: number; d: number; date: string; count: number; level: number }[] = [];
    const labels: { w: number; label: string }[] = [];
    let prevMonth = -1;
    let lastLabelW = -4;

    const cursor = new Date(start);
    let w = 0;
    while (cursor <= end) {
      for (let d = 0; d < 7; d++) {
        if (cursor.getFullYear() === year) {
          const date = formatIsoLocal(cursor);
          const count = byDate.get(date) ?? 0;
          const month = cursor.getMonth();
          if (month !== prevMonth) {
            prevMonth = month;
            if (w - lastLabelW >= 3) {
              labels.push({ w, label: MONTHS[month] });
              lastLabelW = w;
            }
          }
          items.push({ w, d, date, count, level: intensityLevel(count, max) });
        }
        cursor.setDate(cursor.getDate() + 1);
      }
      w++;
    }

    return { cells: items, monthLabels: labels, weekCount: w };
  }, [year, heatmap]);

  const svgWidth = LEFT + weekCount * STEP - GAP;

  return (
    <div class="border-border/70 bg-surface-low rounded-2xl border p-4">
      <div class="mb-3 flex flex-wrap items-center justify-between gap-2">
        <span class="text-foreground text-sm font-medium">
          <span class="tabular-nums">{total.toLocaleString()}</span> reviews in{" "}
          <span class="tabular-nums">{year}</span>
        </span>
        <div class="flex items-center gap-3">
          {availableYears.length > 1 && (
            <div class="bg-background border-border/70 inline-flex rounded-full border p-0.5 text-[11px] font-medium tabular-nums">
              {availableYears.map((y) => (
                <button
                  key={y}
                  type="button"
                  onClick={() => onSelectYear(y)}
                  class={`cursor-pointer rounded-full px-2.5 py-0.5 transition-colors ${
                    y === year
                      ? "bg-primary-container text-primary-container-foreground"
                      : "text-muted-foreground hover:text-foreground"
                  }`}
                >
                  {y}
                </button>
              ))}
            </div>
          )}
          <div class="text-muted-foreground flex items-center gap-1 text-[11px]">
            <span>Less</span>
            {LEGEND_BG.map((cls, i) => (
              <span key={i} class={`inline-block size-2.5 rounded-[2.5px] ${cls}`} />
            ))}
            <span>More</span>
          </div>
        </div>
      </div>

      <svg
        viewBox={`0 0 ${svgWidth} ${SVG_H}`}
        role="img"
        aria-label={`${total.toLocaleString()} reviews in ${year}`}
        class="block h-auto w-full select-none"
      >
        {monthLabels.map(({ w, label }) => (
          <text
            key={`${w}-${label}`}
            x={LEFT + w * STEP}
            y={10}
            class="fill-muted-foreground text-[10px]"
          >
            {label}
          </text>
        ))}

        {WEEKDAYS.map(([d, label]) => (
          <text
            key={label}
            x={0}
            y={TOP + d * STEP + CELL - 1.5}
            class="fill-muted-foreground text-[10px]"
          >
            {label}
          </text>
        ))}

        {cells.map((cell) => (
          <rect
            key={cell.date}
            x={LEFT + cell.w * STEP}
            y={TOP + cell.d * STEP}
            width={CELL}
            height={CELL}
            rx={2.5}
            class={`${CELL_FILLS[cell.level]} stroke-border/40 stroke-[0.5]`}
          >
            <title>{`${cell.date} · ${cell.count} review${cell.count === 1 ? "" : "s"}`}</title>
          </rect>
        ))}
      </svg>
    </div>
  );
}

export function InsightsTab({ onError }: { onError: (message: string | null) => void }) {
  const [data, setData] = useState<InsightsData | null>(null);
  const [selectedYear, setSelectedYear] = useState<number | undefined>(undefined);
  const [loading, setLoading] = useState(true);

  useEffect(() => {
    let active = true;
    const load = () => {
      api
        .insights(selectedYear)
        .then((res) => {
          if (active) setData(res);
        })
        .catch((err) => {
          if (active) onError(err instanceof Error ? err.message : "Failed to load insights");
        })
        .finally(() => {
          if (active) setLoading(false);
        });
    };
    load();
    const onVisible = () => {
      if (document.visibilityState === "visible") load();
    };
    document.addEventListener("visibilitychange", onVisible);
    return () => {
      active = false;
      document.removeEventListener("visibilitychange", onVisible);
    };
  }, [selectedYear]);

  const segments = useMemo(() => {
    if (!data) return [];
    const m = data.maturity;
    const total = m.new + m.learning + m.young + m.mature + m.suspended;
    if (total === 0) return [];
    return [
      { label: "Mature", count: m.mature, color: "bg-success" },
      { label: "Young", count: m.young, color: "bg-primary" },
      { label: "Learning", count: m.learning, color: "bg-primary/50" },
      { label: "New", count: m.new, color: "bg-muted-foreground/35" },
      { label: "Suspended", count: m.suspended, color: "bg-destructive/45" },
    ]
      .filter((s) => s.count > 0)
      .map((s) => ({ ...s, pct: (s.count / total) * 100 }));
  }, [data]);

  return (
    <section class="space-y-5">
      <div class="space-y-1">
        <h1 class="text-foreground text-xl font-semibold">Insights</h1>
        <p class="text-muted-foreground text-sm">
          Review activity, memory maturity, and cards that need extra attention.
        </p>
      </div>

      {loading || !data ? (
        <p class="text-muted-foreground text-sm">Loading insights...</p>
      ) : (
        <>
          <div class="grid grid-cols-3 gap-3">
            {[
              { label: "30d Reviews", value: data.reviews_30d.toLocaleString(), icon: Activity },
              {
                label: "30d Accuracy",
                value: data.reviews_30d > 0 ? `${data.accuracy_30d}%` : "—",
                icon: Target,
              },
              {
                label: "Streak",
                value: `${data.streak_days}d`,
                icon: Flame,
              },
            ].map(({ label, value, icon: Icon }) => (
              <div
                key={label}
                class="bg-surface-low border-border/70 flex flex-col gap-2 rounded-2xl border p-4"
              >
                <div class="text-muted-foreground flex items-center justify-between text-xs font-medium">
                  <span>{label}</span>
                  <Icon class="size-3.5 opacity-70" />
                </div>
                <div class="text-foreground text-2xl font-semibold tracking-tight tabular-nums">
                  {value}
                </div>
              </div>
            ))}
          </div>

          <ReviewHeatmap
            year={data.year}
            availableYears={data.available_years}
            onSelectYear={setSelectedYear}
            heatmap={data.heatmap}
            total={data.total_reviews_year}
          />

          {segments.length > 0 && (
            <div class="border-border/70 bg-surface-low space-y-3 rounded-2xl border p-4">
              <div class="text-foreground text-sm font-medium">Card Maturity</div>
              <div class="bg-surface-high flex h-2.5 w-full overflow-hidden rounded-full">
                {segments.map((s) => (
                  <div
                    key={s.label}
                    style={{ width: `${s.pct}%` }}
                    title={`${s.label}: ${s.count}`}
                    class={s.color}
                  />
                ))}
              </div>
              <div class="flex flex-wrap gap-x-4 gap-y-1.5 text-xs">
                {segments.map((s) => (
                  <span key={s.label} class="text-muted-foreground inline-flex items-center gap-1.5">
                    <span class={`size-2 rounded-full ${s.color}`} />
                    <span>{s.label}</span>
                    <span class="text-foreground font-medium tabular-nums">{s.count}</span>
                  </span>
                ))}
              </div>
            </div>
          )}

          <div class="space-y-2.5">
            <h2 class="text-foreground text-sm font-medium">Top Leeches</h2>
            {data.leeches.length === 0 ? (
              <p class="border-border/70 text-muted-foreground rounded-2xl border border-dashed px-4 py-6 text-center text-xs">
                No leeches yet — cards forgotten 2+ times will appear here.
              </p>
            ) : (
              <ul class="border-border/70 divide-border/70 divide-y overflow-hidden rounded-2xl border">
                {data.leeches.map((item) => (
                  <li
                    key={item.note_id}
                    class="hover:bg-surface-low flex items-center justify-between gap-4 px-4 py-3 transition-colors"
                  >
                    <span class="text-foreground truncate text-sm font-medium">{item.word}</span>
                    <div class="flex shrink-0 items-center gap-2">
                      <span class="text-muted-foreground text-xs tabular-nums">
                        {item.reps} reps · {item.interval_days}d
                      </span>
                      <span class="bg-destructive/12 text-destructive ring-destructive/20 inline-flex items-center gap-1 rounded-full px-2.5 py-0.5 text-xs font-medium tabular-nums ring-1 ring-inset">
                        <TriangleAlert class="size-3" />
                        <span>{item.lapses} lapses</span>
                      </span>
                    </div>
                  </li>
                ))}
              </ul>
            )}
          </div>
        </>
      )}
    </section>
  );
}
