/** The login screen: one centered card, the app's mark and a password field. */

import { signal, Text, View } from "nsh";
import { login, loginError, session } from "../store";
import { Button } from "../ui/button";
import { Field } from "../ui/field";
import { Icon } from "../ui/icon";

export function LoginScreen() {
  const value = signal("");
  const submitting = () => session().state === "checking";
  const submit = () => {
    const entered = value().trim();
    if (!entered) {
      loginError.set("请输入服务密码");
      return;
    }
    void login(entered);
  };
  return (
    <View class="flex-1 items-center justify-center bg-background p-6">
      <View class="w-full max-w-sm gap-5 rounded-lg border border-border bg-card p-6 shadow-sm">
        <View class="flex-row items-center gap-3">
          <View class="size-10 items-center justify-center rounded-(--radius) bg-primary">
            <Icon name="video" size={20} tone="primary-foreground" />
          </View>
          <View class="gap-0.5">
            <Text class="text-lg font-semibold text-foreground">CMCamara</Text>
            <Text class="text-xs text-muted-foreground">本机摄像头控制台</Text>
          </View>
        </View>
        <Text class="text-sm leading-5 text-muted-foreground">
          使用配置文件中的服务密码登录。账号令牌只保存在本机 Rust 服务中，所有上游请求均由本地服务代理。
        </Text>
        <View class="gap-3">
          <Field
            label="服务密码"
            value={value()}
            onChange={value.set}
            masked
            error={loginError() || null}
            returnKeyType="done"
            onSubmit={submit}
          />
          <Button variant="primary" disabled={submitting()} busy={submitting()} onPress={submit} class="w-full">
            <Text class="text-primary-foreground">登录控制台</Text>
          </Button>
        </View>
      </View>
    </View>
  );
}
