import { Eye, EyeOff, RefreshCw } from "lucide-preact";
import { useState } from "preact/hooks";
import { type UserProfile, api } from "../api";
import { CopyButton, outlineBtnClass } from "./ui";

export function SyncTab({
  user,
  onUserChange,
  onError,
}: {
  user: UserProfile;
  onUserChange: (next: UserProfile) => void;
  onError: (message: string | null) => void;
}) {
  const [showSyncKey, setShowSyncKey] = useState(false);
  const [rotating, setRotating] = useState(false);
  const syncUrl = window.location.origin;

  const onRotateSyncKey = async () => {
    if (
      !window.confirm(
        "Rotate your Anki sync key? Existing Anki Desktop / AnkiDroid / AnkiMobile clients will need the new key.",
      )
    ) {
      return;
    }
    setRotating(true);
    onError(null);
    try {
      const res = await api.rotateSyncKey();
      onUserChange({ ...user, sync_key: res.sync_key });
      setShowSyncKey(true);
    } catch (err) {
      onError(err instanceof Error ? err.message : "Failed to rotate sync key");
    } finally {
      setRotating(false);
    }
  };

  return (
    <section class="space-y-5">
      <div class="flex items-start justify-between gap-4">
        <div class="space-y-1">
          <h1 class="text-foreground text-xl font-semibold">Anki Native Sync</h1>
          <p class="text-muted-foreground text-sm">
            Sign in on Anki Desktop, AnkiDroid, or AnkiMobile using your sync server URL, email, and
            sync key.
          </p>
        </div>
        <button
          type="button"
          disabled={rotating}
          onClick={() => void onRotateSyncKey()}
          class={outlineBtnClass}
        >
          <RefreshCw class={`size-3.5 ${rotating ? "animate-spin" : ""}`} />
          <span>Rotate key</span>
        </button>
      </div>

      <div class="border-border/70 divide-border/70 divide-y overflow-hidden rounded-2xl border">
        <div class="flex items-center justify-between gap-3 p-4">
          <div class="min-w-0">
            <div class="text-muted-foreground text-xs font-medium">Self-hosted Sync Server URL</div>
            <div class="text-foreground mt-0.5 truncate font-mono text-sm">{syncUrl}</div>
          </div>
          <CopyButton value={syncUrl} />
        </div>

        <div class="flex items-center justify-between gap-3 p-4">
          <div class="min-w-0">
            <div class="text-muted-foreground text-xs font-medium">Email (AnkiWeb ID)</div>
            <div class="text-foreground mt-0.5 truncate font-mono text-sm">{user.email}</div>
          </div>
          <CopyButton value={user.email} />
        </div>

        <div class="flex items-center justify-between gap-3 p-4">
          <div class="min-w-0">
            <div class="text-muted-foreground text-xs font-medium">Sync Key (Password)</div>
            <div class="text-foreground mt-0.5 truncate font-mono text-sm">
              {showSyncKey ? user.sync_key : "•".repeat(32)}
            </div>
          </div>
          <div class="flex shrink-0 items-center gap-1.5">
            <button
              type="button"
              onClick={() => setShowSyncKey((v) => !v)}
              class={`${outlineBtnClass} size-9 px-0!`}
              aria-label={showSyncKey ? "Hide sync key" : "Show sync key"}
            >
              {showSyncKey ? <EyeOff class="size-4 shrink-0" /> : <Eye class="size-4 shrink-0" />}
            </button>
            <CopyButton value={user.sync_key} />
          </div>
        </div>
      </div>
    </section>
  );
}
