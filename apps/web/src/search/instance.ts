import { getCore } from "../core/index.ts";
import { createSearchStore } from "./store.ts";

/** The page's search state, over the page's core. */
export const search = createSearchStore(getCore);
export const useSearch = search.use;
