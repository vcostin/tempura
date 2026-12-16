import { test, expect, type Page } from "@playwright/test";
import { installTauriMock } from "./fixtures/tauriMock.ts";

/** The Hybrid bell: waiting at zero for a choice, or flowing on by itself. */
test.describe("hybrid bell", () => {
  test.beforeEach(async ({ page }) => {
    await installTauriMock(page);
    await page.goto("/");
    await page.waitForSelector(".rhythm-card");
  });

  const ring = (page: Page, state: Record<string, unknown>, flowing: boolean) =>
    page.evaluate(
      ([s, f]) => {
        const m = (window as any).__tempuraMock;
        m.setSnapshot(s);
        m.emit("hybrid-bell", { flowing: f });
      },
      [state, flowing] as const,
    );
  const calls = (page: Page) => page.evaluate(() => (window as any).__tempuraMock.calls as string[]);
  const base = {
    phase: "focus",
    running: true,
    techniqueId: "hybrid",
    techniqueName: "Hybrid",
    mode: "hybrid",
    cycle: 0,
  };
  const banner = (page: Page) => page.locator(".hybrid-banner");

  test("by default it waits for a choice", async ({ page }) => {
    await ring(page, { ...base, paused: true, durationSecs: 1500, remainingSecs: 0, elapsedSecs: 1500 }, false);
    await expect(banner(page)).toContainText("Focus bell — take a break, or keep flowing.");
    await banner(page).getByRole("button", { name: "Keep flowing" }).click();
    await expect(banner(page)).toHaveCount(0);
    expect(await calls(page)).toContain("timer_continue_flow");
  });

  test("opted in, it keeps flowing and offers only the break", async ({ page }) => {
    const flowing = { ...base, paused: false, isFlow: true, hybridSwitched: true, durationSecs: 0, remainingSecs: 0 };
    await ring(page, { ...flowing, elapsedSecs: 1500 }, true);
    await expect(banner(page)).toContainText("still flowing");
    await expect(banner(page).getByRole("button")).toHaveText(["Take a break"]);
    await expect(page.getByRole("button", { name: "Pause" })).toBeVisible();
    await banner(page).getByRole("button", { name: "Take a break" }).click();
    expect(await calls(page)).toContain("timer_skip");
  });
});
