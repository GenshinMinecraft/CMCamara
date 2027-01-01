/** The ui layer's Icon: Lucide SVGs tinted from theme tokens, one family everywhere. */

import { token, Image, type ImageProps } from "nsh";
import { ICONS, type LucideIconName } from "./icons";

export type { LucideIconName };

export type IconTone =
  | "foreground"
  | "muted-foreground"
  | "primary"
  | "primary-foreground"
  | "destructive"
  | "success"
  | "warning"
  | "background";

export function Icon(props: { name: LucideIconName; size?: number; tone?: IconTone; class?: string; accessibilityLabel?: string }) {
  const color = () => token<IconTone>(props.tone ?? "foreground") as unknown as string;
  const src = () => `data:image/svg+xml;utf8,${encodeURIComponent(ICONS[props.name].replaceAll("__COLOR__", color()))}`;
  const imageProps: ImageProps = {
    src: src(),
    class: props.class,
    accessibilityLabel: props.accessibilityLabel,
  };
  return <Image {...imageProps} style={{ width: props.size ?? 16, height: props.size ?? 16 }} />;
}
