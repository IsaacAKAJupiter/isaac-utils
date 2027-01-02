import { invoke } from '@tauri-apps/api/core';
import { derived, get, readable } from 'svelte/store';
import Barcode from '../components/barcode/base.svelte';
import Base64 from '../components/base64/base.svelte';
import Cast from '../components/cast/base.svelte';
import Send from '../components/send/base.svelte';
import Unix from '../components/unix/base.svelte';
import UUID from '../components/uuid/base.svelte';
import { castState, isCasting, sendCast } from '../stores/cast';
import type { Tool, ToolAction } from '../types/tool';
import { sendNotification } from '../util/notification';
import { canCast, canSeeScreen } from '../util/platform';

const cast: Tool = {
    id: 'cast',
    name: 'cast',
    component: Cast,
    actions: [
        {
            id: 'cast-pause',
            name: 'Pause or Resume Casting',
            shown: isCasting,
            run: () => {
                const state = get(castState);
                if (state?.phase !== 'casting') return;
                return sendCast({ do: 'choose', paused: !state.paused });
            },
        },
        {
            id: 'cast-stop',
            name: 'Stop Casting',
            shown: isCasting,
            run: () => get(isCasting) && sendCast({ do: 'stop' }),
        },
    ],
};

/** Has no page of its own, only the window for cropping. */
const lensSearch: ToolAction = {
    id: 'lens-search',
    name: 'Search Screen with Google Lens',
    shortcut: 'lensSearch',
    run: () =>
        invoke('c_lens_start').catch((e) =>
            sendNotification({
                title: 'Could Not Take a Picture of the Screen',
                body: `${e}`,
            })
        ),
};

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
    { id: 'send', name: 'send', component: Send },
    ...(canCast ? [cast] : []),
    { id: 'barcode', name: 'barcode', component: Barcode },
    { id: 'base64', name: 'base64', component: Base64 },
];

export const actions = [
    ...tools.flatMap((tool) => tool.actions ?? []),
    ...(canSeeScreen ? [lensSearch] : []),
];

/** The ones to show in the tray menu right now. */
export const trayActions = derived(
    actions.map((action) => action.shown ?? readable(true)),
    (shown) => actions.filter((_, i) => shown[i])
);
