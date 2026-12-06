import { Check, Eye, EyeOff, Save } from "lucide-preact";
import { useEffect, useState } from "preact/hooks";
import { type DeckOverview, type SyncedSettings, api } from "../api";
import { formatTime, inputClass, outlineBtnClass, primaryBtnClass } from "./ui";

const DEFAULT_SETTINGS = {
  baseUrl: "https://api.openai.com/v1",
  model: "",
  apiKey: "",
  responseLanguage: "Chinese",
  deck: "Default",
  connectUrl: "http://127.0.0.1:8765",
};

const RESPONSE_LANGUAGES = [
  { value: "Chinese", label: "中文" },
  { value: "English", label: "English" },
  { value: "Japanese", label: "日本語" },
  { value: "Korean", label: "한국어" },
  { value: "French", label: "Français" },
  { value: "German", label: "German" },
  { value: "Spanish", label: "Español" },
];

export function SettingsTab({
  overview,
  onError,
}: {
  overview: DeckOverview | null;
  onError: (message: string | null) => void;
}) {
  const [loading, setLoading] = useState(true);
  const [saving, setSaving] = useState(false);
  const [savedNotice, setSavedNotice] = useState(false);
  const [showApiKey, setShowApiKey] = useState(false);
  const [updatedAt, setUpdatedAt] = useState<number>(0);

  const [baseUrl, setBaseUrl] = useState(DEFAULT_SETTINGS.baseUrl);
  const [model, setModel] = useState(DEFAULT_SETTINGS.model);
  const [apiKey, setApiKey] = useState(DEFAULT_SETTINGS.apiKey);
  const [responseLanguage, setResponseLanguage] = useState(DEFAULT_SETTINGS.responseLanguage);
  const [deck, setDeck] = useState(DEFAULT_SETTINGS.deck);
  const [connectUrl, setConnectUrl] = useState(DEFAULT_SETTINGS.connectUrl);

  useEffect(() => {
    let active = true;
    api
      .getSettings()
      .then((res) => {
        if (!active) return;
        setUpdatedAt(res.updated_at);
        const s = res.settings;
        if (s) {
          setBaseUrl(s.ai?.baseUrl ?? DEFAULT_SETTINGS.baseUrl);
          setModel(s.ai?.model ?? DEFAULT_SETTINGS.model);
          setApiKey(s.ai?.apiKey ?? DEFAULT_SETTINGS.apiKey);
          setResponseLanguage(s.ai?.responseLanguage ?? DEFAULT_SETTINGS.responseLanguage);
          setDeck(s.anki?.deck ?? DEFAULT_SETTINGS.deck);
          setConnectUrl(s.anki?.connectUrl ?? DEFAULT_SETTINGS.connectUrl);
        }
      })
      .catch((err) => {
        if (active) onError(err instanceof Error ? err.message : "Failed to load settings");
      })
      .finally(() => {
        if (active) setLoading(false);
      });
    return () => {
      active = false;
    };
  }, []);

  const onSave = async (e: Event) => {
    e.preventDefault();
    setSaving(true);
    setSavedNotice(false);
    onError(null);
    const payload: SyncedSettings = {
      ai: {
        baseUrl: baseUrl.trim() || DEFAULT_SETTINGS.baseUrl,
        model: model.trim(),
        apiKey: apiKey.trim(),
        responseLanguage: responseLanguage.trim() || DEFAULT_SETTINGS.responseLanguage,
      },
      anki: {
        connectUrl: connectUrl.trim() || DEFAULT_SETTINGS.connectUrl,
        deck: deck.trim() || DEFAULT_SETTINGS.deck,
      },
    };
    try {
      const res = await api.putSettings(payload);
      setUpdatedAt(res.updated_at);
      setSavedNotice(true);
      setTimeout(() => setSavedNotice(false), 2500);
    } catch (err) {
      onError(err instanceof Error ? err.message : "Failed to save settings");
    } finally {
      setSaving(false);
    }
  };

  const deckNames = Array.from(
    new Set([deck, ...(overview?.decks.map((d) => d.name) ?? [])].filter(Boolean)),
  );

  return (
    <section class="space-y-5">
      <div class="flex items-start justify-between gap-4">
        <div class="space-y-1">
          <h1 class="text-foreground text-xl font-semibold">Synced Settings</h1>
          <p class="text-muted-foreground text-sm">
            Changes saved here automatically sync to all your connected OneDict clients.
          </p>
        </div>
        {updatedAt > 0 && (
          <span class="text-muted-foreground shrink-0 text-xs">
            Updated {formatTime(updatedAt)}
          </span>
        )}
      </div>

      {loading ? (
        <p class="text-muted-foreground text-sm">Loading settings...</p>
      ) : (
        <form onSubmit={(e) => void onSave(e)} class="space-y-5">
          <div class="border-border/70 divide-border/70 divide-y overflow-hidden rounded-2xl border">
            <div class="bg-surface-low px-4 py-2.5 text-xs font-medium text-muted-foreground">
              AI
            </div>
            <div class="grid gap-4 p-4 sm:grid-cols-2">
              <label class="space-y-1.5">
                <span class="text-muted-foreground block text-xs font-medium">API Base URL</span>
                <input
                  type="url"
                  value={baseUrl}
                  onInput={(e) => setBaseUrl(e.currentTarget.value)}
                  placeholder={DEFAULT_SETTINGS.baseUrl}
                  class={inputClass}
                />
              </label>

              <label class="space-y-1.5">
                <span class="text-muted-foreground block text-xs font-medium">Model</span>
                <input
                  type="text"
                  value={model}
                  onInput={(e) => setModel(e.currentTarget.value)}
                  placeholder="gpt-4o-mini"
                  class={inputClass}
                />
              </label>

              <label class="space-y-1.5">
                <span class="text-muted-foreground block text-xs font-medium">API Key</span>
                <div class="flex items-center gap-1.5">
                  {showApiKey ? (
                    <input
                      type="text"
                      value={apiKey}
                      onInput={(e) => setApiKey(e.currentTarget.value)}
                      placeholder="sk-..."
                      class={inputClass}
                    />
                  ) : (
                    <input
                      type="password"
                      value={apiKey}
                      onInput={(e) => setApiKey(e.currentTarget.value)}
                      placeholder="sk-..."
                      class={inputClass}
                    />
                  )}
                  <button
                    type="button"
                    onClick={() => setShowApiKey((v) => !v)}
                    class={`${outlineBtnClass} h-10 w-10 px-0`}
                    aria-label={showApiKey ? "Hide API key" : "Show API key"}
                  >
                    {showApiKey ? <EyeOff class="size-3.5" /> : <Eye class="size-3.5" />}
                  </button>
                </div>
              </label>

              <label class="space-y-1.5">
                <span class="text-muted-foreground block text-xs font-medium">
                  Response Language
                </span>
                <select
                  value={responseLanguage}
                  onChange={(e) => setResponseLanguage(e.currentTarget.value)}
                  class={inputClass}
                >
                  {responseLanguage &&
                    !RESPONSE_LANGUAGES.some((item) => item.value === responseLanguage) && (
                      <option value={responseLanguage}>{responseLanguage}</option>
                    )}
                  {RESPONSE_LANGUAGES.map((item) => (
                    <option key={item.value} value={item.value}>
                      {item.label}
                    </option>
                  ))}
                </select>
              </label>
            </div>
          </div>

          <div class="border-border/70 divide-border/70 divide-y overflow-hidden rounded-2xl border">
            <div class="bg-surface-low px-4 py-2.5 text-xs font-medium text-muted-foreground">
              Anki
            </div>
            <div class="p-4">
              <label class="space-y-1.5">
                <span class="text-muted-foreground block text-xs font-medium">Default Deck</span>
                <select
                  value={deck}
                  onChange={(e) => setDeck(e.currentTarget.value)}
                  class={inputClass}
                >
                  {deckNames.map((name) => (
                    <option key={name} value={name}>
                      {name}
                    </option>
                  ))}
                </select>
              </label>
            </div>
          </div>

          <div class="flex items-center gap-3">
            <button type="submit" disabled={saving} class={primaryBtnClass}>
              <Save class="size-4" />
              <span>{saving ? "Saving..." : "Save Settings"}</span>
            </button>
            {savedNotice && (
              <span class="text-success inline-flex items-center gap-1 text-xs font-medium">
                <Check class="size-3.5" />
                <span>Saved</span>
              </span>
            )}
          </div>
        </form>
      )}
    </section>
  );
}
