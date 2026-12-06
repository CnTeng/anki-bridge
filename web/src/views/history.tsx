import { BookCheck, Trash2 } from "lucide-preact";
import { useEffect, useState } from "preact/hooks";
import { type LookupHistoryItem, api } from "../api";
import { destructiveBtnClass, formatTime } from "./ui";

export function HistoryTab({ onError }: { onError: (message: string | null) => void }) {
  const [items, setItems] = useState<LookupHistoryItem[]>([]);
  const [loading, setLoading] = useState(true);
  const [onlyMissing, setOnlyMissing] = useState(false);

  const load = async () => {
    try {
      const res = await api.lookups();
      setItems(res.lookups);
    } catch (err) {
      onError(err instanceof Error ? err.message : "Failed to load lookup history");
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    void load();
    const onVisible = () => {
      if (document.visibilityState === "visible") void load();
    };
    document.addEventListener("visibilitychange", onVisible);
    return () => document.removeEventListener("visibilitychange", onVisible);
  }, []);

  const onDelete = async (word: string) => {
    onError(null);
    try {
      await api.deleteLookup(word);
      setItems((prev) => prev.filter((item) => item.word.toLowerCase() !== word.toLowerCase()));
    } catch (err) {
      onError(err instanceof Error ? err.message : "Failed to remove word");
    }
  };

  const visible = onlyMissing ? items.filter((item) => !item.in_anki) : items;

  return (
    <section class="space-y-5">
      <div class="flex flex-wrap items-start justify-between gap-3">
        <div class="space-y-1">
          <h1 class="text-foreground text-xl font-semibold">Lookup History</h1>
          <p class="text-muted-foreground text-sm">
            Words looked up across your devices, ranked by frequency.
          </p>
        </div>

        <div class="bg-surface-low border-border/70 inline-flex rounded-full border p-0.5 text-xs font-medium">
          {[
            { id: false, label: "All" },
            { id: true, label: "Not in Anki" },
          ].map((opt) => (
            <button
              key={String(opt.id)}
              type="button"
              onClick={() => setOnlyMissing(opt.id)}
              class={`cursor-pointer rounded-full px-3 py-1 transition-colors ${
                onlyMissing === opt.id
                  ? "bg-primary-container text-primary-container-foreground"
                  : "text-muted-foreground hover:text-foreground"
              }`}
            >
              {opt.label}
            </button>
          ))}
        </div>
      </div>

      {loading ? (
        <p class="text-muted-foreground text-sm">Loading history...</p>
      ) : visible.length === 0 ? (
        <p class="border-border/70 text-muted-foreground rounded-2xl border border-dashed px-4 py-8 text-center text-xs">
          {onlyMissing
            ? "No uncaptured words yet — words you look up in OneDict will appear here."
            : "No lookup history recorded yet."}
        </p>
      ) : (
        <ul class="border-border/70 divide-border/70 divide-y overflow-hidden rounded-2xl border">
          {visible.map((item) => (
            <li
              key={item.word.toLowerCase()}
              class="hover:bg-surface-low flex items-center justify-between gap-4 px-4 py-3 transition-colors"
            >
              <div class="min-w-0 space-y-1">
                <div class="flex flex-wrap items-center gap-2">
                  <span class="text-foreground text-sm font-medium">{item.word}</span>
                  <span class="bg-primary-container/75 text-primary-container-foreground ring-primary/15 rounded-full px-2 py-0.5 text-[11px] font-medium tabular-nums ring-1 ring-inset">
                    {item.count}×
                  </span>
                  {item.in_anki && (
                    <span class="bg-success/12 text-success ring-success/20 inline-flex items-center gap-1 rounded-full px-2 py-0.5 text-[11px] font-medium ring-1 ring-inset">
                      <BookCheck class="size-3" />
                      <span>In Anki</span>
                    </span>
                  )}
                </div>
                {item.last_context && (
                  <p class="text-muted-foreground line-clamp-1 text-xs">{item.last_context}</p>
                )}
                <div class="text-muted-foreground text-[11px]">
                  Last seen {formatTime(item.last_seen_at)}
                </div>
              </div>
              <button
                type="button"
                onClick={() => void onDelete(item.word)}
                class={destructiveBtnClass}
              >
                <Trash2 class="size-3.5" />
                <span>Dismiss</span>
              </button>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
