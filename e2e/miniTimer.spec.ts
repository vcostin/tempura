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

  for (const [narrow, wide] of [[["11:11", 671], ["20:00", 1200]], [["1:11:11", 4271], ["3:00:00", 10800]]] as const) {
    test(`the clock is as wide at ${narrow[0]} as at ${wide[0]}`, async ({ page }) => {
      const widths: number[] = [];
      for (const [text, remainingSecs] of [narrow, wide]) {
        await push(page, { phase: "focus", running: true, durationSecs: 10800, remainingSecs });
        await expect(page.locator(".mini-clock")).toHaveText(text);
        widths.push(await page.locator(".mini-clock").evaluate((el) => el.getBoundingClientRect().width));
      }
      expect(widths[0]).toBeCloseTo(widths[1], 1);
    });
  }

  test("the widest clocks stay inside the ring", async ({ page }) => {
    for (const [text, remainingSecs] of [["20:00", 1200], ["10:00:00", 36000]] as const) {
      await push(page, { phase: "focus", running: true, durationSecs: 36000, remainingSecs });
      await expect(page.locator(".mini-clock")).toHaveText(text);
      const gap = await page.evaluate(() => {
        const track = document.querySelector(".mini svg circle")!;
        const ring = track.getBoundingClientRect();
        const scale = (track as SVGGraphicsElement).getScreenCTM()!.a;
        const inner = (ring.width - parseFloat(getComputedStyle(track).strokeWidth) * scale) / 2;
        const cx = ring.x + ring.width / 2;
        const cy = ring.y + ring.height / 2;
        const clock = document.querySelector(".mini-clock")!.getBoundingClientRect();
        const reach = Math.max(
          ...[clock.left, clock.right].flatMap((x) => [clock.top, clock.bottom].map((y) => Math.hypot(x - cx, y - cy))),
        );
        return inner - reach;
      });
      expect(gap).toBeGreaterThanOrEqual(0);
    }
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

for (const locale of ["ar", "he"]) {
  test(`the mini clock reads left to right in an RTL locale (${locale})`, async ({ page }) => {
    await page.setViewportSize({ width: 132, height: 132 });
    await installTauriMock(page, { windowLabel: "mini", settings: { miniTimer: true, locale } });
    await page.goto("/");
    await page.waitForSelector(".mini");
    await page.evaluate(() =>
      (window as any).__tempuraMock.setSnapshot({ running: true, phase: "focus", remainingSecs: 739, durationSecs: 900 }),
    );
    await expect(page.locator("html")).toHaveAttribute("dir", "rtl");
    await expect(page.locator(".mini-clock")).toHaveText("12:19");
    const xs = await page.locator(".clock-digit").evaluateAll((els) => els.map((el) => el.getBoundingClientRect().x));
    expect(xs).toEqual([...xs].sort((a, b) => a - b));
  });
}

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
