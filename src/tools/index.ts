import { invoke } from '@tauri-apps/api/core';
import Barcode from '../components/barcode/base.svelte';
import Base64 from '../components/base64/base.svelte';
import P2P from '../components/p2p/base.svelte';
import Unix from '../components/unix/base.svelte';
import UUID from '../components/uuid/base.svelte';
import type { Tool } from '../types/tool';

/** Every tool in the app, in sidenav order. To add a tool, add it here. */
export const tools: Tool[] = [
    {
        id: 'unix',
        name: 'unix',
        component: Unix,
        actions: [
            {
                id: 'unix-popup',
                name: 'Convert Selected Timestamp',
                shortcut: 'unixToReadable',
                run: (config) => invoke('c_unix_to_readable', { config }),
            },
        ],
    },
    { id: 'uuid', name: 'uuid', component: UUID },
    { id: 'p2p', name: 'p2p', component: P2P },
    { id: 'barcode', name: 'barcode', component: Barcode },
    { id: 'base64', name: 'base64', component: Base64 },
];

export const actions = tools.flatMap((tool) => tool.actions ?? []);
