import { useEffect } from "react";
import { Shell } from "./components/Shell.tsx";
import { startVaultSession, useVaultSession, VaultPicker } from "./vault/index.ts";

export default function App() {
  const phase = useVaultSession((s) => s.phase.phase);
  useEffect(() => startVaultSession(), []);
  return phase === "open" || phase === "sample" ? <Shell /> : <VaultPicker />;
}
