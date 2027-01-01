import type { Component, ComponentProps } from 'svelte';
import type Icon from '../components/icon.svelte';
import type { Config } from '../util/config';

export interface ToolShortcut {
    /** Which entry of `config.shortcuts` holds the key combination. */
    key: keyof Config['shortcuts'];
    /** Runs when the shortcut is released, with the current config. */
    run: (config: Config) => void;
}

export interface Tool {
    /** Unique, and stable between versions. */
    id: string;
    /** Short name for the sidenav. */
    name: string;
    component: Component;
    icon?: ComponentProps<typeof Icon>['name'];
    shortcuts?: ToolShortcut[];
}
