// A deflate worker of the export's pool (row P5-09c): compresses the bytes the page sends it,
// file by file, and sends back the compressed chunks with the file's CRC.
import { deflateHost, type DeflateReply, type DeflateRequest } from "./deflate.ts";

const scope = self as unknown as { postMessage(message: DeflateReply, transfer: Transferable[]): void; onmessage: ((e: MessageEvent<DeflateRequest>) => void) | null };
const host = deflateHost((reply, transfer) => scope.postMessage(reply, transfer));
scope.onmessage = (e) =>
  void host(e.data).catch((error: unknown) => {
    // Thrown again outside the promise, so that the page's `error` handler on this worker hears of it.
    setTimeout(() => {
      throw error;
    });
  });
