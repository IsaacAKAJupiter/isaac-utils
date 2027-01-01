import { writable } from 'svelte/store';

/** The ID of the open tool, or 'settings'. */
export const currentPage = writable('unix');
export const isMinimized = writable(false);
