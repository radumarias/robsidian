// The 24-word recovery phrase, through @scure/bip39 and its English list.
import { entropyToMnemonic, mnemonicToEntropy } from "@scure/bip39";
import { wordlist } from "@scure/bip39/wordlists/english.js";
import { KEY_BYTES } from "./format.ts";

export const PHRASE_WORDS = 24;

/** The words are not a valid 24-word recovery phrase (count, spelling or checksum). */
export class InvalidPhraseError extends Error {
  override name = "InvalidPhraseError";
}

/** 32 bytes of entropy as 24 words. */
export function phraseFromEntropy(entropy: Uint8Array): string[] {
  if (entropy.length !== KEY_BYTES) throw new RangeError("the phrase needs 32 bytes of entropy");
  return entropyToMnemonic(entropy, wordlist).split(" ");
}

/**
 * The phrase as the library reads it. @scure/bip39 applies NFKD and then splits on single
 * spaces only: it does not trim, lower-case or collapse whitespace, and two spaces make an empty
 * word. So the app does that here: NFKD, lower case, any run of whitespace (newlines, tabs) as
 * one space, nothing at the ends.
 */
export function normalisePhrase(input: string): string {
  return input.normalize("NFKD").toLowerCase().trim().split(/\s+/u).filter(Boolean).join(" ");
}

/**
 * The phrase's 256 bits of entropy (not the PBKDF2 seed: docs/design/temp-lock.md). Exactly 24
 * words: the library also takes 12 to 21, which would give shorter entropy.
 */
export function phraseEntropy(input: string): Uint8Array<ArrayBuffer> {
  const phrase = normalisePhrase(input);
  const words = phrase ? phrase.split(" ") : [];
  if (words.length !== PHRASE_WORDS) throw new InvalidPhraseError(`A recovery phrase has ${PHRASE_WORDS} words; this has ${words.length}.`);
  const unknown = words.findIndex((w) => !wordlist.includes(w));
  if (unknown >= 0) throw new InvalidPhraseError(`Word ${unknown + 1} is not a recovery-phrase word. Check its spelling.`);
  try {
    return new Uint8Array(mnemonicToEntropy(phrase, wordlist));
  } catch {
    throw new InvalidPhraseError("These words are not a valid recovery phrase. Check their order and spelling.");
  }
}
