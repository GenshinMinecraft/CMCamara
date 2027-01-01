/** The ui Dialog: a titled form dialog with a footer, over `nsh/base`'s Dialog. */

import type { JSX } from "nsh";
import { platform, Text, View } from "nsh";
import { Dialog as BaseDialog } from "nsh/base";

export function Dialog(props: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  description?: string;
  children: JSX.Element;
  footer: JSX.Element;
}) {
  return (
    <BaseDialog
      open={props.open}
      onOpenChange={(event) => props.onOpenChange(event.open)}
      accessibilityLabel={props.title}
      accessibilityDescription={props.description}
      animation="fade"
      backdropClass={platform.desktop ? "bg-transparent" : "bg-black/40"}
      class="m-auto w-[460px] max-w-full gap-4 rounded-lg border border-border bg-popover p-5 shadow-lg"
    >
      <View class="gap-1">
        <Text role="header" class="text-base font-semibold text-popover-foreground">
          {props.title}
        </Text>
        {props.description ? <Text class="text-sm text-muted-foreground">{props.description}</Text> : null}
      </View>
      {props.children}
      <View class="flex-row justify-end gap-2">{props.footer}</View>
    </BaseDialog>
  );
}
