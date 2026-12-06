import { KeyRound, LogIn } from "lucide-preact";
import { ErrorBanner, primaryBtnClass } from "./ui";

export function LoginView({ nextPath, error }: { nextPath: string; error?: string | null }) {
  const loginHref = `/v1/auth/oidc?next=${encodeURIComponent(nextPath || "/")}`;

  return (
    <main class="flex min-h-screen items-center justify-center p-6">
      <div class="bg-background border-border w-full max-w-sm rounded-3xl border p-8 shadow-sm">
        <div class="mb-6 flex items-center gap-3">
          <div class="bg-primary-container text-primary-container-foreground flex size-10 items-center justify-center rounded-2xl">
            <KeyRound class="size-5" />
          </div>
          <div>
            <h1 class="text-foreground text-lg font-semibold">OneDict Server</h1>
            <p class="text-muted-foreground text-xs">Self-hosted Anki sync &amp; REST bridge</p>
          </div>
        </div>

        {error && <ErrorBanner compact message="Authentication failed. Please try again." />}

        <a href={loginHref} class={`${primaryBtnClass} w-full`}>
          <LogIn class="size-4" />
          <span>Sign in with SSO</span>
        </a>
      </div>
    </main>
  );
}
