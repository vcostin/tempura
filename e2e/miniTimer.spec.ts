import { test, expect, type Page } from "@playwright/test";
import { installTauriMock } from "./fixtures/tauriMock.ts";

/** The mini timer: an opt-in window with the ring and the clock. */
const calls = (page: Page) => page.evaluate(() => (window as any).__tempuraMock.calls as string[]);
const opened = (page: Page) =>
  page.evaluate(() =>
    ((window as any).__tempuraMock.argsLog as [string, any][])
      .filter(([cmd]) => cmd === "set_mini_timer")
      .map(([, a]) => a.open),
  );

test.describe("mini timer window", () => {
  test.beforeEach(async ({ page }) => {
    await page.setViewportSize({ width: 132, height: 132 });
    await installTauriMock(page, { windowLabel: "mini", settings: { miniTimer: true } });
    await page.goto("/");
    await page.waitForSelector(".mini");
  });

  const push = (page: Page, state: Record<string, unknown>) =>
    page.evaluate((s) => (window as any).__tempuraMock.setSnapshot(s), state);

  test("shows only the ring, the time left and the phase", async ({ page }) => {
    await push(page, { phase: "focus", running: true, durationSecs: 1500, remainingSecs: 754, elapsedSecs: 746 });
    await expect(page.locator(".mini-clock")).toHaveText("12:34");
    await expect(page.locator(".mini-phase")).toHaveText("Focus");
    await expect(page.locator(".brand-header")).toHaveCount(0);
    await expect(page.locator(".window-controls")).toHaveCount(0);
  });

  test("counts up while flowing", async ({ page }) => {
    await push(page, { phase: "focus", running: true, isFlow: true, durationSecs: 0, remainingSecs: 0, elapsedSecs: 3725 });
    await expect(page.locator(".mini-clock")).toHaveText("1:02:05");
  });

  test("a press drags only once the pointer moves", async ({ page }) => {
    const drags = async () => (await calls(page)).filter((c) => c === "plugin:window|start_dragging").length;
    await page.mouse.move(66, 90);
    await page.mouse.down();
    await page.mouse.up();
    expect(await drags()).toBe(0);
    await page.mouse.down();
    await page.mouse.move(80, 100, { steps: 3 });
    await page.mouse.up();
    expect(await drags()).toBe(1);
  });

  test("double-click opens Tempura; the × closes the mini timer", async ({ page }) => {
    await page.locator(".mini-clock").dblclick();
    expect(await calls(page)).toContain("show_main_window");
    await page.locator(".mini").hover();
    await page.getByRole("button", { name: "Close mini timer" }).click();
    await expect.poll(() => opened(page)).toEqual([false]);
  });
});

test("the window menu and Settings switch the mini timer", async ({ page }) => {
  await installTauriMock(page);
  await page.goto("/");
  await page.getByRole("button", { name: "Window menu" }).click();
  const item = page.getByRole("menuitemcheckbox", { name: "Mini timer" });
  await expect(item).toHaveAttribute("aria-checked", "false");
  await item.click();
  await expect.poll(() => opened(page)).toEqual([true]);
  await page.getByRole("button", { name: "Window menu" }).click();
  await expect(item).toHaveAttribute("aria-checked", "true");
  await page.keyboard.press("Escape");

  await page.getByRole("button", { name: "Settings" }).first().click();
  const toggle = page.getByRole("switch", { name: "Mini timer on top" });
  await expect(toggle).toHaveAttribute("aria-checked", "true");
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  expect(await calls(page)).toContain("update_settings");
});
