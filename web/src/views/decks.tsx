import { CreditCard, FileText, Layers, Plus, Trash2 } from "lucide-preact";
import { useState } from "preact/hooks";
import { type DeckOverview, type DeckSummary, api } from "../api";
import { destructiveBtnClass, inputClass, primaryBtnClass } from "./ui";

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

  const onDeleteDeck = async (deck: DeckSummary) => {
    const msg =
      deck.card_count > 0
        ? `Delete deck "${deck.name}" and its ${deck.card_count} cards?`
        : `Delete deck "${deck.name}"?`;
    if (!window.confirm(msg)) return;
    onError(null);
    try {
      await api.deleteDeck(deck.id);
      await onReload();
    } catch (err) {
      onError(err instanceof Error ? err.message : "Failed to delete deck");
    }
  };

  return (
    <section class="space-y-5">
      <div class="space-y-1">
        <h1 class="text-foreground text-xl font-semibold">Decks</h1>
        <p class="text-muted-foreground text-sm">Manage decks in your Anki collection.</p>
      </div>

      <div class="grid grid-cols-3 gap-3">
        {[
          { label: "Decks", value: overview?.decks.length, icon: Layers },
          { label: "Notes", value: overview?.total_notes, icon: FileText },
          { label: "Cards", value: overview?.total_cards, icon: CreditCard },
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
              {value ?? "—"}
            </div>
          </div>
        ))}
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
              <div class="flex shrink-0 items-center gap-2">
                <span class="bg-secondary text-muted-foreground ring-border/60 rounded-full px-2.5 py-0.5 text-xs tabular-nums ring-1 ring-inset">
                  {deck.card_count} cards
                </span>
                {deck.id !== 1 && (
                  <button
                    type="button"
                    onClick={() => void onDeleteDeck(deck)}
                    class={destructiveBtnClass}
                  >
                    <Trash2 class="size-3.5" />
                    <span>Delete</span>
                  </button>
                )}
              </div>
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
