import { Check, ChevronDown, CircleCheck, Copy, TriangleAlert, X } from "lucide-preact";
import type { ComponentChildren } from "preact";
import { useState } from "preact/hooks";

export const inputClass =
  "border-input bg-background text-foreground placeholder:text-muted-foreground hover:border-foreground/40 focus-visible:border-primary focus-visible:ring-primary/20 block h-10 w-full rounded-xl border px-3.5 py-1.5 text-sm transition-[border-color,box-shadow,background-color] outline-none focus-visible:ring-2 disabled:cursor-not-allowed disabled:opacity-45";

export const primaryBtnClass =
  "focus-visible:ring-ring bg-primary-container text-primary-container-foreground inline-flex h-10 shrink-0 cursor-pointer items-center justify-center gap-2 rounded-full border border-transparent px-4 text-sm font-medium transition-[filter,transform] outline-none hover:brightness-95 focus-visible:ring-2 active:scale-[0.97] disabled:cursor-not-allowed disabled:opacity-45 disabled:active:scale-100";

export const outlineBtnClass =
  "focus-visible:ring-ring border-border/80 bg-foreground/4 text-foreground hover:bg-foreground/10 inline-flex h-9 shrink-0 cursor-pointer items-center justify-center gap-1.5 rounded-full border px-3.5 text-xs font-medium transition-[background-color,border-color,transform] outline-none focus-visible:ring-2 active:scale-[0.97] disabled:cursor-not-allowed disabled:opacity-45 disabled:active:scale-100";

export const destructiveBtnClass =
  "focus-visible:ring-ring border-destructive/25 bg-destructive/8 text-destructive hover:bg-destructive/15 inline-flex h-8 shrink-0 cursor-pointer items-center justify-center gap-1.5 rounded-full border px-3 text-xs font-medium transition-[background-color,border-color,transform] outline-none focus-visible:ring-2 active:scale-[0.97] disabled:cursor-not-allowed disabled:opacity-45";

export function formatTime(unix: number | null): string {
  if (!unix) return "Never";
  return new Date(unix * 1000).toLocaleString();
}

export function CopyButton({ value, label }: { value: string; label?: string }) {
  const [copied, setCopied] = useState(false);

  const onCopy = async () => {
    await navigator.clipboard.writeText(value);
    setCopied(true);
    setTimeout(() => setCopied(false), 1800);
  };

  return (
    <button type="button" onClick={() => void onCopy()} class={outlineBtnClass}>
      {copied ? <Check class="text-success size-3.5" /> : <Copy class="size-3.5" />}
      <span>{copied ? "Copied" : (label ?? "Copy")}</span>
    </button>
  );
}

export function ErrorBanner({ message, compact }: { message: string; compact?: boolean }) {
  return (
    <div
      role="alert"
      class={`border-destructive/30 bg-destructive/10 text-destructive flex items-start gap-2 rounded-2xl border px-3.5 py-2.5 ${
        compact ? "mb-4 text-xs" : "mb-5 text-sm"
      }`}
    >
      <TriangleAlert class="mt-0.5 size-4 shrink-0" />
      <span>{message}</span>
    </div>
  );
}

export function Toast({
  message,
  level = "error",
  onDismiss,
}: {
  message: string | null;
  level?: "error" | "success";
  onDismiss: () => void;
}) {
  if (!message) return null;
  const isError = level === "error";
  return (
    <div
      role={isError ? "alert" : "status"}
      class={`bg-background/95 fixed bottom-5 left-1/2 z-50 flex max-w-[min(92vw,28rem)] -translate-x-1/2 items-center gap-2.5 rounded-2xl border px-4 py-2.5 text-sm shadow-lg backdrop-blur-md ${
        isError ? "border-destructive/35 text-destructive" : "border-success/35 text-success"
      }`}
    >
      {isError ? (
        <TriangleAlert class="size-4 shrink-0" />
      ) : (
        <CircleCheck class="size-4 shrink-0" />
      )}
      <span class="text-foreground min-w-0 leading-snug">{message}</span>
      <button
        type="button"
        onClick={onDismiss}
        aria-label="Dismiss"
        class="text-muted-foreground hover:text-foreground -mr-1 ml-0.5 flex size-6 shrink-0 cursor-pointer items-center justify-center rounded-full transition-colors"
      >
        <X class="size-3.5" />
      </button>
    </div>
  );
}

export function StyledSelect({
  value,
  onChange,
  children,
}: {
  value: string;
  onChange: (value: string) => void;
  children: ComponentChildren;
}) {
  return (
    <div class="relative">
      <select
        value={value}
        onChange={(e) => onChange(e.currentTarget.value)}
        class={`${inputClass} cursor-pointer appearance-none pr-9`}
      >
        {children}
      </select>
      <ChevronDown class="text-muted-foreground pointer-events-none absolute top-1/2 right-3 size-4 -translate-y-1/2" />
    </div>
  );
}
