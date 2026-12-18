/// <reference lib="deno.ns" />
/** Release builds on Windows must not open a terminal next to the app. */
import { peSubsystem } from "../../scripts/check-windows-gui.ts";

Deno.test("main.rs makes release builds windowed apps", async () => {
  const main = await Deno.readTextFile(new URL("../../src-tauri/src/main.rs", import.meta.url));
  if (!/^#!\[cfg_attr\(not\(debug_assertions\), windows_subsystem = "windows"\)\]$/m.test(main)) {
    throw new Error("main.rs lost windows_subsystem: release builds would open a terminal");
  }
});

Deno.test("peSubsystem reads the subsystem from an exe's header", () => {
  const exe = new Uint8Array(256);
  const view = new DataView(exe.buffer);
  view.setUint32(0x3c, 0x80, true);
  view.setUint32(0x80, 0x4550, true);
  view.setUint16(0x80 + 24 + 68, 3, true);
  if (peSubsystem(exe) !== 3) throw new Error("expected a console program");
});
