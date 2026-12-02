import { useEffect } from "react";
import { Shell } from "./components/Shell.tsx";
import { LockScreen, ProtectVault } from "./vault/LockScreens.tsx";
import { startVaultSession, useVaultSession, VaultPicker } from "./vault/index.ts";

export default function App() {
  const phase = useVaultSession((s) => s.phase);
  useEffect(() => startVaultSession(), []);
  if (phase.phase === "open" || phase.phase === "sample") return <Shell />;
  // A locked or protecting vault never mounts the shell: no tree, note, palette, switcher or hotkey.
  if (phase.phase === "locked") return <LockScreen key={phase.vaultId} phase={phase} />;
  if (phase.phase === "protecting") return <ProtectVault key={phase.vaultId} phase={phase} />;
  return <VaultPicker />;
}
