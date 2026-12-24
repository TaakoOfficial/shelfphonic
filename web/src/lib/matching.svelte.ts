import { SvelteSet } from 'svelte/reactivity';

/** Books picked in the library to be looked up together. Kept only while the page is open. */
export const picked = new SvelteSet<string>();
