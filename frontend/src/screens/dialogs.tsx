/** The account and camera dialogs, and the controllers the sidebar uses. */

import { effect, signal, Text, View } from "nsh";
import { Switch as BaseSwitch } from "nsh/base";
import { parseAccountImport, type AccountImportDraft } from "../account-import";
import {
  accountDialogState,
  accounts,
  cameraDialogState,
  closeDialogAccount,
  closeDialogCamera,
  copyFetchScript,
  deleteAccount,
  saveAccount,
  saveCamera,
  selectedCamera,
} from "../store";
import type { AccountView } from "../types";
import { Button, IconButton } from "../ui/button";
import { Dialog } from "../ui/dialog";
import { Field } from "../ui/field";
import { Icon } from "../ui/icon";

export const accountDialog = {
  open: (id: string | null) => accountDialogState.set({ open: true, id }),
  close: closeDialogAccount,
};

export const cameraDialog = {
  open: (key: string) => cameraDialogState.set({ open: true, camera: key }),
  close: closeDialogCamera,
};

function CheckRow(props: { label: string; checked: boolean; onChange: (checked: boolean) => void }) {
  return (
    <BaseSwitch
      checked={props.checked}
      onChange={({ checked }) => props.onChange(checked)}
      class="flex-row items-center gap-2.5"
      trackClass="w-9 rounded-full bg-muted p-0.5 transition-colors duration-150 checked:bg-primary"
      thumbClass="size-4 rounded-full bg-background shadow-sm transition-transform duration-150 checked:translate-x-4"
    >
      <Text class="text-sm text-foreground">{props.label}</Text>
    </BaseSwitch>
  );
}

// --- Account dialog -----------------------------------------------------------------

function AccountDialog() {
  const id = signal<string | null>(null);
  const label = signal("");
  const phone = signal("");
  const deviceId = signal("");
  const token = signal("");
  const cookie = signal("");
  const enabled = signal(true);
  const importText = signal("");
  const importStatus = signal("");

  effect(() => {
    const state = accountDialogState();
    if (!state.open) return;
    const existing: AccountView | undefined = state.id
      ? accounts().find((account) => account.id === state.id)
      : undefined;
    id.set(state.id);
    label.set(existing?.label ?? "");
    phone.set("");
    deviceId.set("");
    token.set("");
    cookie.set("");
    enabled.set(existing?.enabled ?? true);
    importText.set("");
    importStatus.set("");
  });

  const editing = () => id() !== null;
  const currentAccount = () => {
    const currentId = id();
    return currentId ? accounts().find((account) => account.id === currentId) : undefined;
  };
  const formError = () => (importStatus().startsWith("已回填") ? null : importStatus() || null);

  const save = () => {
    if (!label().trim()) {
      importStatus.set("显示名称不能为空。");
      return;
    }
    if (!editing() && (!phone().trim() || !deviceId().trim() || !token().trim())) {
      importStatus.set("新建账号需要 phone、deviceId 和 token。");
      return;
    }
    void saveAccount(id(), {
      label: label().trim(),
      phone: phone().trim(),
      deviceId: deviceId().trim(),
      token: token().trim(),
      cookie: cookie().trim(),
      enabled: enabled(),
    }).then((ok) => {
      if (ok) closeDialogAccount();
    });
  };

  const applyImport = () => {
    const result = parseAccountImport(importText());
    if (result.ok) {
      const draft: AccountImportDraft = result.draft;
      if (draft.label && !label().trim()) label.set(draft.label);
      if (draft.phone) phone.set(draft.phone);
      if (draft.deviceId) deviceId.set(draft.deviceId);
      if (draft.token) token.set(draft.token);
      if (draft.cookie) cookie.set(draft.cookie);
    }
    importStatus.set(result.message);
  };

  return (
    <Dialog
      open={accountDialogState().open}
      onOpenChange={(open) => (open ? undefined : closeDialogAccount())}
      title={editing() ? "编辑账号" : "添加账号"}
      description={
        editing()
          ? "编辑时，手机号、deviceId、Token、Cookie 留空表示保持原值。"
          : "从移动看家网页读取登录参数；密钥只保存在本机服务中。"
      }
      footer={
        <>
          {editing() ? (
            <Button
              variant="danger"
              class="mr-auto"
              onPress={() => {
                const account = currentAccount();
                if (account) {
                  void deleteAccount(account).then((removed) => {
                    if (removed) closeDialogAccount();
                  });
                }
              }}
            >
              删除账号
            </Button>
          ) : null}
          <Button variant="ghost" onPress={closeDialogAccount}>
            取消
          </Button>
          <Button variant="primary" onPress={save}>
            保存账号
          </Button>
        </>
      }
    >
      <View class="gap-3">
        <View class="flex-row gap-3">
          <View class="min-w-0 flex-1 gap-1.5">
            <Text class="text-xs font-medium text-muted-foreground">账号 ID</Text>
            <Text class="truncate text-sm text-foreground">{id() ?? "保存时自动生成"}</Text>
          </View>
          <Field label="显示名称" value={label()} onChange={label.set} class="min-w-0 flex-1" />
        </View>
        <View class="flex-row gap-3">
          <Field label="手机号" value={phone()} onChange={phone.set} class="min-w-0 flex-1" />
          <Field label="deviceId" value={deviceId()} onChange={deviceId.set} class="min-w-0 flex-1" />
        </View>
        <Field label="网页 Token" value={token()} onChange={token.set} masked />
        <Field label="Cookie（可选）" value={cookie()} onChange={cookie.set} multiline />
        <CheckRow label="启用此账号" checked={enabled()} onChange={enabled.set} />

        <View class="gap-2 rounded-(--radius) border border-border bg-muted/40 p-3">
          <View class="flex-row items-center gap-2">
            <Icon name="settings-2" size={14} tone="muted-foreground" />
            <Text class="flex-1 text-xs font-medium text-foreground">快速获取并导入</Text>
            <IconButton name="copy" size="sm" accessibilityLabel="复制控制台获取代码" onPress={() => void copyFetchScript()} />
          </View>
          <Text class="text-xs leading-4 text-muted-foreground">
            在移动看家网页按 F12 打开 Console，粘贴“复制获取代码”得到的脚本并回车，再把输出粘贴到下面解析。
          </Text>
          <Field label="或手动粘贴输出" value={importText()} onChange={importText.set} multiline />
          <View class="flex-row items-center gap-2">
            <Button size="sm" onPress={applyImport}>
              解析并回填
            </Button>
            {importStatus() ? (
              <Text class={`text-xs ${formError() ? "text-destructive" : "text-success"}`}>{importStatus()}</Text>
            ) : null}
          </View>
        </View>
      </View>
    </Dialog>
  );
}

// --- Camera dialog -------------------------------------------------------------------

function CameraDialog() {
  const name = signal("");
  const enabled = signal(true);
  const error = signal("");

  effect(() => {
    const state = cameraDialogState();
    if (!state.open) return;
    const camera = selectedCamera();
    name.set(camera?.name ?? "");
    enabled.set(camera?.enabled ?? true);
    error.set("");
  });

  const save = () => {
    const camera = selectedCamera();
    if (!camera) return;
    if (!name().trim()) {
      error.set("名称不能为空。");
      return;
    }
    void saveCamera(camera, { name: name().trim(), enabled: enabled() }).then((ok) => {
      if (ok) closeDialogCamera();
    });
  };

  const reset = () => {
    const camera = selectedCamera();
    if (!camera) return;
    void saveCamera(camera, { reset: true }).then((ok) => {
      if (ok) closeDialogCamera();
    });
  };

  return (
    <Dialog
      open={cameraDialogState().open}
      onOpenChange={(open) => (open ? undefined : closeDialogCamera())}
      title="编辑摄像头"
      description="停用后，网页与本地代理流接口都会拒绝该摄像头，并停止其现有中继和云台动作。"
      footer={
        <>
          <Button variant="danger" onPress={reset}>
            恢复默认
          </Button>
          <View class="flex-1" />
          <Button variant="ghost" onPress={closeDialogCamera}>
            取消
          </Button>
          <Button variant="primary" onPress={save}>
            保存
          </Button>
        </>
      }
    >
      <View class="gap-3">
        <Field label="显示名称" value={name()} onChange={name.set} error={error() || null} />
        <CheckRow label="启用此摄像头" checked={enabled()} onChange={enabled.set} />
      </View>
    </Dialog>
  );
}

/** Mounts both dialogs; called once from the app root. */
export function AppDialogs() {
  return (
    <>
      <AccountDialog />
      <CameraDialog />
    </>
  );
}
