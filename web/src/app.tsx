import {
  BarChart3,
  History,
  KeyRound,
  Layers,
  LogOut,
  SlidersHorizontal,
  Smartphone,
} from "lucide-preact";
import { useEffect, useState } from "preact/hooks";
import {
  type ApiTokenInfo,
  type DeckOverview,
  HttpError,
  type UserProfile,
  api,
} from "./api";
import { ErrorBanner, outlineBtnClass, Toast } from "./views/ui";
import { ConnectView } from "./views/connect";
import { DecksTab } from "./views/decks";
import { HistoryTab } from "./views/history";
import { InsightsTab } from "./views/insights";
import { LoginView } from "./views/login";
import { SettingsTab } from "./views/settings";
import { SyncTab } from "./views/sync";
import { TokensTab } from "./views/tokens";

type TabId = "insights" | "decks" | "history" | "settings" | "sync" | "keys";

function DashboardView({
  user,
  onUserChange,
  onLogout,
}: {
  user: UserProfile;
  onUserChange: (next: UserProfile) => void;
  onLogout: () => void;
}) {
  const [activeTab, setActiveTab] = useState<TabId>("insights");
  const [overview, setOverview] = useState<DeckOverview | null>(null);
  const [loadingDecks, setLoadingDecks] = useState(true);
  const [tokens, setTokens] = useState<ApiTokenInfo[]>([]);
  const [error, setError] = useState<string | null>(null);

  const loadDecks = async () => {
    setLoadingDecks(true);
    try {
      setOverview(await api.decks());
    } catch (err) {
      setError(err instanceof Error ? err.message : "Failed to load decks");
    } finally {
      setLoadingDecks(false);
    }
  };

  const loadTokens = async () => {
    try {
      const res = await api.listTokens();
      setTokens(res.tokens);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Failed to load API keys");
    }
  };

  useEffect(() => {
    void Promise.all([loadDecks(), loadTokens()]);
    const onVisible = () => {
      if (document.visibilityState === "visible") {
        void Promise.all([loadDecks(), loadTokens()]);
      }
    };
    document.addEventListener("visibilitychange", onVisible);
    return () => document.removeEventListener("visibilitychange", onVisible);
  }, []);

  const navItems: { id: TabId; label: string; icon: typeof Layers; badge?: number }[] = [
    { id: "insights", label: "Insights", icon: BarChart3 },
    { id: "decks", label: "Decks", icon: Layers, badge: overview?.decks.length },
    { id: "history", label: "History", icon: History },
    { id: "settings", label: "Settings", icon: SlidersHorizontal },
    { id: "sync", label: "Anki Sync", icon: Smartphone },
    { id: "keys", label: "API Keys", icon: KeyRound, badge: tokens.length },
  ];

  return (
    <div class="mx-auto flex min-h-screen max-w-5xl flex-col px-4 py-6 sm:px-6 sm:py-10">
      <div class="bg-background border-border text-foreground flex w-full flex-1 flex-col overflow-hidden rounded-3xl border shadow-sm md:flex-row">
        <aside class="bg-surface-low border-border/70 flex shrink-0 flex-col border-b md:w-56 md:border-r md:border-b-0">
          <div class="flex items-center justify-between gap-3 px-4 pt-4 pb-3 md:px-5 md:pt-5">
            <div class="flex min-w-0 items-center gap-2.5">
              <div class="bg-primary-container text-primary-container-foreground flex size-9 shrink-0 items-center justify-center rounded-2xl">
                <KeyRound class="size-4" />
              </div>
              <div class="min-w-0">
                <div class="truncate text-sm font-semibold">OneDict Server</div>
                <div class="text-muted-foreground truncate text-[11px]">{user.email}</div>
              </div>
            </div>
            <button
              type="button"
              onClick={onLogout}
              class={`${outlineBtnClass} md:hidden`}
              aria-label="Sign out"
            >
              <LogOut class="size-3.5" />
              <span>Sign out</span>
            </button>
          </div>

          <nav
            aria-label="Main navigation"
            class="flex flex-1 gap-1 overflow-x-auto px-3 pb-3 md:flex-col md:overflow-visible md:py-2"
          >
            {navItems.map((item) => {
              const Icon = item.icon;
              const active = activeTab === item.id;
              return (
                <button
                  key={item.id}
                  type="button"
                  aria-current={active ? "page" : undefined}
                  onClick={() => {
                    setError(null);
                    setActiveTab(item.id);
                  }}
                  class={`focus-visible:ring-ring inline-flex shrink-0 cursor-pointer items-center justify-between gap-2.5 rounded-full px-3.5 py-2 text-sm font-medium transition-[background-color,color] outline-none focus-visible:ring-2 md:w-full ${
                    active
                      ? "bg-primary-container text-primary-container-foreground"
                      : "text-muted-foreground hover:bg-surface-high hover:text-foreground"
                  }`}
                >
                  <span class="flex items-center gap-2.5">
                    <Icon class="size-4 shrink-0" />
                    <span class="truncate">{item.label}</span>
                  </span>
                  {item.badge !== undefined && (
                    <span
                      class={`rounded-full px-2 py-0.5 text-[11px] ${
                        active
                          ? "bg-primary-container-foreground/12 text-primary-container-foreground"
                          : "bg-surface-high text-muted-foreground"
                      }`}
                    >
                      {item.badge}
                    </span>
                  )}
                </button>
              );
            })}
          </nav>

          <div class="border-border/70 hidden border-t p-3 md:block">
            <button type="button" onClick={onLogout} class={`${outlineBtnClass} w-full`}>
              <LogOut class="size-3.5" />
              <span>Sign out</span>
            </button>
          </div>
        </aside>

        <main key={activeTab} class="animate-sidebar-enter min-w-0 flex-1 px-5 py-6 sm:px-7">
          {activeTab === "insights" && <InsightsTab onError={setError} />}

          {activeTab === "decks" && (
            <DecksTab
              overview={overview}
              loading={loadingDecks}
              onReload={loadDecks}
              onError={setError}
            />
          )}

          {activeTab === "history" && <HistoryTab onError={setError} />}

          {activeTab === "settings" && <SettingsTab overview={overview} onError={setError} />}

          {activeTab === "sync" && (
            <SyncTab user={user} onUserChange={onUserChange} onError={setError} />
          )}

          {activeTab === "keys" && (
            <TokensTab tokens={tokens} onReload={loadTokens} onError={setError} />
          )}
        </main>
      </div>
      <Toast message={error} level="error" onDismiss={() => setError(null)} />
    </div>
  );
}

export function App() {
  const [loading, setLoading] = useState(true);
  const [user, setUser] = useState<UserProfile | null>(null);

  const path = window.location.pathname;
  const params = new URLSearchParams(window.location.search);
  const connectId = path === "/connect" ? params.get("id") : null;
  const loginError = params.get("error");

  useEffect(() => {
    let active = true;
    (async () => {
      try {
        const profile = await api.me();
        if (!active) return;
        setUser(profile);
      } catch (err) {
        if (!(err instanceof HttpError && err.status === 401)) {
          console.error(err);
        }
      } finally {
        if (active) setLoading(false);
      }
    })();
    return () => {
      active = false;
    };
  }, []);

  const handleLogout = async () => {
    await api.logout();
    setUser(null);
    window.history.replaceState(null, "", "/login");
  };

  if (loading) {
    return (
      <main class="text-muted-foreground flex min-h-screen items-center justify-center text-sm">
        Loading...
      </main>
    );
  }

  if (!user) {
    const nextPath = connectId ? `/connect?id=${encodeURIComponent(connectId)}` : "/";
    return <LoginView nextPath={nextPath} error={loginError} />;
  }

  if (connectId) {
    return <ConnectView connectId={connectId} user={user} />;
  }

  return <DashboardView user={user} onUserChange={setUser} onLogout={() => void handleLogout()} />;
}
