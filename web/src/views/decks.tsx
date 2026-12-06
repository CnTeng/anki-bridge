import { Plus, RefreshCw } from "lucide-preact";
import { useState } from "preact/hooks";
import { type DeckOverview, api } from "../api";
import { inputClass, outlineBtnClass, primaryBtnClass } from "./ui";

export function DecksTab({
  overview,
  loading,
  onReload,
  onError,
}: {
  overview: DeckOverview | null;
  loading: boolean;
  onReload: () => Promise<void>;
  onError: (message: string | null) => void;
}) {
  const [newDeckName, setNewDeckName] = useState("");
  const [creating, setCreating] = useState(false);

  const onCreateDeck = async (e: Event) => {
    e.preventDefault();
    const name = newDeckName.trim();
    if (!name) return;
    setCreating(true);
    onError(null);
    try {
      await api.createDeck(name);
      setNewDeckName("");
      await onReload();
    } catch (err) {
      onError(err instanceof Error ? err.message : "Failed to create deck");
    } finally {
      setCreating(false);
    }
  };

  return (
    <section class="space-y-5">
      <div class="flex items-start justify-between gap-4">
        <div class="space-y-1">
          <h1 class="text-foreground text-xl font-semibold">Decks</h1>
          <p class="text-muted-foreground text-sm">Manage decks in your Anki collection.</p>
        </div>
        <button
          type="button"
          disabled={loading}
          onClick={() => void onReload()}
          class={outlineBtnClass}
        >
          <RefreshCw class={`size-3.5 ${loading ? "animate-spin" : ""}`} />
          <span>Refresh</span>
        </button>
      </div>

      <div class="grid grid-cols-3 gap-3">
        <div class="bg-surface-low border-border/70 rounded-2xl border p-4">
          <div class="text-muted-foreground text-xs">Decks</div>
          <div class="text-foreground mt-1 text-2xl font-semibold">
            {overview ? overview.decks.length : "—"}
          </div>
        </div>
        <div class="bg-surface-low border-border/70 rounded-2xl border p-4">
          <div class="text-muted-foreground text-xs">Notes</div>
          <div class="text-foreground mt-1 text-2xl font-semibold">
            {overview ? overview.total_notes : "—"}
          </div>
        </div>
        <div class="bg-surface-low border-border/70 rounded-2xl border p-4">
          <div class="text-muted-foreground text-xs">Cards</div>
          <div class="text-foreground mt-1 text-2xl font-semibold">
            {overview ? overview.total_cards : "—"}
          </div>
        </div>
      </div>

      <form onSubmit={(e) => void onCreateDeck(e)} class="flex gap-2">
        <input
          type="text"
          value={newDeckName}
          onInput={(e) => setNewDeckName(e.currentTarget.value)}
          placeholder="New deck name (e.g. English::Vocab)"
          class={inputClass}
        />
        <button
          type="submit"
          disabled={creating || !newDeckName.trim()}
          class={primaryBtnClass}
        >
          <Plus class="size-4" />
          <span>Add</span>
        </button>
      </form>

      {overview && overview.decks.length > 0 ? (
        <ul class="border-border/70 divide-border/70 divide-y overflow-hidden rounded-2xl border">
          {overview.decks.map((deck) => (
            <li
              key={deck.id}
              class="hover:bg-surface-low flex items-center justify-between gap-4 px-4 py-3 transition-colors"
            >
              <span class="text-foreground truncate text-sm font-medium">{deck.name}</span>
              <span class="bg-secondary text-muted-foreground shrink-0 rounded-full px-2.5 py-0.5 text-xs">
                {deck.card_count} cards
              </span>
            </li>
          ))}
        </ul>
      ) : (
        !loading && (
          <p class="border-border/70 text-muted-foreground rounded-2xl border border-dashed px-4 py-8 text-center text-xs">
            No decks found yet.
          </p>
        )
      )}
    </section>
  );
}
