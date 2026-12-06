import { Check, CircleCheck, Link2 } from "lucide-preact";
import { useEffect, useState } from "preact/hooks";
import { type ConnectInfo, type UserProfile, api } from "../api";
import { ErrorBanner, outlineBtnClass, primaryBtnClass } from "./ui";

export function ConnectView({ connectId, user }: { connectId: string; user: UserProfile }) {
  const [info, setInfo] = useState<ConnectInfo | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [approving, setApproving] = useState(false);
  const [approved, setApproved] = useState(false);

  useEffect(() => {
    api
      .getConnectInfo(connectId)
      .then(setInfo)
      .catch((err) => setError(err instanceof Error ? err.message : "Invalid connect request"));
  }, [connectId]);

  const onApprove = async () => {
    setApproving(true);
    setError(null);
    try {
      await api.approveConnect(connectId);
      setApproved(true);
    } catch (err) {
      setError(err instanceof Error ? err.message : "Approval failed");
    } finally {
      setApproving(false);
    }
  };

  return (
    <main class="flex min-h-screen items-center justify-center p-6">
      <div class="bg-background border-border w-full max-w-md rounded-3xl border p-8 shadow-sm">
        <div class="mb-5 flex items-center gap-3">
          <div class="bg-primary-container text-primary-container-foreground flex size-10 items-center justify-center rounded-2xl">
            <Link2 class="size-5" />
          </div>
          <div>
            <h1 class="text-foreground text-lg font-semibold">Connect Application</h1>
            <p class="text-muted-foreground text-xs">
              Signed in as <span class="text-foreground font-medium">{user.email}</span>
            </p>
          </div>
        </div>

        {error && <ErrorBanner message={error} />}

        {approved ? (
          <div class="space-y-4">
            <div class="border-success/35 bg-success/12 text-success flex items-start gap-3 rounded-2xl border p-4 text-sm">
              <CircleCheck class="mt-0.5 size-5 shrink-0" />
              <div>
                <p class="font-medium">Connected successfully</p>
                <p class="mt-1 text-xs opacity-90">
                  {info?.client_name ?? "The application"} now has its own API key. You can close
                  this tab and return to the app.
                </p>
              </div>
            </div>
            <a href="/" class={`${outlineBtnClass} h-10 w-full text-sm`}>
              Open Dashboard
            </a>
          </div>
        ) : info ? (
          <div class="space-y-5">
            <div class="bg-surface-low border-border/70 rounded-2xl border p-4 text-sm">
              <p class="text-muted-foreground text-xs">Application requesting access</p>
              <p class="text-foreground mt-1 text-base font-semibold">{info.client_name}</p>
              <p class="text-muted-foreground mt-2 text-xs leading-relaxed">
                This will create a dedicated API key that can read and add cards to your Anki
                collection. You can revoke it anytime from your dashboard.
              </p>
            </div>
            <button
              type="button"
              disabled={approving}
              onClick={() => void onApprove()}
              class={`${primaryBtnClass} w-full`}
            >
              <Check class="size-4" />
              <span>{approving ? "Approving..." : "Approve & Connect"}</span>
            </button>
          </div>
        ) : (
          !error && <p class="text-muted-foreground text-sm">Loading request...</p>
        )}
      </div>
    </main>
  );
}
