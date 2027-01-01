/** The main workspace: player, controls, PTZ pad, gateway output and the log. */

import { effect, Scroll, signal, Text, View, type ViewRef } from "nsh";
import { Slider } from "nsh/base";
import { cameraDialog } from "./dialogs";
import { setPlayerAnchor, updatePlayerHostVisibility } from "../player-host";
import { accountDialogState, cameraDialogState, session } from "../store";
import {
  copyGatewayAddress,
  copyStreamUrl,
  gateway,
  gatewayBusy,
  gatewayError,
  logs,
  muted,
  playerPhase,
  playerResolution,
  ptzDirection,
  ptzPressDown,
  ptzPressUp,
  ptzSpeed,
  refreshGateway,
  relay,
  selectedCamera,
  playerMounted,
  setVolume,
  startGateway,
  startPlayback,
  stopGateway,
  stopPlayback,
  toggleMuted,
  volume,
} from "../store";
import { Badge, BadgeText, SectionTitle, Surface } from "../ui/surface";
import { Button, IconButton } from "../ui/button";
import { Icon } from "../ui/icon";

const PHASE_LABEL: Record<string, string> = {
  idle: "未连接",
  connecting: "连接中",
  reconnecting: "重连中",
  playing: "直播中",
  buffering: "缓冲中",
  stopped: "已停止",
  error: "出错",
};

const PHASE_TONE: Record<string, "neutral" | "info" | "ok" | "warn" | "error"> = {
  idle: "neutral",
  connecting: "info",
  reconnecting: "warn",
  playing: "ok",
  buffering: "info",
  stopped: "neutral",
  error: "error",
};


function phaseLabel(): string {
  const info = playerPhase();
  const base = PHASE_LABEL[info.phase] ?? info.phase;
  return info.detail ? `${base} · ${info.detail}` : base;
}

function VolumeSlider() {
  return (
    <Slider
      value={volume()}
      min={0}
      max={100}
      step={1}
      disabled={muted()}
      onChange={({ value }) => setVolume(Math.round(typeof value === "number" ? value : value[0]))}
      trackClass="h-1.5 rounded-full bg-muted"
      rangeClass="rounded-full bg-primary"
      thumbClass="size-3.5 rounded-full border border-border bg-background shadow-sm"
      accessibilityLabel="音量"
    />
  );
}

// Created once per module load so its host node ID never changes on polling
// re-renders. Childless on purpose: our persistent iframe is its only DOM child.
const initialViewportH = (() => {
  try {
    const win = (globalThis as unknown as { top?: { innerHeight?: number } | null }).top;
    if (win && typeof win.innerHeight === "number" && win.innerHeight > 0) return win.innerHeight;
  } catch {}
  return 800;
})();
const viewportHeight = signal(initialViewportH);
(() => {
  try {
    const win = (globalThis as unknown as { top?: { addEventListener?: (t: string, cb: () => void) => void; innerHeight?: number } | null }).top;
    if (win && typeof win.addEventListener === "function") {
      win.addEventListener("resize", () => {
        if (typeof win.innerHeight === "number" && win.innerHeight > 0) viewportHeight.set(win.innerHeight);
      });
    }
  } catch {}
})();

let cachedPlayerAnchor: ReturnType<typeof View> | null = null;

function playerAnchorElement(): ReturnType<typeof View> {
  if (!cachedPlayerAnchor) {
    cachedPlayerAnchor = (
      <View
        ref={(r) => {
          if (r) setPlayerAnchor(r);
        }}
        class="overflow-hidden rounded-(--radius) border border-border bg-black"
        style={{
          aspectRatio: "16 / 9",
          width: "100%",
          maxWidth: Math.round((viewportHeight() * 0.38 * 16) / 9),
          maxHeight: Math.round(viewportHeight() * 0.38),
          alignSelf: "center",
        }}
      />
    );
  }
  return cachedPlayerAnchor;
}

function PlayerPanel() {
  const camera = selectedCamera;
  const live = () => playerMounted();
  effect(() => {
    updatePlayerHostVisibility(playerMounted() && session().state === "in", accountDialogState().open || cameraDialogState().open);
  });
  const resolution = () => {
    const size = playerResolution();
    return size ? `${size.width}×${size.height}` : null;
  };
  return (
    <Surface class="p-4">
      <SectionTitle
        title="实时画面"
        trailing={
          <View class="flex-row items-center gap-2">
            <Badge tone={PHASE_TONE[playerPhase().phase] ?? "neutral"}>
              <BadgeText>{phaseLabel()}</BadgeText>
            </Badge>
            {resolution() ? (
              <Badge tone="neutral">
                <BadgeText>{resolution()!}</BadgeText>
              </Badge>
            ) : null}
          </View>
        }
      />
      {playerAnchorElement()}

      <View class="flex-row items-center gap-2">
        <IconButton
          name={muted() ? "volume-x" : "volume-2"}
          accessibilityLabel={muted() ? "取消静音" : "静音"}
          disabled={!live()}
          onPress={() => toggleMuted()}
        />
        <View class="min-w-0 flex-1">
          <VolumeSlider />
        </View>
        <Text class="w-10 text-end text-xs tabular-nums text-muted-foreground">{volume()}</Text>
        <Button disabled={!camera()?.streamPath} onPress={() => void startPlayback()}>
          播放
        </Button>
        <Button variant="outline" disabled={!live()} onPress={() => stopPlayback(true)}>
          停止
        </Button>
      </View>

      <View class="flex-row items-center gap-2 rounded-(--radius) border border-border bg-muted/30 px-3 py-2">
        <Text class="text-xs font-medium text-muted-foreground">本地代理流</Text>
        <Text class="min-w-0 flex-1 truncate text-xs text-foreground">{camera()?.streamPath ?? "—"}</Text>
        <Button size="sm" disabled={!camera()?.streamPath} onPress={() => void copyStreamUrl()}>
          复制地址
        </Button>
      </View>
      <Text class="text-xs leading-4 text-muted-foreground">
        复制的地址已自动附带媒体 Token（与 RTMP / RTSP 分享地址一致）；分享地址包含访问凭据，仅写入剪贴板，不会在页面展示或保存。
      </Text>
    </Surface>
  );
}

function GatewayPanel() {
  const camera = selectedCamera;
  const status = () => gateway();
  const phase = () => status()?.phase ?? "unknown";
  const running = () => Boolean(status()?.running || phase() === "running");
  const badge = () => {
    if (!camera()) return "未选择";
    if (gatewayBusy()) return gatewayBusy() === "stop" ? "停止中" : "启动中";
    if (gatewayError()) return "状态异常";
    if (!status()) return "检查中";
    if (status()?.enabled === false) return "未启用";
    if (status()?.available === false) return "不可用";
    if (phase() === "failed") return "运行失败";
    if (running()) return "运行中";
    return "已停止";
  };
  const tone = () => {
    if (running()) return "ok" as const;
    if (phase() === "failed" || gatewayError()) return "error" as const;
    if (status()?.available === false || status()?.enabled === false) return "warn" as const;
    return "neutral" as const;
  };
  const detail = () => {
    if (!camera()) return "请选择摄像头";
    if (gatewayBusy() === "start") return "正在启动本机 FFmpeg 输出…";
    if (gatewayBusy() === "stop") return "正在停止网关输出…";
    if (gatewayBusy()) return "正在获取分享地址并写入剪贴板…";
    if (gatewayError()) return gatewayError();
    if (!status()) return "正在检查网关输出状态…";
    if (status()?.available === false) return "本机未安装可用的 FFmpeg";
    if (phase() === "failed") return status()?.lastError ?? "网关输出异常";
    if (running())
      return `RTMP ${status()?.rtmpReady ? "就绪" : "未就绪"} · RTSP ${
        status()?.rtspReady ? "就绪" : "未就绪"
      } · ${Math.max(0, Number(status()?.clients ?? 0))} 个客户端`;
    return "点击“启动输出”，或直接复制地址自动启动";
  };
  const canCopy = () =>
    Boolean(camera() && !gatewayBusy() && (running() || (status()?.available && status()?.enabled)));
  return (
    <Surface class="p-4">
      <SectionTitle
        title="RTMP / RTSP 输出"
        trailing={
          <View class="flex-row items-center gap-2">
            <Badge tone={tone()}>
              <BadgeText>{badge()}</BadgeText>
            </Badge>
            <Text class="text-xs text-muted-foreground">{detail()}</Text>
          </View>
        }
      />
      <View class="flex-row items-center gap-2">
        <Button
          size="sm"
          disabled={!camera() || Boolean(gatewayBusy()) || running()}
          busy={gatewayBusy() === "start"}
          onPress={() => void startGateway()}
        >
          启动输出
        </Button>
        <Button
          size="sm"
          variant="danger"
          disabled={!running() || Boolean(gatewayBusy())}
          busy={gatewayBusy() === "stop"}
          onPress={() => void stopGateway()}
        >
          停止输出
        </Button>
        <View class="flex-1" />
        <Button size="sm" disabled={!canCopy()} busy={gatewayBusy() === "rtmp"} onPress={() => void copyGatewayAddress("rtmp")}>
          复制 RTMP
        </Button>
        <Button size="sm" disabled={!canCopy()} busy={gatewayBusy() === "rtsp"} onPress={() => void copyGatewayAddress("rtsp")}>
          复制 RTSP
        </Button>
      </View>
      <Text class="text-xs leading-4 text-muted-foreground">
        默认直接复制源流（不重编码，码率与源一致）；仅当源流编码不兼容 RTMP 时由 FFmpeg 自动兜底。依赖本机 FFmpeg。
      </Text>
    </Surface>
  );
}

// --- PTZ -------------------------------------------------------------------------------

function DpadButton(props: {
  direction: "up" | "down" | "left" | "right";
  name: "chevron-up" | "chevron-down" | "chevron-left" | "chevron-right";
  label: string;
}) {
  const camera = selectedCamera;
  const disabled = () => !camera()?.ptzSupport || !camera()?.online;
  const active = () => ptzDirection() === props.direction;
  return (
    <View
      role="button"
      accessibilityLabel={`云台${props.label}`}
      accessibilityState={{ pressed: active() }}
      onPressDown={() => void ptzPressDown(props.direction)}
      onPressUp={() => void ptzPressUp()}
      class={`size-12 items-center justify-center rounded-(--radius) border transition-colors duration-150 ${
        active() ? "border-primary bg-primary/15" : "border-border bg-background hover:bg-muted active:bg-accent"
      } ${disabled() ? "opacity-40" : ""}`}
    >
      <Icon name={props.name} size={18} tone={active() ? "primary" : "muted-foreground"} />
    </View>
  );
}

function PtzPanel() {
  const camera = selectedCamera;
  const blocked = () => {
    if (!camera()) return "请选择摄像头";
    if (!camera()?.ptzSupport) return "该摄像头不支持云台";
    if (!camera()?.online) return "摄像头当前离线";
    return "";
  };
  return (
    <Surface class="p-4">
      <SectionTitle
        title="云台控制"
        trailing={
          blocked() ? (
            <Text class="text-xs text-muted-foreground">{blocked()}</Text>
          ) : (
            <Badge tone={ptzDirection() ? "info" : "neutral"}>
              <BadgeText>{ptzDirection() ? "移动中" : "待命"}</BadgeText>
            </Badge>
          )
        }
      />
      <View class="flex-row items-center gap-5">
        <View class="gap-1">
          <View class="flex-row justify-center gap-1">
            <View class="size-12" />
            <DpadButton direction="up" name="chevron-up" label="向上" />
            <View class="size-12" />
          </View>
          <View class="flex-row justify-center gap-1">
            <DpadButton direction="left" name="chevron-left" label="向左" />
            <View
              role="button"
              accessibilityLabel="停止云台"
              onPressUp={() => void ptzPressUp()}
              class="size-12 items-center justify-center rounded-(--radius) border border-destructive/30 bg-destructive/10 active:bg-destructive/20"
            >
              <Icon name="square" size={14} tone="destructive" />
            </View>
            <DpadButton direction="right" name="chevron-right" label="向右" />
          </View>
          <View class="flex-row justify-center gap-1">
            <View class="size-12" />
            <DpadButton direction="down" name="chevron-down" label="向下" />
            <View class="size-12" />
          </View>
        </View>
        <View class="min-w-0 flex-1 gap-2">
          <View class="flex-row items-center justify-between">
            <Text class="text-xs font-medium text-muted-foreground">移动速度</Text>
            <Text class="text-sm font-semibold tabular-nums text-foreground">{ptzSpeed()}</Text>
          </View>
          <Slider
            value={ptzSpeed()}
            min={1}
            max={10}
            step={1}
            onChange={({ value }) => ptzSpeed.set(Math.round(typeof value === "number" ? value : value[0]))}
            trackClass="h-1.5 rounded-full bg-muted"
            rangeClass="rounded-full bg-primary"
            thumbClass="size-3.5 rounded-full border border-border bg-background shadow-sm"
            accessibilityLabel="云台移动速度"
          />
          <Text class="text-xs leading-4 text-muted-foreground">
            按住方向键持续移动，松开立即停止；单次最长 3 秒，服务端另有自动停止兜底。
          </Text>
        </View>
      </View>
    </Surface>
  );
}

// --- Log ---------------------------------------------------------------------------------

function LogPanel() {
  return (
    <Surface class="p-4">
      <SectionTitle title="操作记录" />
      <View class="max-h-40 flex-col gap-1 overflow-hidden">
        <Each of={logs()} key={(entry) => entry.id}>
          {(entry) => (
            <Text class="text-xs leading-4 text-muted-foreground">
              {entry().at} · {entry().text}
            </Text>
          )}
        </Each>
        {logs().length === 0 ? <Text class="text-xs text-muted-foreground">暂无记录。</Text> : null}
      </View>    </Surface>
  );
}

// --- Workspace ---------------------------------------------------------------------------

export function Workspace() {
  const camera = selectedCamera;
  effect(() => {
    if (camera()) void refreshGateway();
    else gateway.set(null);
  });
  return (
    <View class="flex-1 flex-col overflow-hidden bg-background">
      <View class="flex-row items-center gap-3 border-b border-border px-4 py-3">
        <View class="min-w-0 flex-1 flex-row items-center gap-2.5">
          <Text class="truncate text-base font-semibold text-foreground">{camera()?.name ?? "请选择摄像头"}</Text>
          {camera() ? (
            <>
              <Badge tone={camera()!.online ? "ok" : "error"}>
                <BadgeText>{camera()!.online ? "在线" : "离线"}</BadgeText>
              </Badge>
              <Badge tone={camera()!.supported ? "neutral" : "warn"}>
                <BadgeText>{camera()!.supported ? "V2" : "不支持"}</BadgeText>
              </Badge>
              <Text class="hidden truncate text-xs text-muted-foreground lg:block">
                {camera()!.model || camera()!.macId} · {camera()!.accountLabel}
              </Text>
            </>
          ) : null}
        </View>
        <Button disabled={!camera()} onPress={() => cameraDialog.open("")}>
          编辑摄像头
        </Button>
      </View>

      {camera() ? (
        <View class="shrink-0 px-4 pt-4">
          <PlayerPanel />
        </View>
      ) : null}

      <Scroll class="flex-1">
        <View class="flex-1 flex-col gap-4 p-4">
          {camera() ? (
            <>
              <View class="flex-col gap-4 lg:flex-row">
                <View class="min-w-0 flex-1">
                  <PtzPanel />
                </View>
                <View class="min-w-0 flex-1 flex-col gap-4">
                  <GatewayPanel />
                  <LogPanel />
                  {relay()?.lastError ? <Text class="text-xs text-destructive">中继状态：{relay()!.lastError}</Text> : null}
                </View>
              </View>
            </>
          ) : (
            <View class="min-h-64 flex-1 flex-col items-center justify-center gap-2">
              <Icon name="monitor-play" size={32} tone="muted-foreground" />
              <Text class="text-sm text-muted-foreground">从左侧选择一台摄像头开始</Text>
            </View>
          )}
        </View>
      </Scroll>
    </View>
  );
}

