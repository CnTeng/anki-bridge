import { Plus, Trash2 } from "lucide-preact";
import { useState } from "preact/hooks";
import { type ApiTokenInfo, type CreatedApiToken, api } from "../api";
import {
  CopyButton,
  destructiveBtnClass,
  formatTime,
  inputClass,
  primaryBtnClass,
} from "./ui";

export function TokensTab({
  tokens,
  onReload,
  onError,
}: {
  tokens: ApiTokenInfo[];
  onReload: () => Promise<void>;
  onError: (message: string | null) => void;
}) {
  const [newTokenName, setNewTokenName] = useState("");
  const [creating, setCreating] = useState(false);
  const [justCreated, setJustCreated] = useState<CreatedApiToken | null>(null);

  const onCreateToken = async (e: Event) => {
    e.preventDefault();
    const name = newTokenName.trim();
    if (!name) return;
    setCreating(true);
    onError(null);
    try {
      const created = await api.createToken(name);
      setJustCreated(created);
      setNewTokenName("");
      await onReload();
    } catch (err) {
      onError(err instanceof Error ? err.message : "Failed to create API key");
    } finally {
      setCreating(false);
    }
  };

  const onRevokeToken = async (token: ApiTokenInfo) => {
    if (!window.confirm(`Revoke API key "${token.name}"?`)) return;
    onError(null);
    try {
      await api.revokeToken(token.id);
      if (justCreated?.id === token.id) setJustCreated(null);
      await onReload();
    } catch (err) {
      onError(err instanceof Error ? err.message : "Failed to revoke API key");
    }
  };

  return (
    <section class="space-y-5">
      <div class="space-y-1">
        <h1 class="text-foreground text-xl font-semibold">API Keys &amp; Connected Apps</h1>
        <p class="text-muted-foreground text-sm">
          Apps like OneDict automatically register a key here when you approve them. You can also
          create keys manually for scripts or other tools.
        </p>
      </div>

      <form onSubmit={(e) => void onCreateToken(e)} class="flex gap-2">
        <input
          type="text"
          value={newTokenName}
          onInput={(e) => setNewTokenName(e.currentTarget.value)}
          placeholder="New key name (e.g. CLI script)"
          maxLength={80}
          class={inputClass}
        />
        <button
          type="submit"
          disabled={creating || !newTokenName.trim()}
          class={primaryBtnClass}
        >
          <Plus class="size-4" />
          <span>Create</span>
        </button>
      </form>

      {justCreated && (
        <div class="border-success/35 bg-success/12 rounded-2xl border p-4">
          <div class="mb-2 flex items-center justify-between gap-2">
            <span class="text-success text-xs font-medium">
              API key "{justCreated.name}" created — copy it now, it will not be shown again:
            </span>
            <CopyButton value={justCreated.token} />
          </div>
          <code class="bg-background/80 text-foreground block break-all rounded-xl px-3 py-2 font-mono text-xs">
            {justCreated.token}
          </code>
        </div>
      )}

      {tokens.length === 0 ? (
        <p class="border-border/70 text-muted-foreground rounded-2xl border border-dashed px-4 py-8 text-center text-xs">
          No API keys yet. Connect OneDict or create one above.
        </p>
      ) : (
        <ul class="border-border/70 divide-border/70 divide-y overflow-hidden rounded-2xl border">
          {tokens.map((token) => (
            <li key={token.id} class="flex items-center justify-between gap-4 px-4 py-3">
              <div class="min-w-0">
                <div class="flex items-center gap-2">
                  <span class="text-foreground truncate text-sm font-medium">{token.name}</span>
                  <code class="bg-secondary text-muted-foreground rounded-md px-1.5 py-0.5 font-mono text-[11px]">
                    {token.token_prefix}…
                  </code>
                </div>
                <div class="text-muted-foreground mt-0.5 text-[11px]">
                  Created {formatTime(token.created_at)} · Last used{" "}
                  {formatTime(token.last_used_at)}
                </div>
              </div>
              <button
                type="button"
                onClick={() => void onRevokeToken(token)}
                class={destructiveBtnClass}
              >
                <Trash2 class="size-3.5" />
                <span>Revoke</span>
              </button>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
