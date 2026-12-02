// The screens of the temporary lock (P1-18, docs/design/temp-lock.md): the lock screen, and the
// passkey and recovery-phrase setup after a protected vault is created. They render instead of
// the shell, so no tree, note, palette or switcher is mounted while a vault is locked.
import { useEffect, useRef, useState, type FormEvent, type ReactNode } from "react";
import {
  create,
  normalisePhrase,
  NOT_ENCRYPTED_NOTE,
  PasskeyCancelledError,
  passkeysSupported,
  registerPasskey,
  unlockWithPasskey,
  unlockWithPhrase,
  type Created,
} from "../lock/index.ts";
import { lockStore, vaultSession } from "./instance.ts";
import type { VaultPhase } from "./session.ts";

const message = (e: unknown): string => (e instanceof Error ? e.message : String(e));

function Card({ testId, children }: { testId: string; children: ReactNode }) {
  return (
    <div className="vault-picker" data-testid={testId}>
      <main className="vault-card" aria-labelledby="lock-title">
        {children}
      </main>
    </div>
  );
}

const NotEncrypted = () => (
  <p className="vault-hint" data-testid="not-encrypted">
    {NOT_ENCRYPTED_NOTE}
  </p>
);

/**
 * True until the first lock screen of this page load has mounted. Only that one asks for the
 * passkey by itself, and not when it comes from "Lock vault" (`userLocked`): a lock screen after
 * that, or after a cancelled prompt, waits for a click. A module flag, so it is once per page load and survives the screen unmounting.
 */
let firstLockScreen = true;

/** The document may call `credentials.get()`: browsers reject it from an unfocused or hidden page. */
const documentReady = (): boolean => document.visibilityState === "visible" && document.hasFocus();

/** "“name” is locked": unlock with the passkey or the recovery phrase. */
export function LockScreen({ phase }: { phase: Extract<VaultPhase, { phase: "locked" }> }) {
  const { vaultId, name, record, problem, userLocked } = phase;
  const [usePhrase, setUsePhrase] = useState(false);
  const [words, setWords] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  /** The automatic passkey prompt of the first lock screen is open. */
  const [waiting, setWaiting] = useState(false);
  /** Set while the automatic prompt is open: a click on the button must not start a second `get()`. */
  const auto = useRef<AbortController | null>(null);
  /** This screen is the first of the page load (set once, kept over React's dev double mount). */
  const first = useRef(false);
  const claimed = useRef(false);
  /** Cancels the automatic attempt that is still waiting for the page to get focus. */
  const disarm = useRef<(() => void) | null>(null);
  const host = globalThis.location?.hostname ?? "";
  const otherHost = record && record.rpId !== host ? record.rpId : null;

  // The first lock screen after the page loads asks for the passkey at once (Touch ID), so the
  // user does not have to click. A cancelled prompt, or Safari wanting a click, leaves the screen
  // as it is with no message. Not after "Lock vault": the user just locked it.
  useEffect(() => {
    if (!claimed.current) {
      claimed.current = true;
      first.current = firstLockScreen && !userLocked;
      firstLockScreen = false;
    }
    if (!first.current || !record || problem || otherHost !== null || !passkeysSupported()) return;
    let stop = () => {};
    const run = async () => {
      const ctl = new AbortController();
      auto.current = ctl;
      setWaiting(true);
      try {
        const key = await unlockWithPasskey(vaultId, record, ctl.signal);
        if (ctl.signal.aborted) {
          key.wipe();
          return;
        }
        setBusy(true);
        await vaultSession.unlock(vaultId, key);
      } catch (e) {
        if (!(e instanceof PasskeyCancelledError)) setError(message(e));
      } finally {
        if (auto.current === ctl) auto.current = null;
        setWaiting(false);
        setBusy(false);
      }
    };
    const begin = () => {
      stop();
      first.current = false; // one attempt per page load
      disarm.current = null;
      void run();
    };
    // Deferred a tick: React's dev double mount cleans up before anything starts.
    const timer = setTimeout(() => {
      if (documentReady()) return begin();
      // A browser rejects `get()` from an unfocused page: wait for the first focus.
      const check = () => documentReady() && begin();
      window.addEventListener("focus", check);
      document.addEventListener("visibilitychange", check);
      stop = () => {
        window.removeEventListener("focus", check);
        document.removeEventListener("visibilitychange", check);
      };
    }, 0);
    // A click on "Unlock with passkey" before the page had focus takes over from the automatic one.
    disarm.current = () => {
      clearTimeout(timer);
      stop();
      first.current = false;
      disarm.current = null;
    };
    return () => {
      clearTimeout(timer);
      stop();
      disarm.current = null;
      auto.current?.abort();
      auto.current = null;
    };
  }, [vaultId, record, problem, otherHost, userLocked]);

  const attempt = async (fn: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await fn();
    } catch (e) {
      setError(message(e));
    } finally {
      setBusy(false);
    }
  };
  const passkey = () => {
    if (auto.current) return; // the automatic prompt is open: answer that one
    disarm.current?.();
    void attempt(async () => {
      if (!record) return;
      await vaultSession.unlock(vaultId, await unlockWithPasskey(vaultId, record));
    });
  };
  const phrase = (e: FormEvent) => {
    e.preventDefault();
    void attempt(async () => {
      if (!record) return;
      await vaultSession.unlock(vaultId, await unlockWithPhrase(vaultId, record, words));
      setWords("");
    });
  };

  return (
    <Card testId="lock-screen">
      <h1 id="lock-title">“{name}” is locked</h1>
      <NotEncrypted />
      {problem && (
        <p role="alert" className="vault-problem">
          {problem}
        </p>
      )}
      {record && otherHost && (
        <p role="alert" className="vault-problem" data-testid="lock-other-host">
          This passkey belongs to {otherHost}. Use the recovery phrase here.
        </p>
      )}
      {error && (
        <p role="alert" className="vault-problem" data-testid="lock-error">
          {error}
        </p>
      )}
      {waiting && (
        <p className="vault-hint" role="status" data-testid="lock-waiting">
          Waiting for your passkey…
        </p>
      )}
      {record && !usePhrase && (
        <div className="vault-actions">
          <button type="button" className="btn" onClick={passkey} disabled={busy || otherHost !== null} autoFocus>
            Unlock with passkey
          </button>
          <button type="button" className="btn" onClick={() => {
              disarm.current?.();
              auto.current?.abort(); // close the open passkey prompt
              setUsePhrase(true);
            }} disabled={busy}>
            Use recovery phrase
          </button>
        </div>
      )}
      {record && usePhrase && (
        <form className="vault-create lock-phrase" onSubmit={phrase}>
          <label htmlFor="lock-phrase">Recovery phrase (24 words)</label>
          <textarea
            id="lock-phrase"
            rows={4}
            value={words}
            onChange={(e) => setWords(e.target.value)}
            autoComplete="off"
            autoCapitalize="none"
            autoCorrect="off"
            spellCheck={false}
            autoFocus
          />
          <div className="vault-actions">
            <button type="submit" className="btn" disabled={busy || !words.trim()}>
              Unlock
            </button>
            <button type="button" className="btn" onClick={() => setUsePhrase(false)} disabled={busy}>
              Use passkey
            </button>
          </div>
        </form>
      )}
      <div className="vault-actions lock-back">
        <button type="button" className="btn" onClick={() => vaultSession.pick()} disabled={busy}>
          Choose another vault
        </button>
      </div>
    </Card>
  );
}

/** Three distinct positions out of 24, for the "Check your recovery phrase" step. */
function pickPositions(): number[] {
  const out = new Set<number>();
  const r = new Uint32Array(1);
  while (out.size < 3) out.add(globalThis.crypto.getRandomValues(r)[0]! % 24);
  return [...out].sort((a, b) => a - b);
}

/** After "Create vault" with "Protect with a passkey": passkey, phrase, check, then open. */
export function ProtectVault({ phase }: { phase: Extract<VaultPhase, { phase: "protecting" }> }) {
  const { vaultId, name } = phase;
  const [step, setStep] = useState<"passkey" | "phrase" | "check">("passkey");
  const [created, setCreated] = useState<Created | null>(null);
  const [saved, setSaved] = useState(false);
  const [positions, setPositions] = useState<number[]>([]);
  const [answers, setAnswers] = useState<string[]>(["", "", ""]);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  /** Set synchronously, so a double submit cannot save twice or hand the key over twice. */
  const finishing = useRef(false);

  const skip = () => {
    created?.vaultKey.wipe();
    void vaultSession.open(vaultId);
  };

  const makePasskey = async () => {
    setBusy(true);
    setError(null);
    try {
      setCreated(await create(vaultId, await registerPasskey()));
      setStep("phrase");
    } catch (e) {
      setError(message(e));
    } finally {
      setBusy(false);
    }
  };

  const toCheck = () => {
    setPositions(pickPositions());
    setAnswers(["", "", ""]);
    setError(null);
    setStep("check");
  };

  const finish = async (e: FormEvent) => {
    e.preventDefault();
    if (!created || finishing.current) return;
    const wrong = positions.filter((p, i) => normalisePhrase(answers[i] ?? "") !== created.phrase[p]);
    if (wrong.length) {
      setError(`${wrong.map((p) => `Word ${p + 1}`).join(", ")} ${wrong.length === 1 ? "is" : "are"} not right.`);
      return;
    }
    finishing.current = true;
    setBusy(true);
    setError(null);
    try {
      // Saved only now, so a vault never has a lock without a confirmed way back in.
      lockStore.write(vaultId, created.record);
      await vaultSession.unlock(vaultId, created.vaultKey);
    } catch (err) {
      setError(message(err));
      setBusy(false);
      finishing.current = false;
    }
  };

  let body;
  if (step === "passkey") {
    body = (
      <>
        <p>Robsidian will ask for this passkey, or for a recovery phrase, before it shows “{name}”.</p>
        <div className="vault-actions">
          <button type="button" className="btn" onClick={() => void makePasskey()} disabled={busy} autoFocus>
            {error ? "Try again" : "Create passkey"}
          </button>
          <button type="button" className="btn" onClick={skip} disabled={busy}>
            Continue without a lock
          </button>
        </div>
      </>
    );
  } else if (step === "phrase" && created) {
    body = (
      <>
        <p>Write these 24 words down, in order. They are the only way in if the passkey is lost. They are shown once.</p>
        <ol className="recovery-phrase" data-testid="recovery-phrase">
          {created.phrase.map((w, i) => (
            <li key={i}>
              <span className="recovery-n">{i + 1}</span> <span className="recovery-word">{w}</span>
            </li>
          ))}
        </ol>
        <label className="vault-check">
          <input type="checkbox" checked={saved} onChange={(e) => setSaved(e.target.checked)} /> I saved it
        </label>
        <div className="vault-actions">
          <button type="button" className="btn" onClick={toCheck} disabled={!saved}>
            Continue
          </button>
        </div>
      </>
    );
  } else {
    body = (
      <form onSubmit={(e) => void finish(e)} className="vault-create">
        <p>Type these words of your recovery phrase.</p>
        {positions.map((p, i) => (
          <div className="vault-create-row recovery-check" key={p}>
            <label htmlFor={`recovery-${p}`}>Word {p + 1}</label>
            <input
              id={`recovery-${p}`}
              value={answers[i]}
              onChange={(e) => setAnswers((a) => a.map((x, j) => (j === i ? e.target.value : x)))}
              autoComplete="off"
              autoCapitalize="none"
              spellCheck={false}
              autoFocus={i === 0}
            />
          </div>
        ))}
        <div className="vault-actions">
          <button type="submit" className="btn" disabled={busy}>
            Finish
          </button>
          <button type="button" className="btn" onClick={() => setStep("phrase")} disabled={busy}>
            Show the phrase again
          </button>
        </div>
      </form>
    );
  }

  return (
    <Card testId="protect-vault">
      <h1 id="lock-title">{step === "passkey" ? "Protect with a passkey" : step === "phrase" ? "Your recovery phrase" : "Check your recovery phrase"}</h1>
      <NotEncrypted />
      {error && (
        <p role="alert" className="vault-problem" data-testid="lock-error">
          {error}
        </p>
      )}
      {body}
      {step !== "passkey" && (
        <div className="vault-actions lock-back">
          <button type="button" className="btn" onClick={skip} disabled={busy}>
            Continue without a lock
          </button>
        </div>
      )}
    </Card>
  );
}
