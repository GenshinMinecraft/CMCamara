/** CMCamara console root: bootstrap the store, then log in or work. */

import { mount, Text, View } from "nsh";
import { bootstrap, loadError, loadAll, loading, session } from "./src/store";
import { AppDialogs } from "./src/screens/dialogs";
import { LoginScreen } from "./src/screens/login";
import { Sidebar } from "./src/screens/sidebar";
import { Workspace } from "./src/screens/workspace";
import { Toaster } from "./src/ui/toast";
import { Button } from "./src/ui/button";

function CheckedRoot() {
  return (
    <View class="flex-1 items-center justify-center gap-3 bg-background">
      <Text class="text-sm text-muted-foreground">正在连接本机服务…</Text>
    </View>
  );
}

function OutRoot() {
  return <LoginScreen />;
}

function InRoot() {
  return (
    <View class="flex-1 flex-row bg-background">
      <Sidebar />
      <Workspace />
    </View>
  );
}

function LoadErrorBanner() {
  const error = () => loadError();
  if (!error()) return null;
  return (
    <View class="flex-row items-center gap-2 border-b border-destructive/30 bg-destructive/10 px-4 py-2">
      <Text class="min-w-0 flex-1 text-xs text-destructive">{error()}</Text>
      <Button size="sm" onPress={() => void loadAll(false)} disabled={loading()}>
        重试
      </Button>
    </View>
  );
}

function App() {
  bootstrap();
  return (
    <View class="flex-1 flex-col bg-background">
      <LoadErrorBanner />
      {session().state === "checking" ? <CheckedRoot /> : session().state === "out" ? <OutRoot /> : <InRoot />}
      <AppDialogs />
      <Toaster />
    </View>
  );
}

export default App;

mount(App);
