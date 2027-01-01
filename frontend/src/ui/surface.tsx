/** The ui Surface (a card) and Badge: the app's one card and one state-chip look. */

import type { JSX } from "nsh";
import { Text, View } from "nsh";

export function Surface(props: { class?: string; children?: JSX.Element }) {
  return (
    <View class={`gap-3 rounded-lg border border-border bg-card p-4 ${props.class ?? ""}`}>
      {props.children}
    </View>
  );
}

export function SectionTitle(props: { title: string; trailing?: JSX.Element }) {
  return (
    <View class="flex-row items-center justify-between gap-2">
      <Text class="text-xs font-medium tracking-wide text-muted-foreground">{props.title}</Text>
      {props.trailing}
    </View>
  );
}

export type BadgeTone = "neutral" | "info" | "ok" | "warn" | "error";

const TONES: Record<BadgeTone, string> = {
  neutral: "bg-muted text-muted-foreground",
  info: "bg-primary/10 text-primary",
  ok: "bg-success/10 text-success",
  warn: "bg-warning/10 text-warning",
  error: "bg-destructive/10 text-destructive",
};

export function Badge(props: { tone?: BadgeTone; class?: string; children?: JSX.Element }) {
  return (
    <View class={`flex-row items-center rounded-full px-2 py-0.5 ${TONES[props.tone ?? "neutral"]} ${props.class ?? ""}`}>
      {props.children}
    </View>
  );
}

export function BadgeText(props: { children?: JSX.Element }) {
  return <Text class="text-[11px] font-medium leading-none">{props.children}</Text>;
}

export function Separator(props: { class?: string }) {
  return <View class={`h-px bg-border ${props.class ?? ""}`} />;
}
