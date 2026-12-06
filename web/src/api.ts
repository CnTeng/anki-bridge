export interface UserProfile {
  email: string;
  display_name: string;
  sync_key: string;
  created_at: number;
}

export interface DeckSummary {
  id: number;
  name: string;
  card_count: number;
}

export interface DeckOverview {
  total_notes: number;
  total_cards: number;
  decks: DeckSummary[];
}

export interface ApiTokenInfo {
  id: string;
  name: string;
  token_prefix: string;
  created_at: number;
  last_used_at: number | null;
}

export interface CreatedApiToken {
  id: string;
  name: string;
  token: string;
  token_prefix: string;
  created_at: number;
}

export interface ConnectInfo {
  id: string;
  client_name: string;
  status: string;
  expires_at: number;
}

export interface SyncedSettings {
  ai?: {
    baseUrl?: string;
    model?: string;
    apiKey?: string;
    responseLanguage?: string;
  };
  anki?: {
    connectUrl?: string;
    deck?: string;
  };
}

export interface UserSettingsResponse {
  settings: SyncedSettings | null;
  updated_at: number;
}

export interface ReviewHeatmapDay {
  date: string;
  count: number;
}

export interface LeechSummary {
  note_id: number;
  word: string;
  lapses: number;
  reps: number;
  interval_days: number;
}

export interface InsightsData {
  year: number;
  available_years: number[];
  maturity: {
    new: number;
    learning: number;
    young: number;
    mature: number;
    suspended: number;
  };
  reviews_30d: number;
  accuracy_30d: number;
  total_reviews_year: number;
  streak_days: number;
  heatmap: ReviewHeatmapDay[];
  leeches: LeechSummary[];
}

export interface LookupHistoryItem {
  word: string;
  count: number;
  last_context: string;
  last_seen_at: number;
  in_anki: boolean;
}

export class HttpError extends Error {
  constructor(
    public readonly status: number,
    public readonly code: string,
    message: string,
  ) {
    super(message);
  }
}

async function request<T>(path: string, init?: RequestInit): Promise<T> {
  const res = await fetch(path, {
    credentials: "same-origin",
    headers: {
      ...(init?.body ? { "Content-Type": "application/json" } : {}),
      ...init?.headers,
    },
    ...init,
  });

  if (res.status === 204) {
    return undefined as T;
  }

  const data = await res.json().catch(() => null);
  if (!res.ok) {
    const code = data?.error?.code ?? "request_failed";
    const message = data?.error?.message ?? res.statusText ?? "Request failed";
    throw new HttpError(res.status, code, message);
  }
  return data as T;
}

export const api = {
  logout: () => request<void>("/v1/auth/logout", { method: "POST" }),
  me: () => request<UserProfile>("/v1/me"),
  decks: () => request<DeckOverview>("/v1/me/decks"),
  createDeck: (name: string) =>
    request<{ id: number }>("/v1/me/decks", {
      method: "POST",
      body: JSON.stringify({ name }),
    }),
  deleteDeck: (id: number) =>
    request<void>(`/v1/me/decks/${id}`, {
      method: "DELETE",
    }),
  rotateSyncKey: () => request<{ sync_key: string }>("/v1/me/sync-key/rotate", { method: "POST" }),
  listTokens: () => request<{ tokens: ApiTokenInfo[] }>("/v1/me/tokens"),
  createToken: (name: string) =>
    request<CreatedApiToken>("/v1/me/tokens", {
      method: "POST",
      body: JSON.stringify({ name }),
    }),
  revokeToken: (id: string) =>
    request<void>(`/v1/me/tokens/${encodeURIComponent(id)}`, { method: "DELETE" }),
  getConnectInfo: (id: string) =>
    request<ConnectInfo>(`/v1/auth/connect/${encodeURIComponent(id)}`),
  approveConnect: (id: string) =>
    request<{ status: string }>(`/v1/auth/connect/${encodeURIComponent(id)}/approve`, {
      method: "POST",
    }),
  getSettings: () => request<UserSettingsResponse>("/v1/me/settings"),
  putSettings: (settings: SyncedSettings) =>
    request<UserSettingsResponse>("/v1/me/settings", {
      method: "PUT",
      body: JSON.stringify({ settings }),
    }),
  insights: (year?: number) =>
    request<InsightsData>(year ? `/v1/me/insights?year=${year}` : "/v1/me/insights"),
  lookups: () => request<{ lookups: LookupHistoryItem[] }>("/v1/me/lookups"),
  deleteLookup: (word: string) =>
    request<void>(`/v1/me/lookups/${encodeURIComponent(word)}`, { method: "DELETE" }),
};
