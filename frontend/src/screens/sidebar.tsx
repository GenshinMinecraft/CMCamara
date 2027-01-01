/** The sidebar workspace: brand, accounts, cameras, and the session footer. */

import { colorScheme, setColorScheme, Text, View } from "nsh";
import { Input as BaseInput } from "nsh/base";
import { accountDialog, cameraDialog } from "./dialogs";
import {
  accounts,
  appStatus,
  filteredCameras,
  loading,
  logout,
  refreshAccount,
  refreshAll,
  search,
  selectCamera,
  selectedKey,
  session,
} from "../store";
import type { AccountView, CameraView } from "../types";
import { IconButton } from "../ui/button";
import { Icon } from "../ui/icon";
import { Badge, BadgeText, SectionTitle } from "../ui/surface";

function StatusDot(props: { tone: "ok" | "warn" | "error" }) {
  const tone = () =>
    props.tone === "ok" ? "bg-success" : props.tone === "warn" ? "bg-warning" : "bg-destructive";
  return <View class={`size-2 rounded-full ${tone()}`} />;
}

function AccountRow(props: { account: () => AccountView }) {
  const account = props.account;
  const tone = () => {
    if (!account().enabled || account().lastError) return "warn" as const;
    if (account().loadedOnce) return "ok" as const;
    return "warn" as const;
  };
  return (
    <View
      role="button"
      onPress={() => accountDialog.open(account().id)}
      class="flex-row items-center gap-2 rounded-(--radius) px-2 py-2 transition-colors duration-150 hover:bg-muted active:bg-accent"
    >
      <StatusDot tone={tone()} />
      <View class="min-w-0 flex-1 gap-0.5">
        <Text class="text-sm font-medium text-foreground">{account().label}</Text>
        <Text class="text-xs text-muted-foreground">
          {account().phoneMasked} · {account().onlineCount}/{account().deviceCount} 在线
        </Text>
      </View>
      {account().lastError ? <Icon name="circle-alert" size={14} tone="warning" /> : null}
      <IconButton
        name="refresh-cw"
        size="sm"
        accessibilityLabel={`刷新账号 ${account().label}`}
        disabled={account().refreshing}
        onPress={() => void refreshAccount(account().id)}
      />
    </View>
  );
}

function CameraRow(props: { camera: () => CameraView }) {
  const camera = props.camera;
  const key = () => `${camera().accountId}/${camera().macId}`;
  const selected = () => selectedKey() === key();
  return (
    <View
      role="button"
      accessibilityState={{ selected: selected() }}
      onPress={() => selectCamera(key())}
      class={`flex-col gap-1.5 rounded-(--radius) px-2.5 py-2 transition-colors duration-150 hover:bg-muted active:bg-accent ${
        selected() ? "bg-accent" : ""
      } ${camera().enabled && camera().accountEnabled ? "" : "opacity-50"}`}
    >
      <View class="flex-row items-center gap-2">
        <Icon name="video" size={14} tone={selected() ? "foreground" : "muted-foreground"} />
        <Text class={`min-w-0 flex-1 truncate text-sm font-medium ${selected() ? "text-foreground" : "text-muted-foreground"}`}>
          {camera().name}
        </Text>
        {camera().ptzSupport ? (
          <Badge tone="info">
            <BadgeText>云台</BadgeText>
          </Badge>
        ) : null}
      </View>
      <View class="flex-row items-center gap-1.5">
        <Badge tone={camera().online ? "ok" : "error"}>
          <BadgeText>{camera().online ? "在线" : "离线"}</BadgeText>
        </Badge>
        <Badge tone={camera().supported ? "neutral" : "warn"}>
          <BadgeText>{camera().supported ? "V2" : "不支持"}</BadgeText>
        </Badge>
        <Text class="min-w-0 flex-1 truncate text-[11px] text-muted-foreground">{camera().macId}</Text>
      </View>
    </View>
  );
}

export function Sidebar() {
  return (
    <View class="w-60 flex-col border-r border-border bg-sidebar">
      <View class="flex-row items-center gap-2.5 border-b border-border px-4 py-3">
        <View class="size-8 items-center justify-center rounded-(--radius) bg-primary">
          <Icon name="video" size={16} tone="primary-foreground" />
        </View>
        <View class="min-w-0 flex-1 gap-0">
          <Text class="text-sm font-semibold text-foreground">CMCamara</Text>
          <Text class="text-[11px] text-muted-foreground">
            {appStatus() ? `v${appStatus()!.version} · ${appStatus()!.bind}` : "本机摄像头控制台"}
          </Text>
        </View>
        <IconButton
          name={colorScheme() === "dark" ? "sun" : "moon"}
          accessibilityLabel={colorScheme() === "dark" ? "切换到浅色主题" : "切换到深色主题"}
          onPress={() => setColorScheme(colorScheme() === "dark" ? "light" : "dark")}
        />
      </View>

      <View class="flex-1 p-2">
        <View class="flex-col gap-1">
          <SectionTitle
            title="账号"
            trailing={
              <IconButton name="plus" size="sm" accessibilityLabel="添加账号" onPress={() => accountDialog.open(null)} />
            }
          />
          <Each of={accounts()} key={(account) => account.id}>
            {(account) => <AccountRow account={account} />}
          </Each>
          {accounts().length === 0 ? (
            <Text class="px-2 py-3 text-xs text-muted-foreground">还没有账号，点右上角添加。</Text>
          ) : null}
        </View>

        <View class="mt-4 flex-col gap-1">
          <SectionTitle title={camerasTitle()} />
          <View class="mb-1 flex-row items-center gap-1.5 rounded-(--radius) border border-input bg-background px-2 py-1">
            <Icon name="search" size={13} tone="muted-foreground" />
            <BaseInput
              value={search()}
              onChange={({ value }) => search.set(value)}
              placeholder="搜索名称 / 型号 / MAC"
              accessibilityLabel="搜索摄像头"
              class="h-6 flex-1 text-xs text-foreground"
            />
          </View>
          <Each of={filteredCameras()} key={(camera) => `${camera.accountId}/${camera.macId}`}>
            {(camera) => <CameraRow camera={camera} />}
          </Each>
          {filteredCameras().length === 0 ? (
            <Text class="px-2 py-3 text-xs text-muted-foreground">
              {loading() ? "正在加载…" : "没有匹配的摄像头"}
            </Text>
          ) : null}
        </View>
      </View>

      <View class="flex-row items-center gap-2 border-t border-border px-3 py-2.5">
        <View class="flex-1 flex-row items-center gap-1.5">
          <StatusDot tone={session().state === "in" ? "ok" : "warn"} />
          <Text class="text-xs text-muted-foreground">{session().state === "in" ? "已登录" : "未登录"}</Text>
        </View>
        <IconButton name="refresh-cw" accessibilityLabel="刷新全部账号" disabled={loading()} onPress={() => void refreshAll()} />
        <IconButton name="log-out" accessibilityLabel="退出登录" onPress={() => void logout()} />
      </View>
    </View>
  );
}

function camerasTitle(): string {
  const list = filteredCameras();
  const total = list.length;
  if (total === 0) return "摄像头";
  const online = list.filter((camera) => camera.online).length;
  return `摄像头 ${total} · 在线 ${online}`;
}
