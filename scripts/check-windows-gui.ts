/**
 * Fails if a Windows exe is a console program: Windows would open a terminal next to
 * the app. Release builds are windowed through `windows_subsystem` in main.rs.
 *
 *   deno run --allow-read scripts/check-windows-gui.ts <exe>
 */

const GUI = 2;

/** The exe's subsystem: 2 is a windowed app, 3 a console program. */
export function peSubsystem(exe: Uint8Array): number {
  const view = new DataView(exe.buffer, exe.byteOffset, exe.byteLength);
  const pe = view.getUint32(0x3c, true);
  if (view.getUint32(pe, true) !== 0x4550) throw new Error("not a Windows exe");
  // 4-byte signature, 20-byte file header, then Subsystem 68 bytes into the optional header.
  return view.getUint16(pe + 24 + 68, true);
}

if (import.meta.main) {
  const path = Deno.args[0];
  const subsystem = peSubsystem(await Deno.readFile(path));
  if (subsystem !== GUI) {
    console.error(`${path} would open a terminal (subsystem ${subsystem}, expected ${GUI})`);
    Deno.exit(1);
  }
  console.log(`${path} opens no terminal`);
}
