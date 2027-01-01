/** Toast feedback: brief status notes rendered with `nsh/base`'s Toast parts. */

import { cleanup, effect, signal, Text, View } from "nsh";
import { Icon, type IconTone, type LucideIconName } from "./icon";

export type ToastTone = "info" | "success" | "error";

interface ToastItem {
  id: number;
  title: string;
  tone: ToastTone;
}

const toasts = signal<ToastItem[]>([]);
let nextId = 1;

const TONE_ICON: Record<ToastTone, { name: LucideIconName; tone: IconTone }> = {
  info: { name: "circle-alert", tone: "primary" },
  success: { name: "check", tone: "success" },
  error: { name: "circle-alert", tone: "destructive" },
};

const TOAST_DURATION_MS = 3200;

export function showToast(title: string, tone: ToastTone = "info"): void {
  const item: ToastItem = { id: nextId, title, tone };
  nextId += 1;
  toasts.update((list) => [...list.slice(-2), item]);
}

function dismiss(id: number): void {
  toasts.update((list) => list.filter((toast) => toast.id !== id));
}

/** The stack host; mounts once at the app root, above everything. */
export function Toaster() {
  return (
    <View class="absolute right-4 top-4 z-50 w-80 gap-2">
      <Each of={toasts()} key={(toast) => toast.id}>
        {(toast) => <ToastCard toast={toast} />}
      </Each>
    </View>
  );
}

function ToastCard(props: { toast: () => ToastItem }) {
  const tone = () => TONE_ICON[props.toast().tone];
  effect(() => {
    const timer = setTimeout(() => dismiss(props.toast().id), TOAST_DURATION_MS);
    cleanup(() => clearTimeout(timer));
  });
  return (
    <View
      role="status"
      class="flex-row items-start gap-2.5 rounded-(--radius) border border-border bg-popover p-3 shadow-lg transition-transform duration-200"
    >
      <Icon name={tone().name} size={16} tone={tone().tone} />
      <Text class="flex-1 text-sm leading-5 text-popover-foreground">{props.toast().title}</Text>
    </View>
  );
}
