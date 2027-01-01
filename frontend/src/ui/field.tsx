/** The ui Field: a visible label over an Input, with help or an error under it. */

import type { InputRef } from "nsh";
import { Text, View } from "nsh";
import { Input as BaseInput } from "nsh/base";

export function Field(props: {
  label: string;
  value: string;
  onChange: (value: string) => void;
  error?: string | null;
  help?: string;
  multiline?: boolean;
  masked?: boolean;
  returnKeyType?: "next" | "done";
  onSubmit?: () => void;
  ref?: (input: InputRef) => void;
  class?: string;
}) {
  const message = () => props.error ?? props.help;
  return (
    <View class={`gap-1.5 ${props.class ?? ""}`}>
      <Text class="text-xs font-medium text-muted-foreground">{props.label}</Text>
      <BaseInput
        ref={props.ref}
        value={props.value}
        onChange={({ value }) => props.onChange(value)}
        onSubmit={() => props.onSubmit?.()}
        accessibilityLabel={props.label}
        multiline={props.multiline}
        masked={props.masked}
        returnKeyType={props.returnKeyType}
        class={`rounded-(--radius) border bg-background px-3 py-1.5 text-sm text-foreground transition-colors duration-150 focus-visible:outline-2 focus-visible:outline-offset-1 focus-visible:outline-ring ${props.multiline ? "min-h-20" : "h-9"} ${
          props.error ? "border-destructive" : "border-input"
        }`}
      />
      {message() ? (
        <Text class={`text-xs ${props.error ? "text-destructive" : "text-muted-foreground"}`}>{message()}</Text>
      ) : null}
    </View>
  );
}
