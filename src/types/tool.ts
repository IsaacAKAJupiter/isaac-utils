import type { Component, ComponentProps } from 'svelte';
import type Icon from '../components/icon.svelte';
import type { Readable } from 'svelte/store';
import type { Config } from '../util/config';

/** Something a tool can do from a shortcut, the tray menu or `isaac-utils --action <id>`. */
export interface ToolAction {
    /** Unique across all tools. Users bind it to keys, so keep it stable. */
    id: string;
    /** Shown in the tray menu. */
    name: string;
    /** Whether it's in the tray menu right now. Always, if left out. */
    shown?: Readable<boolean>;
    /** Which entry of `config.shortcuts` holds its key combination. */
    shortcut?: keyof Config['shortcuts'];
    run: (config: Config) => unknown;
}

export interface Tool {
    /** Unique, and stable between versions. */
    id: string;
    /** Short name for the sidenav. */
    name: string;
    component: Component;
    icon?: ComponentProps<typeof Icon>['name'];
    actions?: ToolAction[];
}
