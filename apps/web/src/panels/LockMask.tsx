import type { ReactNode } from "react";
import { useVaultSession } from "../vault/instance.ts";

/**
 * Hides a panel over browser-wide state (bookmarks, projects: one `localStorage` key for every
 * vault, P1-18) while a vault in this browser is locked and not unlocked in this tab, because
 * that state may hold the locked vault's note paths.
 */
export function LockMask({ children }: { children: ReactNode }) {
  const masked = useVaultSession((s) => s.masked);
  if (!masked) return <>{children}</>;
  return (
    <p className="vault-hint panel-masked" data-testid="panel-masked">
      Hidden while a locked vault is not unlocked in this tab: this list is shared by every vault in this browser.
    </p>
  );
}
