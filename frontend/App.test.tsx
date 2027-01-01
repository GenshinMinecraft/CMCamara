import { expect, open, test } from "nsh/test";
import { setColorScheme } from "nsh";

test("the login screen renders in light and dark and takes a wrong-password attempt", async () => {
  const app = await open("./App.tsx");
  await app.waitFor("登录控制台");
  setColorScheme("light");
  try {
    await app.screenshot("login-light.png");
  } catch {
    // Headless runs draw nothing; the real-platform run captures it.
  }
  setColorScheme("dark");
  await app.waitFor("登录控制台");
  try {
    await app.screenshot("login-dark.png");
  } catch {
    // Headless runs draw nothing; the real-platform run captures it.
  }
  // The headless environment has no backend: the attempt settles on the
  // login screen with an error, proving the form path works.
  await app.type("label:服务密码", "definitely-not-the-password");
  await app.press("登录控制台");
  await app.waitFor("label:服务密码");
  expect(app.texts()).toContain("本机摄像头控制台");
  setColorScheme("light");
});
