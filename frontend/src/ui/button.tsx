/** The ui Button and IconButton: styled wrappers over `nsh/base`'s Button.
 * Variants and sizes only; features never style controls. */

import type { JSX } from "nsh";
import { Button as BaseButton } from "nsh/base";
import { Icon, type IconTone } from "./icon";
import type { LucideIconName } from "./icons";

export type ButtonVariant = "primary" | "secondary" | "ghost" | "danger" | "outline";
export type ButtonSize = "sm" | "md";

const SIZES: Record<ButtonSize, string> = {
  sm: "h-7 px-2.5 gap-1 rounded-(--radius) text-xs",
  md: "h-8 px-3 gap-1.5 rounded-(--radius) text-sm",
};

const VARIANTS: Record<ButtonVariant, string> = {
  primary: "bg-primary text-primary-foreground hover:bg-primary/90 active:bg-primary/80 disabled:opacity-50",
  secondary: "border border-border bg-card text-foreground hover:bg-muted active:bg-accent disabled:opacity-50",
  outline: "border border-border text-foreground hover:bg-muted active:bg-accent disabled:opacity-50",
  ghost: "text-muted-foreground hover:bg-muted hover:text-foreground active:bg-accent disabled:opacity-40",
  danger: "border border-destructive/30 text-destructive hover:bg-destructive/10 active:bg-destructive/20 disabled:opacity-40",
};

export function Button(props: {
  variant?: ButtonVariant;
  size?: ButtonSize;
  disabled?: boolean;
  busy?: boolean;
  selected?: boolean;
  accessibilityLabel?: string;
  class?: string;
  children?: JSX.Element;
  onPress?: () => void;
  onPressDown?: () => void;
  onPressUp?: () => void;
}) {
  const variant = () => props.variant ?? "secondary";
  const size = () => props.size ?? "md";
  return (
    <BaseButton
      disabled={props.disabled}
      busy={props.busy}
      selected={props.selected}
      onPress={props.onPress}
      onPressDown={props.onPressDown}
      onPressUp={props.onPressUp}
      accessibilityLabel={props.accessibilityLabel}
      class={`flex-row items-center justify-center font-medium transition-colors duration-150 motion-reduce:transition-none focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring ${SIZES[size()]} ${VARIANTS[variant()]} ${props.class ?? ""}`}
    >
      {props.children}
    </BaseButton>
  );
}

export function IconButton(props: {
  name: LucideIconName;
  accessibilityLabel: string;
  disabled?: boolean;
  tone?: IconTone;
  selected?: boolean;
  size?: ButtonSize;
  class?: string;
  onPress?: () => void;
}) {
  const size = () => props.size ?? "md";
  const box = () => (size() === "sm" ? "size-7" : "size-8");
  const icon = () => (size() === "sm" ? 14 : 16);
  return (
    <BaseButton
      disabled={props.disabled}
      selected={props.selected}
      onPress={props.onPress}
      accessibilityLabel={props.accessibilityLabel}
      class={`flex-row items-center justify-center rounded-(--radius) transition-colors duration-150 motion-reduce:transition-none focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-ring hover:bg-muted active:bg-accent disabled:opacity-40 ${box()} ${props.class ?? ""}`}
    >
      <Icon name={props.name} size={icon()} tone={props.tone ?? "muted-foreground"} />
    </BaseButton>
  );
}
