import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { getCurrentWindow } from '@tauri-apps/api/window';
import { get, writable } from 'svelte/store';
import { sendNotification } from '../util/notification';
import { currentPage } from './main-window';

export interface LinkDevice {
    id: string;
    name: string;
    address: string;
    /** Found on the network just now. */
    here: boolean;
    paired: boolean;
}

export type LinkPairing = { name: string } & (
    | { step: 'connecting' }
    /** The user has to type the PIN that the other device shows. */
    | { step: 'typing'; wrong: boolean }
    /** The user has to type this on the other device. */
    | { step: 'showing'; pin: string }
);

export interface LinkState {
    /** What others see this computer as. */
    name: string;
    addresses: string[];
    visible: boolean;
    /** Why others can't find or reach this computer. */
    problem: string;
    devices: LinkDevice[];
    pairing: LinkPairing | null;
    /** Why the last pairing failed. */
    message: string;
}

/** Something sent or received. */
export type LinkItem = {
    id: string;
    device: string;
    name: string;
    incoming: boolean;
    /** Milliseconds since 1970. */
    at: number;
    text: string;
} & ({ status: 'sending' | 'done' } | { status: 'failed'; reason: string });

type LinkEvent =
    | { event: 'state'; state: LinkState }
    | { event: 'items'; items: LinkItem[] }
    | { event: 'item'; item: LinkItem }
    | { event: 'paired'; id: string };

export type LinkCommand =
    | { do: 'state' | 'cancelPairing' }
    | { do: 'look' | 'visible'; on: boolean }
    | { do: 'pair'; id: string; name: string; address: string }
    | { do: 'pin'; pin: string }
    | { do: 'forget' | 'removeItem'; id: string }
    | { do: 'sendText'; to: string; text: string };

/** Null until it's ready. */
export const linkState = writable<LinkState | null>(null);
/** Oldest first. */
export const linkItems = writable<LinkItem[]>([]);
/** Why it isn't ready. */
export const linkProblem = writable<string | null>(null);
/** The ID of the device to send to. */
export const linkChosen = writable<string | null>(null);

export async function startLink() {
    linkProblem.set(null);
    try {
        await invoke('c_link_start');
        await sendLink({ do: 'state' });
    } catch (e) {
        linkProblem.set(`${e}`);
    }
}

export async function sendLink(message: LinkCommand) {
    await invoke('c_link_send', { message });
}

export async function initLink() {
    const unlisten = await listen<LinkEvent>('e_link', ({ payload }) =>
        handleLinkEvent(payload)
    );
    await startLink();
    return unlisten;
}

async function handleLinkEvent(event: LinkEvent) {
    switch (event.event) {
        case 'state': {
            const before = get(linkState)?.pairing;
            linkState.set(event.state);
            const pairing = event.state.pairing;
            if (pairing?.step === 'showing' && before?.step !== 'showing') {
                await notifyIfAway(
                    `${pairing.name} Wants to Pair`,
                    `If that's you, type ${pairing.pin} there.`
                );
            }
            break;
        }
        case 'items':
            linkItems.set(event.items);
            break;
        case 'item': {
            const { item } = event;
            const isNew = !get(linkItems).some((i) => i.id === item.id);
            linkItems.update((items) =>
                isNew
                    ? [...items, item]
                    : items.map((i) => (i.id === item.id ? item : i))
            );
            if (item.incoming && isNew) {
                await notifyIfAway(`Text from ${item.name}`, item.text);
            }
            break;
        }
        case 'paired':
            linkChosen.set(event.id);
            break;
    }
}

/** Only notify when the page isn't on screen, as it shows the same. */
async function notifyIfAway(title: string, body: string) {
    const visible = await getCurrentWindow().isVisible();
    if (visible && get(currentPage) === 'send') return;
    sendNotification({
        title,
        body: body.length > 200 ? `${body.slice(0, 200)}…` : body,
    });
}
